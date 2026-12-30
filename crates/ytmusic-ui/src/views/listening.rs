//! Listening Stats view (`views/listening.rs`) for `ytmusic-ui`.
//!
//! Renders an editorial, completely borderless open-canvas listening dashboard
//! matching Electron's `ListeningView.vue`: `34px` ExtraBold `"Your listening"`,
//! sleek borderless range pills (`7 days`, `30 days`, `12 months`, `All`), compact
//! inline `"Include podcasts"` checkbox pill, massive `68px` ExtraBold total listening
//! figure with crisp muted summary line underneath, open borderless `Day by day` /
//! `Month by month` / `Over time` and `Time of day` `BarChart`s, responsive 2-column /
//! 1-column ranked `Top tracks` and `Top artists` lists, open `Top albums` cover grid,
//! and `132px` bottom clearance above `PlayerDock`.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{Column, Row, button, column, container, hover, row, scrollable, space, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Shadow, Theme, Vector};
use ytmusic_core::{RankedItem, StatsRange, WatchEndpoint, duration_text};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, FONT_BOLD, FONT_EXTRABOLD, FONT_MEDIUM, FONT_SEMIBOLD, Palette};
use crate::widgets::canvas::bar_chart;
use crate::widgets::cards::card_grid;
use crate::widgets::media::{cover, playing_bars, skeleton_rows};

const STATS_RANGES: [(StatsRange, &str); 3] = [
    (StatsRange::Week, "7 days"),
    (StatsRange::Month, "30 days"),
    (StatsRange::Year, "12 months"),
];

const PAGE_PADDING: Padding = Padding {
    top: 28.0,
    right: 32.0,
    bottom: 132.0,
    left: 32.0,
};

/// Renders the Listening Stats view.
pub fn listening_view<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let p = state.palette;
    let summary = &state.listening.summary;

    let header = header_bar(state, p);

    let body: Element<'a, UiMessage> = if state.listening.loading
        && !summary.has_any_plays
        && summary.total_plays == 0
    {
        skeleton_rows(5, p)
    } else if !summary.has_any_plays {
        editorial_empty_state(
            "Play something and it starts counting",
            "Your top tracks, artists and hours show up here.",
            None,
            p,
        )
    } else if summary.total_plays == 0 {
        if summary.has_podcasts && !state.listening.include_podcasts {
            let show_btn = button(
                container(
                    text("Include podcasts")
                        .size(13.5)
                        .font(FONT_SEMIBOLD)
                        .shaping(text::Shaping::Auto)
                        .wrapping(text::Wrapping::None),
                )
                .height(Length::Fill)
                .align_y(Vertical::Center),
            )
            .height(Length::Fixed(38.0))
            .padding([0.0, 18.0])
            .style(theme::primary_button_style(p))
            .on_press(UiMessage::ListeningToggleIncludePodcasts(true));

            editorial_empty_state(
                range_empty_title(state.listening.range),
                "Podcasts are left out of your music stats by default. Turn on \"Include podcasts\" to include them here.",
                Some(show_btn.into()),
                p,
            )
        } else {
            editorial_empty_state(
                range_empty_title(state.listening.range),
                "Try a wider range above, or play something to start counting again.",
                None,
                p,
            )
        }
    } else {
        let mut sections: Column<'a, UiMessage> = Column::new()
            .spacing(38.0)
            .width(Length::Fill)
            .push(hero_total_section(state, p))
            .push(activity_chart_section(state, p));

        if !summary.hour_bars.is_empty() {
            sections = sections.push(time_of_day_chart_section(state, p));
        }

        let has_tracks = !summary.top_tracks.is_empty();
        let has_artists = !summary.top_artists.is_empty();
        if has_tracks && has_artists {
            let tracks_el = top_tracks_section(state, p);
            let artists_el = top_artists_section(state, p);
            if effective_listening_width(state) >= 880.0 {
                sections = sections.push(
                    row![
                        container(tracks_el).width(Length::FillPortion(1)),
                        container(artists_el).width(Length::FillPortion(1)),
                    ]
                    .spacing(48.0)
                    .align_y(Vertical::Top)
                    .width(Length::Fill),
                );
            } else {
                sections = sections.push(tracks_el).push(artists_el);
            }
        } else if has_tracks {
            sections = sections.push(top_tracks_section(state, p));
        } else if has_artists {
            sections = sections.push(top_artists_section(state, p));
        }

        if !summary.top_albums.is_empty() {
            sections = sections.push(top_albums_section(state, p));
        }

        sections.into()
    };

    let page = Column::new()
        .spacing(36.0)
        .width(Length::Fill)
        .max_width(1180.0)
        .push(header)
        .push(body);

    let padded = container(page).width(Length::Fill).padding(PAGE_PADDING);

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
// Header Bar ("Your listening" + Inline Podcast Toggle + Range Pills)
// ---------------------------------------------------------------------------

fn header_bar<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let mut heading_row = Row::new().spacing(14.0).align_y(Alignment::Center).push(
        text("Your listening")
            .size(34.0)
            .font(FONT_EXTRABOLD)
            .line_height(1.04)
            .color(p.ink)
            .shaping(text::Shaping::Auto),
    );

    if state.listening.loading {
        heading_row = heading_row.push(
            text("Updating…")
                .size(13.0)
                .font(FONT_MEDIUM)
                .color(p.ink3)
                .wrapping(text::Wrapping::None),
        );
    }

    let mut range_pills = Row::new().spacing(6.0).align_y(Alignment::Center);
    for (range, label) in STATS_RANGES {
        let active = state.listening.range == range;
        let pill = button(
            container(
                text(label)
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(36.0))
        .padding([0.0, 13.0])
        .style(theme::pill_button_style(p, active))
        .on_press(UiMessage::ListeningSetRange(range));
        range_pills = range_pills.push(pill);
    }

    let include_podcasts = state.listening.include_podcasts;
    let check_box_content: Element<'a, UiMessage> = if include_podcasts {
        icons::check(11.0, p.on_accent).into()
    } else {
        space().into()
    };

    let check_box = container(check_box_content)
        .width(Length::Fixed(16.0))
        .height(Length::Fixed(16.0))
        .center(Length::Fixed(16.0))
        .style(move |_theme: &Theme| container::Style {
            background: if include_podcasts {
                Some(Background::Color(p.accent))
            } else {
                None
            },
            border: Border {
                color: if include_podcasts { p.accent } else { p.ink3 },
                width: 1.5,
                radius: 5.0.into(),
            },
            ..container::Style::default()
        });

    let podcast_toggle = button(
        container(
            row![
                check_box,
                text("Include podcasts")
                    .size(13.0)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(8.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(36.0))
    .padding(Padding {
        top: 0.0,
        right: 14.0,
        bottom: 0.0,
        left: 10.0,
    })
    .style(podcast_check_style(p, include_podcasts))
    .on_press(UiMessage::ListeningToggleIncludePodcasts(!include_podcasts));

    let single_row_min = if state.listening.loading {
        760.0
    } else {
        660.0
    };
    if effective_listening_width(state) >= single_row_min {
        let controls = row![podcast_toggle, range_pills]
            .spacing(10.0)
            .align_y(Alignment::Center);

        row![heading_row, space::horizontal(), controls]
            .spacing(12.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into()
    } else {
        let controls = row![range_pills, podcast_toggle]
            .spacing(12.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .wrap()
            .vertical_spacing(10.0);

        column![heading_row, controls]
            .spacing(16.0)
            .width(Length::Fill)
            .into()
    }
}

// ---------------------------------------------------------------------------
// Hero Total Figure (Open Canvas — Zero Card Box)
// ---------------------------------------------------------------------------

fn hero_total_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let summary = &state.listening.summary;
    let total_time = duration_text(summary.total_seconds);
    let inline_facts = format!(
        "{} of {} by {}.",
        plural_count(summary.total_plays, "play", "plays"),
        plural_count(summary.unique_tracks as u64, "track", "tracks"),
        plural_count(summary.unique_artists as u64, "artist", "artists"),
    );

    column![
        text(total_time)
            .size(68.0)
            .font(FONT_EXTRABOLD)
            .line_height(0.95)
            .color(p.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
        text(inline_facts)
            .size(16.5)
            .line_height(1.38)
            .color(p.ink2)
            .shaping(text::Shaping::Auto),
    ]
    .spacing(14.0)
    .width(Length::Fill)
    .into()
}

// ---------------------------------------------------------------------------
// Open Activity BarChart (Rendered Directly on Canvas)
// ---------------------------------------------------------------------------

fn activity_chart_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let chart_title = match state.listening.range {
        StatsRange::Week | StatsRange::Month => "Day by day",
        StatsRange::Year => "Month by month",
        StatsRange::All => "Over time",
    };

    let heading = text(chart_title).size(20.0).font(FONT_BOLD).color(p.ink);
    let chart = bar_chart(&state.listening.summary.bars, p, 210.0);

    column![heading, chart]
        .spacing(8.0)
        .width(Length::Fill)
        .into()
}

fn time_of_day_chart_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let heading = text("Time of day").size(20.0).font(FONT_BOLD).color(p.ink);
    let chart = bar_chart(&state.listening.summary.hour_bars, p, 176.0);

    column![heading, chart]
        .spacing(8.0)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// Top Tracks (Open Ranked List, 64px Borderless Rows)
// ---------------------------------------------------------------------------

fn top_tracks_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let mut rows: Column<'a, UiMessage> = Column::new().spacing(2.0).width(Length::Fill);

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

    column![
        text("Top tracks").size(20.0).font(FONT_BOLD).color(p.ink),
        rows,
    ]
    .spacing(12.0)
    .width(Length::Fill)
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
            .size(15.0)
            .color(p.ink3)
            .wrapping(text::Wrapping::None)
            .into()
    };

    let rank_box = container(rank_slot)
        .width(Length::Fixed(26.0))
        .align_x(if is_current {
            Horizontal::Center
        } else {
            Horizontal::Right
        })
        .align_y(Vertical::Center);

    let artwork = cover(item.thumb.as_deref(), 48.0, 8.0, false, &state.images, p);

    let title_color = if is_current { p.accent } else { p.ink };
    let title_el = container(
        text(item.title.as_str())
            .size(15.0)
            .font(FONT_SEMIBOLD)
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
                    .size(13.5)
                    .color(p.ink2)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
        );
    }

    let plays_el = text(plays_label(item.plays))
        .size(14.0)
        .color(p.ink2)
        .wrapping(text::Wrapping::None);

    let content = row![rank_box, artwork, meta_col, plays_el]
        .spacing(14.0)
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

    let interactive = play_msg.is_some();
    let row_btn = button(content)
        .width(Length::Fill)
        .height(Length::Fixed(64.0))
        .padding([0.0, 12.0])
        .style(open_row_button_style(p, interactive))
        .on_press_maybe(play_msg);

    if interactive {
        let play_scrim = container(icons::play_optical(16.0, Color::WHITE))
            .width(Length::Fixed(48.0))
            .height(Length::Fixed(48.0))
            .center(Length::Fixed(48.0))
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.55))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 8.0.into(),
                },
                ..container::Style::default()
            });

        let scrim_overlay = container(play_scrim)
            .width(Length::Fill)
            .height(Length::Fixed(64.0))
            .align_x(Horizontal::Left)
            .align_y(Vertical::Center)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: 52.0, // 12px row pad + 26px rank + 14px gap
            });

        hover(row_btn, scrim_overlay)
    } else {
        row_btn.into()
    }
}

// ---------------------------------------------------------------------------
// Top Artists (Open Ranked List, 64px Borderless Rows)
// ---------------------------------------------------------------------------

fn top_artists_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let mut rows: Column<'a, UiMessage> = Column::new().spacing(2.0).width(Length::Fill);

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

    column![
        text("Top artists").size(20.0).font(FONT_BOLD).color(p.ink),
        rows,
    ]
    .spacing(12.0)
    .width(Length::Fill)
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
            .size(15.0)
            .color(p.ink3)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(26.0))
    .align_x(Horizontal::Right)
    .align_y(Vertical::Center);

    let avatar = cover(item.thumb.as_deref(), 48.0, 24.0, true, images, p);

    let name_el = container(
        text(item.title.as_str())
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .color(p.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true);

    let (sub_text, right_text) = if item.seconds > 0 {
        (plays_label(item.plays), duration_text(item.seconds))
    } else {
        (item.subtitle.clone(), plays_label(item.plays))
    };

    let mut words = Column::new().spacing(2.0).width(Length::Fill).push(name_el);
    if !sub_text.trim().is_empty() {
        words = words.push(
            container(
                text(sub_text)
                    .size(13.5)
                    .color(p.ink2)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
        );
    }

    let count_el = text(right_text)
        .size(14.0)
        .color(p.ink2)
        .wrapping(text::Wrapping::None);

    let content = row![rank_box, avatar, words, count_el]
        .spacing(14.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    button(content)
        .width(Length::Fill)
        .height(Length::Fixed(64.0))
        .padding([0.0, 12.0])
        .style(open_row_button_style(p, clickable))
        .on_press_maybe(item.browse.clone().map(UiMessage::OpenBrowse))
        .into()
}

// ---------------------------------------------------------------------------
// Top Albums (Open Borderless 1:1 Cover Card Grid)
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
        .take(8)
        .map(|item| top_album_card(item, art_size, &state.images, p))
        .collect();

    let grid = card_grid(cards, cols, 8.0);

    column![
        text("Top albums").size(20.0).font(FONT_BOLD).color(p.ink),
        grid,
    ]
    .spacing(12.0)
    .width(Length::Fill)
    .into()
}

fn top_album_card<'a>(
    item: &'a RankedItem,
    art_size: f32,
    images: &'a ImageCache,
    p: Palette,
) -> Element<'a, UiMessage> {
    let clickable = item.browse.is_some();

    let sleeve_shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.38 } else { 0.18 }),
        offset: Vector::new(0.0, 10.0),
        blur_radius: 26.0,
    };

    let artwork = container(cover(
        item.thumb.as_deref(),
        art_size,
        10.0,
        false,
        images,
        p,
    ))
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(art_size))
    .style(move |_theme: &Theme| container::Style {
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        },
        shadow: sleeve_shadow,
        ..container::Style::default()
    });

    let title = container(
        text(item.title.as_str())
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .line_height(1.25)
            .color(p.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(21.0))
    .align_y(Vertical::Center)
    .clip(true);

    let sub_line = if item.subtitle.trim().is_empty() {
        plays_label(item.plays)
    } else {
        item.subtitle.clone()
    };

    let subtitle = container(
        text(sub_line)
            .size(13.0)
            .line_height(1.25)
            .color(p.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(18.0))
    .align_y(Vertical::Center)
    .clip(true);

    let body = column![
        artwork,
        column![title, subtitle]
            .spacing(2.0)
            .width(Length::Fixed(art_size)),
    ]
    .spacing(10.0)
    .width(Length::Fixed(art_size));

    button(body)
        .width(Length::Fixed(art_size + 20.0))
        .padding(10.0)
        .style(open_album_card_style(p, clickable))
        .on_press_maybe(item.browse.clone().map(UiMessage::OpenBrowse))
        .into()
}

// ---------------------------------------------------------------------------
// Empty State & Formatting / Styling Helpers
// ---------------------------------------------------------------------------

fn editorial_empty_state<'a>(
    title: &'a str,
    subtitle: &'a str,
    action: Option<Element<'a, UiMessage>>,
    p: Palette,
) -> Element<'a, UiMessage> {
    let mut col = Column::new()
        .spacing(10.0)
        .width(Length::Fill)
        .max_width(540.0)
        .push(
            text(title)
                .size(26.0)
                .font(FONT_BOLD)
                .line_height(1.18)
                .color(p.ink)
                .shaping(text::Shaping::Auto),
        )
        .push(
            text(subtitle)
                .size(15.5)
                .line_height(1.45)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        );

    if let Some(btn) = action {
        col = col.push(container(btn).padding(Padding {
            top: 8.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));
    }

    container(col)
        .width(Length::Fill)
        .padding(Padding {
            top: 12.0,
            right: 0.0,
            bottom: 24.0,
            left: 0.0,
        })
        .into()
}

fn range_empty_title(range: StatsRange) -> &'static str {
    match range {
        StatsRange::Week => "No listening in last 7 days",
        StatsRange::Month => "No listening in last 30 days",
        StatsRange::Year => "No listening in last 12 months",
        StatsRange::All => "No listening in all time",
    }
}

fn plural_count(value: u64, singular: &str, plural: &str) -> String {
    if value == 1 {
        format!("1 {singular}")
    } else {
        format!("{} {plural}", format_count(value))
    }
}

fn plays_label(plays: u32) -> String {
    plural_count(u64::from(plays), "play", "plays")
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
    (state.viewport_w - sidebar_w - panel_w - 104.0).clamp(320.0, 1180.0)
}

fn album_grid_columns(content_w: f32) -> usize {
    ((content_w / 172.0).floor() as usize).clamp(2, 6)
}

fn album_card_art_size(content_w: f32, cols: usize) -> f32 {
    let gaps = (cols.saturating_sub(1) as f32) * 8.0;
    let card_w = (content_w - gaps) / (cols.max(1) as f32);
    (card_w - 20.0).clamp(112.0, 176.0).floor()
}

fn podcast_check_style(p: Palette, on: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    let rest_bg = p.ink.scale_alpha(0.09);
    let hover_bg = p.ink.scale_alpha(0.15);
    let press_bg = p.ink.scale_alpha(0.20);
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 999.0.into(),
    };

    move |_theme, status| match status {
        button::Status::Active => button::Style {
            background: Some(Background::Color(rest_bg)),
            text_color: if on { p.ink } else { p.ink2 },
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
            background: Some(Background::Color(p.ink.scale_alpha(0.05))),
            text_color: p.ink3,
            border,
            ..button::Style::default()
        },
    }
}

fn open_row_button_style(
    p: Palette,
    interactive: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(0.09);
    let press_bg = p.ink.scale_alpha(0.15);
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 12.0.into(),
    };

    move |_theme, status| {
        if !interactive {
            return button::Style {
                background: None,
                text_color: p.ink,
                border,
                ..button::Style::default()
            };
        }

        match status {
            button::Status::Active | button::Status::Disabled => button::Style {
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
        }
    }
}

fn open_album_card_style(
    p: Palette,
    interactive: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(0.09);
    let press_bg = p.ink.scale_alpha(0.15);
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 14.0.into(),
    };

    move |_theme, status| {
        if !interactive {
            return button::Style {
                background: None,
                text_color: p.ink,
                border,
                ..button::Style::default()
            };
        }

        match status {
            button::Status::Active | button::Status::Disabled => button::Style {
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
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
    fn stats_range_pills_match_electron_labels() {
        assert_eq!(
            STATS_RANGES,
            [
                (StatsRange::Week, "7 days"),
                (StatsRange::Month, "30 days"),
                (StatsRange::Year, "12 months"),
            ]
        );
    }

    #[test]
    fn listening_view_builds_for_empty_and_populated_states() {
        let hour_bars: Vec<BarPoint> = (0..24)
            .map(|h| BarPoint {
                key: format!("{h:02}"),
                label: if h % 6 == 0 {
                    format!("{h:02}:00")
                } else {
                    String::new()
                },
                tooltip: format!("{h:02}:00 to {:02}:00", (h + 1) % 24),
                seconds: if h == 12 { 4200 } else { 0 },
            })
            .collect();

        for dark in [true, false] {
            let empty = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                ..UiState::default()
            };
            let _ = listening_view(&empty);

            let mut range_empty = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                ..UiState::default()
            };
            range_empty.listening.summary.has_any_plays = true;
            range_empty.listening.summary.total_plays = 0;
            let _ = listening_view(&range_empty);

            let mut populated = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                ..UiState::default()
            };
            populated.listening.include_podcasts = true;
            populated.listening.summary = ListeningSummary {
                total_seconds: 175_620,
                total_plays: 742,
                unique_tracks: 218,
                unique_artists: 64,
                has_any_plays: true,
                has_podcasts: true,
                bars: vec![BarPoint {
                    key: "2026-12-30".to_owned(),
                    label: "Dec 30".to_owned(),
                    tooltip: "Wed, Dec 30".to_owned(),
                    seconds: 5400,
                }],
                hour_bars: hour_bars.clone(),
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

            populated.listening.summary.hour_bars.clear();
            let _ = listening_view(&populated);
        }
    }
}

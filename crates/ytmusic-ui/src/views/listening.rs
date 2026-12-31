//! `Your listening`, laid out as in Electron's `ListeningView.vue`: the time in large type, two charts
//! next to each other, the top tracks and artists, and the top albums.

use std::borrow::Cow;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, button, column, container, hover, mouse_area, row, scrollable, space, stack, text,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Shadow, Theme, Vector};
use ytmusic_core::{
    Item, ItemKind, ListeningSummary, RankedItem, StatsRange, Thumbnail, WatchEndpoint,
    duration_text,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{
    self, FONT_BOLD, FONT_FIGURE, FONT_HEADING, FONT_MEDIUM, FONT_REGULAR, FONT_SEMIBOLD,
    FONT_TITLE, Palette,
};
use crate::views::home_browse::{ROW_REACH, main_pane_width, page_pad_x, page_title};
use crate::widgets::ahead::{Hints, ahead};
use crate::widgets::canvas::bar_chart;
use crate::widgets::cards::card_grid;
use crate::widgets::clip_text::clip_text;
use crate::widgets::drag::{Drags, drag_source};
use crate::widgets::fit_title::text_width;
use crate::widgets::media::{cover, skeleton_rows};

const STATS_RANGES: [(StatsRange, &str); 3] = [
    (StatsRange::Week, "7 days"),
    (StatsRange::Month, "30 days"),
    (StatsRange::Year, "12 months"),
];

/// How far the rows reach out of the page on each side, so that their words line up with the rest.
const ROW_HEIGHT: f32 = 64.0;
const ROW_GAP: f32 = 14.0;
const PLACE: f32 = 26.0;
const ART: f32 = 48.0;
/// Charts and lists go side by side when each of them gets this much.
const COLUMN_MIN: f32 = 420.0;
const COLUMN_GAP: f32 = 48.0;
const GAP: f32 = 44.0;
const ALBUM_MIN: f32 = 150.0;
const ALBUM_GAP: f32 = 8.0;

/// Renders the Listening Stats view.
pub fn listening_view<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let p = state.palette;
    let summary = &state.listening.summary;
    let pane = main_pane_width(state);
    let pad = page_pad_x(state);
    let width = pane - 2.0 * pad;

    let mut page = Column::new()
        .spacing(GAP)
        .width(Length::Fill)
        .push(inset(header_bar(state, pane, width, p)));

    if summary.total_plays > 0 {
        page = page
            .push(inset(sum(summary, state.listening.range, pane, p)))
            .push(inset(charts(state, width, p)))
            .push(tops(state, width, p));
        let albums: Vec<&RankedItem> = summary
            .top_albums
            .iter()
            .filter(|album| album.browse.is_some())
            .take(8)
            .collect();
        if albums.len() > 2 {
            page = page.push(top_albums(&albums, width, &state.images, p));
        }
    } else if state.listening.loading {
        page = page.push(inset(skeleton_rows(5, p)));
    } else {
        page = page.push(inset(nothing(summary, state.listening.range, p)));
    }

    let padded = container(page).width(Length::Fill).padding(Padding {
        top: 28.0,
        right: pad - ROW_REACH,
        bottom: 136.0,
        left: pad - ROW_REACH,
    });

    scrollable(padded)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::hidden(),
        ))
        .style(theme::subtle_scrollable_style(p))
        .into()
}

fn inset<'a>(content: impl Into<Element<'a, UiMessage>>) -> Element<'a, UiMessage> {
    container(content)
        .width(Length::Fill)
        .padding([0.0, ROW_REACH])
        .into()
}

fn heading<'a>(title: &'a str, p: Palette) -> Element<'a, UiMessage> {
    inset(
        text(title)
            .size(20.0)
            .font(FONT_BOLD)
            .line_height(1.4)
            .color(p.ink),
    )
}

/// One line of a name (15 px) or of what is below it.
fn line<'a>(content: impl Into<Cow<'a, str>>, size: f32, color: Color) -> Element<'a, UiMessage> {
    let font = if size > 14.0 {
        FONT_SEMIBOLD
    } else {
        FONT_REGULAR
    };
    clip_text(content).size(size).font(font).color(color).into()
}

// ---------------------------------------------------------------------------
// Header
// ---------------------------------------------------------------------------

fn header_bar<'a>(state: &'a UiState, pane: f32, width: f32, p: Palette) -> Element<'a, UiMessage> {
    let title = "Your listening";
    let title_size = (pane * 0.045).clamp(32.0, 46.0);
    let title_el = page_title(state, title);

    let mut controls = Row::new().spacing(16.0).align_y(Alignment::Center);
    let mut controls_width = 0.0;
    let include = state.listening.include_podcasts;
    if include || state.listening.summary.has_podcasts {
        controls = controls.push(podcast_toggle(include, p));
        controls_width += 48.0 + text_width("Include podcasts", 13.0, FONT_MEDIUM) + 16.0;
    }
    let mut chips = Row::new().spacing(8.0).align_y(Alignment::Center);
    for (range, label) in STATS_RANGES {
        chips = chips.push(
            button(
                container(
                    text(label)
                        .size(14.0)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                )
                .height(Length::Fill)
                .align_y(Vertical::Center),
            )
            .height(Length::Fixed(36.0))
            .padding([0.0, 15.0])
            .style(theme::pill_button_style(p, state.listening.range == range))
            .on_press(UiMessage::ListeningSetRange(range)),
        );
        controls_width += 38.0 + text_width(label, 14.0, FONT_SEMIBOLD);
    }
    let controls = controls.push(chips);

    if text_width(title, title_size, FONT_TITLE) + 16.0 + controls_width <= width {
        row![title_el, space::horizontal(), controls]
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into()
    } else {
        column![title_el, controls.wrap().vertical_spacing(12.0)]
            .spacing(16.0)
            .width(Length::Fill)
            .into()
    }
}

fn podcast_toggle<'a>(include: bool, p: Palette) -> Element<'a, UiMessage> {
    let check: Element<'a, UiMessage> = if include {
        icons::CHECK.bold().at(12.0, p.on_accent).into()
    } else {
        space().into()
    };
    let check_box = container(check)
        .center(Length::Fixed(16.0))
        .style(move |_theme: &Theme| container::Style {
            background: include.then_some(Background::Color(p.accent)),
            border: Border {
                color: if include { p.accent } else { p.ink3 },
                width: 1.5,
                radius: 5.0.into(),
            },
            ..container::Style::default()
        });

    button(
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
    .style(podcast_check_style(p, include))
    .on_press(UiMessage::ListeningToggleIncludePodcasts(!include))
    .into()
}

// ---------------------------------------------------------------------------
// Sum and charts
// ---------------------------------------------------------------------------

fn sum<'a>(
    summary: &ListeningSummary,
    range: StatsRange,
    pane: f32,
    p: Palette,
) -> Element<'a, UiMessage> {
    column![
        text(duration_text(summary.total_seconds))
            .size((pane * 0.11).clamp(56.0, 132.0))
            .font(FONT_FIGURE)
            .line_height(0.95)
            .color(p.ink),
        text(facts(summary, range))
            .size(17.0)
            .line_height(1.4)
            .color(p.ink2),
    ]
    .spacing(16.0)
    .width(Length::Fill)
    .into()
}

fn facts(summary: &ListeningSummary, range: StatsRange) -> String {
    let mut facts = format!(
        "{} of {} by {}.",
        plural_count(summary.total_plays, "play", "plays"),
        plural_count(summary.unique_tracks as u64, "track", "tracks"),
        plural_count(summary.unique_artists as u64, "artist", "artists"),
    );
    let (now, before) = (summary.total_seconds, summary.earlier_seconds);
    if before > 0 && now.abs_diff(before) >= 60 {
        facts += &format!(
            " {} {} than the {} before.",
            duration_text(now.abs_diff(before)),
            if now > before { "more" } else { "less" },
            range_name(range),
        );
    }
    facts
}

fn range_name(range: StatsRange) -> &'static str {
    STATS_RANGES
        .iter()
        .find_map(|(known, name)| (*known == range).then_some(*name))
        .unwrap_or("time")
}

fn side_by_side(width: f32) -> bool {
    width >= 2.0 * COLUMN_MIN + COLUMN_GAP
}

fn charts<'a>(state: &'a UiState, width: f32, p: Palette) -> Element<'a, UiMessage> {
    let summary = &state.listening.summary;
    let title = match state.listening.range {
        StatsRange::Week | StatsRange::Month => "Day by day",
        StatsRange::Year => "Month by month",
        StatsRange::All => "Over time",
    };
    let over = bar_chart(title, &summary.bars, p);
    let hours = bar_chart("Time of day", &summary.hour_bars, p);
    if side_by_side(width) {
        row![over, hours].spacing(COLUMN_GAP).into()
    } else {
        column![over, hours].spacing(GAP).into()
    }
}

// ---------------------------------------------------------------------------
// Top tracks and artists
// ---------------------------------------------------------------------------

fn tops<'a>(state: &'a UiState, width: f32, p: Palette) -> Element<'a, UiMessage> {
    let summary = &state.listening.summary;
    let images = &state.images;
    let list = |title, rows: Vec<Element<'a, UiMessage>>| {
        column![heading(title, p), Column::with_children(rows)]
            .spacing(12.0)
            .width(Length::Fill)
    };
    let ranked = |items: &'a [RankedItem]| (1..).zip(items.iter().take(10));
    let tracks = list(
        "Top tracks",
        ranked(&summary.top_tracks)
            .map(|(place, item)| track_row(place, item, images, p))
            .collect(),
    );
    let artists = list(
        "Top artists",
        ranked(&summary.top_artists)
            .map(|(place, item)| artist_row(place, item, images, p))
            .collect(),
    );
    if side_by_side(width) {
        row![tracks, artists]
            .spacing(COLUMN_GAP - 2.0 * ROW_REACH)
            .into()
    } else {
        column![tracks, artists].spacing(GAP).into()
    }
}

/// The place, the picture, two lines of words and what it is counted in.
fn ranked_row<'a>(
    place: usize,
    art: Element<'a, UiMessage>,
    [name, by]: [Cow<'a, str>; 2],
    count: String,
    p: Palette,
) -> Element<'a, UiMessage> {
    row![
        container(text(place.to_string()).size(15.0).color(p.ink3))
            .width(Length::Fixed(PLACE))
            .align_x(Horizontal::Right),
        art,
        column![line(name, 15.0, p.ink), line(by, 14.0, p.ink2)].width(Length::Fill),
        text(count)
            .size(14.0)
            .color(p.ink2)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(ROW_GAP)
    .padding(Padding {
        top: 0.0,
        right: 12.0,
        bottom: 0.0,
        left: ROW_REACH,
    })
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .height(Length::Fixed(ROW_HEIGHT))
    .into()
}

fn track_row<'a>(
    place: usize,
    item: &'a RankedItem,
    images: &'a ImageCache,
    p: Palette,
) -> Element<'a, UiMessage> {
    let art = cover(item.thumb.as_deref(), ART, 8.0, false, images, p);
    let words = [item.title.as_str(), &item.subtitle];
    let content = ranked_row(
        place,
        art,
        words.map(Cow::Borrowed),
        plays_label(item.plays),
        p,
    );
    let Some(video_id) = item.video_id.as_deref().filter(|id| !id.is_empty()) else {
        return content;
    };

    let play = UiMessage::PlayWatchEndpoint(WatchEndpoint {
        video_id: Some(video_id.to_owned()),
        playlist_id: None,
        params: None,
        index: None,
    });
    let over =
        button(container(icons::play_or_pause(false, 18.0, Color::WHITE)).center(Length::Fill))
            .width(Length::Fixed(ART))
            .height(Length::Fixed(ART))
            .padding(0.0)
            .style(|_theme: &Theme, _status| button::Style {
                background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.55))),
                border: Border {
                    radius: 8.0.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            })
            .on_press(play.clone());
    let light = container(space::horizontal())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.ink.scale_alpha(0.09))),
            border: Border {
                radius: 12.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });
    let over = container(over)
        .height(Length::Fill)
        .align_y(Vertical::Center)
        .padding(Padding {
            left: ROW_REACH + PLACE + ROW_GAP,
            ..Padding::ZERO
        });

    let row = mouse_area(hover(content, stack![light, over]))
        .on_double_click(play)
        .on_right_press(UiMessage::OpenItemContextMenu {
            item: as_item(item),
            anchor_x: 0.0,
            anchor_y: 0.0,
        });
    drag_source(row, Some(move || UiMessage::picked_up(&as_item(item))))
}

fn as_item(ranked: &RankedItem) -> Item {
    Item {
        key: ranked.key.clone(),
        kind: ItemKind::Song,
        title: ranked.title.clone(),
        artists: ranked.artists.clone(),
        album: ranked.album.clone(),
        details: Vec::new(),
        thumbs: ranked
            .thumb
            .iter()
            .map(|url| Thumbnail {
                url: url.clone(),
                width: 240,
                height: 240,
            })
            .collect(),
        duration: None,
        plays: None,
        explicit: false,
        unavailable: false,
        video_id: ranked.video_id.clone(),
        playlist_id: None,
        set_video_id: None,
        play: None,
        shuffle: None,
        radio: None,
        browse: None,
        like_status: None,
        in_library: None,
        library_tokens: None,
        colour: None,
    }
}

fn artist_row<'a>(
    place: usize,
    item: &'a RankedItem,
    images: &'a ImageCache,
    p: Palette,
) -> Element<'a, UiMessage> {
    let art = cover(item.thumb.as_deref(), ART, ART / 2.0, true, images, p);
    let words = [
        Cow::Borrowed(item.title.as_str()),
        plays_label(item.plays).into(),
    ];
    let content = ranked_row(place, art, words, duration_text(item.seconds), p);
    let open = item.browse.clone().map(UiMessage::OpenBrowse);
    let hint = open.as_ref().and_then(Hints::hint);
    let row = button(content)
        .width(Length::Fill)
        .padding(0.0)
        .style(open_button_style(p, item.browse.is_some(), 12.0))
        .on_press_maybe(open);
    ahead(row, hint)
}

// ---------------------------------------------------------------------------
// Top albums
// ---------------------------------------------------------------------------

/// How many albums go next to each other, and how wide each is.
fn album_columns(width: f32) -> (usize, f32) {
    let space = width + 2.0 * ROW_REACH;
    let count = ((space + ALBUM_GAP) / (ALBUM_MIN + ALBUM_GAP))
        .floor()
        .max(1.0);
    let each = (space - (count - 1.0) * ALBUM_GAP) / count;
    (count as usize, each.floor())
}

fn top_albums<'a>(
    albums: &[&'a RankedItem],
    width: f32,
    images: &'a ImageCache,
    p: Palette,
) -> Element<'a, UiMessage> {
    let (count, each) = album_columns(width);
    let cards = albums
        .iter()
        .map(|item| album_card(item, each - 2.0 * ROW_REACH, images, p))
        .collect();
    column![heading("Top albums", p), card_grid(cards, count, ALBUM_GAP)]
        .spacing(12.0)
        .width(Length::Fill)
        .into()
}

fn album_card<'a>(
    item: &'a RankedItem,
    size: f32,
    images: &'a ImageCache,
    p: Palette,
) -> Element<'a, UiMessage> {
    let sleeve = container(cover(item.thumb.as_deref(), size, 10.0, false, images, p)).style(
        move |_theme: &Theme| container::Style {
            border: Border {
                radius: 10.0.into(),
                ..Border::default()
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.38 } else { 0.18 }),
                offset: Vector::new(0.0, 10.0),
                blur_radius: 28.0,
            },
            ..container::Style::default()
        },
    );
    let by = item.artists.first().map_or("", |artist| &artist.text);
    let words = column![line(&item.title, 15.0, p.ink), line(by, 14.0, p.ink2)];

    let open = item.browse.clone().map(UiMessage::OpenBrowse);
    let hint = open.as_ref().and_then(Hints::hint);
    let card = button(column![sleeve, words].spacing(10.0).width(size))
        .padding(ROW_REACH)
        .style(open_button_style(p, true, 14.0))
        .on_press_maybe(open);
    ahead(card, hint)
}

// ---------------------------------------------------------------------------
// Nothing to show
// ---------------------------------------------------------------------------

fn nothing<'a>(
    summary: &ListeningSummary,
    range: StatsRange,
    p: Palette,
) -> Element<'a, UiMessage> {
    let only_podcasts = summary.hidden_podcasts > 0;
    let (title, words) = if only_podcasts {
        (
            format!("Only podcasts in the last {}", range_name(range)),
            "Podcasts are left out of your music stats by default. Tick “Include podcasts” to include them here.",
        )
    } else if summary.has_any_plays {
        (
            format!("No listening in the last {}", range_name(range)),
            "Try a wider range above, or play something to start counting again.",
        )
    } else {
        (
            "Play something and it starts counting".to_owned(),
            "Your top tracks, artists and hours show up here.",
        )
    };
    let mut content = column![
        text(title)
            .size(26.0)
            .font(FONT_HEADING)
            .line_height(1.4)
            .color(p.ink),
        text(words).size(16.0).line_height(1.4).color(p.ink2),
    ]
    .spacing(12.0)
    .max_width(560.0);
    if only_podcasts {
        let show = button(
            container(text("Include podcasts").size(14.0).font(FONT_SEMIBOLD))
                .height(Length::Fill)
                .align_y(Vertical::Center),
        )
        .height(Length::Fixed(38.0))
        .padding([0.0, 18.0])
        .style(theme::primary_button_style(p))
        .on_press(UiMessage::ListeningToggleIncludePodcasts(true));
        content = content.push(container(show).padding(Padding {
            top: 6.0,
            ..Padding::ZERO
        }));
    }
    content.into()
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

fn open_button_style(
    p: Palette,
    interactive: bool,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(0.09);
    let press_bg = p.ink.scale_alpha(0.15);
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: radius.into(),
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
    fn helpers_format_counts() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(42), "42");
        assert_eq!(format_count(1234), "1,234");
        assert_eq!(format_count(1_000_000), "1,000,000");

        assert_eq!(plays_label(1), "1 play");
        assert_eq!(plays_label(5), "5 plays");
        assert_eq!(plays_label(1250), "1,250 plays");
    }

    #[test]
    fn facts_compare_with_the_stretch_before() {
        let summary = |now, before| ListeningSummary {
            total_seconds: now,
            earlier_seconds: before,
            total_plays: 12,
            unique_tracks: 1,
            unique_artists: 3,
            ..ListeningSummary::default()
        };
        let base = "12 plays of 1 track by 3 artists.";
        assert_eq!(facts(&summary(3600, 0), StatsRange::Week), base);
        assert_eq!(facts(&summary(3600, 3650), StatsRange::Week), base);
        assert_eq!(
            facts(&summary(3600, 600), StatsRange::Week),
            format!("{base} 50\u{a0}min more than the 7 days before.")
        );
        assert_eq!(
            facts(&summary(600, 7800), StatsRange::Year),
            format!("{base} 2\u{a0}h less than the 12 months before.")
        );
    }

    #[test]
    fn albums_fill_the_width() {
        for width in [300.0, 640.0, 904.0, 1500.0] {
            let (count, each) = album_columns(width);
            let used = count as f32 * each + (count - 1) as f32 * ALBUM_GAP;
            let space = width + 2.0 * ROW_REACH;
            assert!(each >= ALBUM_MIN - 1.0);
            assert!(used <= space && space - used < count as f32, "{width}");
        }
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
            range_empty.listening.summary.hidden_podcasts = 4;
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
                hidden_podcasts: 0,
                earlier_seconds: 90_000,
                bars: vec![BarPoint {
                    key: "2026-12-30".to_owned(),
                    label: "30".to_owned(),
                    tooltip: "Wednesday 30 December".to_owned(),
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

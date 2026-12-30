//! Clean-room browsing cards, quick-pick tiles, search feature heroes, mood pills,
//! shelves, grids, section headers, and collection detail headers for `ytmusic-ui`.

use std::borrow::Cow;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, Stack, button, column, container, hover, mouse_area, row, scrollable, space,
    stack, text,
};
use iced::{
    Background, Border, Color, Element, Font, Gradient, Length, Padding, Radians, Shadow, Theme,
    Vector, border, font, gradient,
};
use ytmusic_core::{
    CollectionDownloadProgress, CollectionDownloadState, Item, ItemKind, best_thumbnail,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::theme::{self, Palette, oklch_to_color};
use crate::widgets::controls::{icon_button, play_disc_button};
use crate::widgets::media::{cover, cover_rect, fit_title};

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

/// Interactive callbacks bound to a browsing [`card`].
#[derive(Clone)]
pub struct CardActions<M> {
    pub on_open: M,
    pub on_play: Option<M>,
    pub on_menu: Option<M>,
}

/// Fixed-width browsing card with square artwork (circular for artists),
/// subtle hover surface fill, strictly single-line non-reflowing title and
/// subtitle, optional download badge, and a bottom-right artwork play overlay.
#[allow(clippy::too_many_arguments)]
pub fn card<'a, M: Clone + 'a>(
    item: &'a Item,
    width: f32,
    is_current: bool,
    is_playing: bool,
    is_downloaded: bool,
    images: &'a ImageCache,
    palette: Palette,
    actions: CardActions<M>,
) -> Element<'a, M> {
    const CARD_PAD: f32 = 8.0;

    let card_width = if width.is_finite() {
        width.max(96.0)
    } else {
        176.0
    };
    let art_size = (card_width - CARD_PAD * 2.0).max(64.0);
    let is_artist = item.kind == ItemKind::Artist;
    let thumb_url = best_thumbnail(&item.thumbs, (art_size.ceil() as u32).max(200));
    let play_diameter = (art_size * 0.24).clamp(34.0, 44.0).round();

    let artwork = cover(thumb_url, art_size, 10.0, is_artist, images, palette);
    let mut art_layers: Stack<'a, M> = stack![artwork];

    if is_downloaded {
        art_layers = art_layers.push(
            container(download_artwork_badge())
                .width(Length::Fixed(art_size))
                .height(Length::Fixed(art_size))
                .align_x(Horizontal::Left)
                .align_y(Vertical::Bottom)
                .padding(8.0),
        );
    }

    let show_persistent_play = is_current && actions.on_play.is_some();
    if show_persistent_play && let Some(play_msg) = actions.on_play.clone() {
        art_layers = art_layers.push(
            container(play_disc_button(
                is_playing,
                play_diameter,
                palette,
                (!item.unavailable).then_some(play_msg),
            ))
            .width(Length::Fixed(art_size))
            .height(Length::Fixed(art_size))
            .align_x(Horizontal::Right)
            .align_y(Vertical::Bottom)
            .padding(8.0),
        );
    }

    let artwork_box = art_layers
        .width(Length::Fixed(art_size))
        .height(Length::Fixed(art_size));

    let title_color = if item.unavailable {
        palette.ink3
    } else if is_current {
        palette.accent
    } else {
        palette.ink
    };

    let text_align = if is_artist {
        Horizontal::Center
    } else {
        Horizontal::Left
    };

    let title_label = ellipsize_for_width(&item.title, art_size, 14.0);
    let title_row = container(
        text(title_label)
            .size(14.0)
            .font(FONT_SEMIBOLD)
            .line_height(1.25)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(20.0))
    .align_x(text_align)
    .align_y(Vertical::Center)
    .clip(true);

    let subtitle_raw = item_subtitle(item);
    let sub_color = if item.unavailable {
        palette.ink3.scale_alpha(0.75)
    } else {
        palette.ink2
    };
    let sub_budget = if item.explicit {
        (art_size - 20.0).max(24.0)
    } else {
        art_size
    };
    let subtitle_label = ellipsize_for_width(&subtitle_raw, sub_budget, 12.0).into_owned();
    let subtitle_text = text(subtitle_label)
        .size(12.0)
        .line_height(1.25)
        .color(sub_color)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::None);

    let subtitle_content: Element<'a, M> = if item.explicit {
        row![explicit_badge(palette), subtitle_text]
            .spacing(5.0)
            .align_y(Vertical::Center)
            .into()
    } else {
        subtitle_text.into()
    };

    let subtitle_row = container(subtitle_content)
        .width(Length::Fixed(art_size))
        .height(Length::Fixed(18.0))
        .align_x(text_align)
        .align_y(Vertical::Center)
        .clip(true);

    let card_body = column![
        artwork_box,
        column![title_row, subtitle_row]
            .spacing(2.0)
            .width(Length::Fixed(art_size)),
    ]
    .spacing(9.0)
    .width(Length::Fixed(art_size));

    let card_button = button(card_body)
        .width(Length::Fixed(card_width))
        .padding(Padding {
            top: CARD_PAD,
            right: CARD_PAD,
            bottom: CARD_PAD + 2.0,
            left: CARD_PAD,
        })
        .style(card_surface_style(palette, is_current))
        .on_press(actions.on_open);

    let show_hover_play = !is_current && actions.on_play.is_some();
    let show_hover_menu = actions.on_menu.is_some();

    let interactive_card: Element<'a, M> = if show_hover_play || show_hover_menu {
        let mut overlay_layers: Stack<'a, M> = stack![
            space()
                .width(Length::Fixed(art_size))
                .height(Length::Fixed(art_size))
        ];

        if let Some(menu_msg) = actions.on_menu.clone() {
            overlay_layers = overlay_layers.push(
                container(artwork_menu_button(menu_msg))
                    .width(Length::Fixed(art_size))
                    .height(Length::Fixed(art_size))
                    .align_x(Horizontal::Right)
                    .align_y(Vertical::Top)
                    .padding(6.0),
            );
        }

        if show_hover_play && let Some(play_msg) = actions.on_play {
            overlay_layers = overlay_layers.push(
                container(play_disc_button(
                    false,
                    play_diameter,
                    palette,
                    (!item.unavailable).then_some(play_msg),
                ))
                .width(Length::Fixed(art_size))
                .height(Length::Fixed(art_size))
                .align_x(Horizontal::Right)
                .align_y(Vertical::Bottom)
                .padding(8.0),
            );
        }

        let overlay = container(
            overlay_layers
                .width(Length::Fixed(art_size))
                .height(Length::Fixed(art_size)),
        )
        .width(Length::Fixed(card_width))
        .height(Length::Fixed(CARD_PAD + art_size))
        .padding(Padding {
            top: CARD_PAD,
            right: CARD_PAD,
            bottom: 0.0,
            left: CARD_PAD,
        });

        hover(card_button, overlay)
    } else {
        card_button.into()
    };

    if let Some(menu_msg) = actions.on_menu {
        mouse_area(interactive_card).on_right_press(menu_msg).into()
    } else {
        interactive_card
    }
}

/// Compact horizontal Quick Picks / Jump Back In tile (56px tall, 48px artwork).
///
/// Title and subtitle remain strictly stationary across idle, hovered, and active
/// playback states with fixed-width left artwork and right action slots.
pub fn quick_tile<'a, M: Clone + 'a>(
    item: &'a Item,
    is_current: bool,
    is_playing: bool,
    images: &'a ImageCache,
    palette: Palette,
    on_play: M,
    on_menu: M,
) -> Element<'a, M> {
    let thumb_url = best_thumbnail(&item.thumbs, 120);
    let artwork = cover(
        thumb_url,
        48.0,
        6.0,
        item.kind == ItemKind::Artist,
        images,
        palette,
    );

    let title_color = if item.unavailable {
        palette.ink3
    } else if is_current {
        palette.accent
    } else {
        palette.ink
    };

    let title_row = container(
        text(item.title.as_str())
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .line_height(1.2)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(Length::Fixed(19.0))
    .align_y(Vertical::Center)
    .clip(true);

    let subtitle_raw = item_subtitle(item);
    let subtitle_color = if item.unavailable {
        palette.ink3.scale_alpha(0.75)
    } else {
        palette.ink2
    };
    let subtitle_text = text(subtitle_raw)
        .size(12.0)
        .line_height(1.2)
        .color(subtitle_color)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::None);

    let subtitle_content: Element<'a, M> = if item.explicit {
        row![explicit_badge(palette), subtitle_text]
            .spacing(5.0)
            .align_y(Vertical::Center)
            .into()
    } else {
        subtitle_text.into()
    };

    let subtitle_row = container(subtitle_content)
        .width(Length::Fill)
        .height(Length::Fixed(17.0))
        .align_y(Vertical::Center)
        .clip(true);

    let meta_col = column![title_row, subtitle_row]
        .spacing(2.0)
        .width(Length::Fill);

    let play_btn = play_disc_button(
        is_current && is_playing,
        30.0,
        palette,
        (!item.unavailable).then_some(on_play.clone()),
    );

    let menu_btn = icon_button(
        icons::more(15.0, palette.ink2).into(),
        28.0,
        false,
        palette,
        Some(on_menu.clone()),
    );

    let content = row![artwork, meta_col, play_btn, menu_btn]
        .spacing(10.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fixed(48.0));

    let tile_btn = button(content)
        .width(Length::Fill)
        .height(Length::Fixed(56.0))
        .padding(Padding {
            top: 4.0,
            right: 8.0,
            bottom: 4.0,
            left: 4.0,
        })
        .style(quick_tile_style(palette, is_current))
        .on_press_maybe((!item.unavailable).then_some(on_play));

    mouse_area(tile_btn).on_right_press(on_menu).into()
}

/// Search Top Result hero card rendered on a forced-dark artwork-tinted surface
/// (`Palette::forced_dark`) so crisp white typography and the accent play disc
/// always maintain strong contrast in both Dark and Light modes.
#[allow(clippy::too_many_arguments)]
pub fn feature_card<'a, M: Clone + 'a>(
    item: &'a Item,
    is_current: bool,
    is_playing: bool,
    images: &'a ImageCache,
    dark_palette: Palette,
    on_open: M,
    on_play: Option<M>,
    on_menu: M,
) -> Element<'a, M> {
    let dark = Palette::forced_dark(dark_palette.seed);
    let thumb_url = best_thumbnail(&item.thumbs, 320);

    let artwork: Element<'a, M> = if item.kind == ItemKind::Video {
        cover_rect(thumb_url, 152.0, 86.0, 10.0, images, dark)
    } else {
        cover(
            thumb_url,
            96.0,
            12.0,
            item.kind == ItemKind::Artist,
            images,
            dark,
        )
    };

    let artwork_frame = container(artwork).style(move |_theme| container::Style {
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.36),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        },
        ..container::Style::default()
    });

    let kind_badge = container(
        text(item_kind_label(item.kind).to_uppercase())
            .size(10.5)
            .font(FONT_BOLD)
            .color(dark.accent),
    )
    .padding(Padding::from([3.0_f32, 9.0_f32]))
    .style(move |_theme| container::Style {
        background: Some(Background::Color(dark.accent.scale_alpha(0.16))),
        border: Border {
            color: dark.accent.scale_alpha(0.32),
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let mut badge_row = Row::new()
        .spacing(6.0)
        .align_y(Vertical::Center)
        .push(kind_badge);
    if item.explicit {
        badge_row = badge_row.push(explicit_badge(dark));
    }

    let title_color = if item.unavailable {
        dark.ink3
    } else if is_current {
        dark.accent
    } else {
        dark.ink
    };

    let title_row = container(
        text(item.title.as_str())
            .size(22.0)
            .font(FONT_BOLD)
            .line_height(1.18)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(Length::Fixed(28.0))
    .align_y(Vertical::Center)
    .clip(true);

    let subtitle = item_feature_subtitle(item);
    let subtitle_row = container(
        text(subtitle)
            .size(13.5)
            .font(FONT_MEDIUM)
            .line_height(1.25)
            .color(dark.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(Length::Fixed(20.0))
    .align_y(Vertical::Center)
    .clip(true);

    let meta_col = column![badge_row, title_row, subtitle_row]
        .spacing(6.0)
        .width(Length::Fill);

    let mut actions_row = Row::new().spacing(10.0).align_y(Vertical::Center);
    if let Some(play_msg) = on_play {
        actions_row = actions_row.push(play_disc_button(
            is_current && is_playing,
            46.0,
            dark,
            (!item.unavailable).then_some(play_msg),
        ));
    }
    actions_row = actions_row.push(icon_button(
        icons::more(18.0, dark.ink2).into(),
        36.0,
        false,
        dark,
        Some(on_menu.clone()),
    ));

    let body = row![artwork_frame, meta_col, actions_row]
        .spacing(18.0)
        .align_y(Vertical::Center)
        .width(Length::Fill);

    let card_btn = button(body)
        .width(Length::Fill)
        .padding(Padding::from([18.0_f32, 20.0_f32]))
        .style(feature_card_style(dark, is_current))
        .on_press(on_open);

    mouse_area(card_btn).on_right_press(on_menu).into()
}

/// Compact Moods & Genres rounded pill tile with a crisp 4px left OKLCH accent
/// bar derived deterministically from `accent_index`.
pub fn mood_tile<'a, M: Clone + 'a>(
    item: &'a Item,
    accent_index: usize,
    palette: Palette,
    on_open: M,
) -> Element<'a, M> {
    let accent_color = mood_accent_color(accent_index, palette.dark);

    let accent_bar = container(space().width(Length::Fixed(4.0)).height(Length::Fill))
        .width(Length::Fixed(4.0))
        .height(Length::Fill)
        .style(move |_theme| container::Style {
            background: Some(Background::Color(accent_color)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::Radius {
                    top_left: 9.0,
                    top_right: 0.0,
                    bottom_right: 0.0,
                    bottom_left: 9.0,
                },
            },
            ..container::Style::default()
        });

    let label = container(
        text(item.title.as_str())
            .size(14.0)
            .font(FONT_SEMIBOLD)
            .line_height(1.25)
            .color(palette.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .align_y(Vertical::Center)
    .padding(Padding {
        top: 0.0,
        right: 6.0,
        bottom: 0.0,
        left: 12.0,
    })
    .clip(true);

    let chevron = container(icons::chevron_right(14.0, palette.ink3))
        .padding(Padding {
            top: 0.0,
            right: 10.0,
            bottom: 0.0,
            left: 0.0,
        })
        .align_y(Vertical::Center);

    let content = row![accent_bar, label, chevron]
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fill);

    button(content)
        .width(Length::Fill)
        .height(Length::Fixed(50.0))
        .padding(Padding::from(1.0_f32))
        .clip(true)
        .style(mood_tile_style(palette, accent_color))
        .on_press(on_open)
        .into()
}

/// Consistent section heading with optional 11px uppercase strapline, 22px bold
/// title, and optional right-aligned `"More"` ghost button with chevron.
pub fn section_header<'a, M: Clone + 'a>(
    strapline: Option<&'a str>,
    title: &'a str,
    more_label: Option<&'a str>,
    on_more: Option<M>,
    palette: Palette,
) -> Element<'a, M> {
    let mut heading_col = Column::new().spacing(2.0).width(Length::Fill);

    if let Some(strap) = strapline.map(str::trim).filter(|s| !s.is_empty()) {
        heading_col = heading_col.push(
            text(strap.to_uppercase())
                .size(11.0)
                .font(FONT_SEMIBOLD)
                .line_height(1.2)
                .color(palette.ink3)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );
    }

    heading_col = heading_col.push(
        text(title)
            .size(22.0)
            .font(FONT_BOLD)
            .line_height(1.2)
            .color(palette.ink)
            .shaping(text::Shaping::Auto),
    );

    let mut header_row = Row::new()
        .spacing(12.0)
        .width(Length::Fill)
        .align_y(Vertical::Bottom)
        .push(heading_col);

    if let Some(msg) = on_more {
        let label = more_label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("More");

        let more_btn = button(
            row![
                text(label)
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
                icons::chevron_right(14.0, palette.ink2),
            ]
            .spacing(4.0)
            .align_y(Vertical::Center),
        )
        .padding(Padding::from([6.0_f32, 10.0_f32]))
        .style(theme::ghost_button_style(palette))
        .on_press(msg);

        header_row = header_row.push(more_btn);
    }

    header_row.into()
}

/// Horizontally scrollable card shelf with a subtle floating rounded scrollbar.
pub fn card_shelf<'a, M: 'a>(cards: Vec<Element<'a, M>>, spacing: f32) -> Element<'a, M> {
    if cards.is_empty() {
        return space().height(Length::Fixed(0.0)).into();
    }

    let gap = if spacing.is_finite() {
        spacing.max(0.0)
    } else {
        14.0
    };

    let strip = Row::with_children(cards)
        .spacing(gap)
        .align_y(Vertical::Top)
        .padding(Padding {
            top: 2.0,
            right: 2.0,
            bottom: 10.0,
            left: 2.0,
        });

    scrollable(strip)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new()
                .width(6.0)
                .margin(2.0)
                .scroller_width(6.0),
        ))
        .width(Length::Fill)
        .style(shelf_scrollable_style)
        .into()
}

/// Responsive multi-column grid that pads partial final rows with invisible
/// `Length::Fill` spacers so trailing items keep identical column widths and
/// never stretch awkwardly.
pub fn card_grid<'a, M: 'a>(
    cards: Vec<Element<'a, M>>,
    columns: usize,
    spacing: f32,
) -> Element<'a, M> {
    if cards.is_empty() {
        return space().height(Length::Fixed(0.0)).into();
    }

    let cols = columns.max(1);
    let gap = if spacing.is_finite() {
        spacing.max(0.0)
    } else {
        14.0
    };

    let mut rows: Vec<Element<'a, M>> = Vec::with_capacity(cards.len().div_ceil(cols));
    let mut iter = cards.into_iter();

    loop {
        let mut cells: Vec<Element<'a, M>> = Vec::with_capacity(cols);
        for _ in 0..cols {
            if let Some(card_el) = iter.next() {
                cells.push(
                    container(card_el)
                        .width(Length::Fill)
                        .align_x(Horizontal::Left)
                        .into(),
                );
            } else {
                break;
            }
        }

        if cells.is_empty() {
            break;
        }

        while cells.len() < cols {
            cells.push(space().width(Length::Fill).into());
        }

        rows.push(
            Row::with_children(cells)
                .spacing(gap)
                .width(Length::Fill)
                .into(),
        );
    }

    Column::with_children(rows)
        .spacing(gap)
        .width(Length::Fill)
        .into()
}

/// Display properties for an album, playlist, podcast, or artist [`collection_header`].
#[derive(Debug, Clone)]
pub struct CollectionHeaderProps<'a> {
    pub kind_label: &'a str,
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub description: Option<&'a str>,
    pub facts: &'a [String],
    pub cover_url: Option<&'a str>,
    pub is_playing: bool,
    pub is_saved: Option<bool>,
    pub is_pinned: bool,
    pub download_progress: Option<CollectionDownloadProgress>,
}

/// Interactive callbacks bound to a [`collection_header`] action bar.
#[derive(Clone)]
pub struct CollectionHeaderActions<M> {
    pub on_play: Option<M>,
    pub on_shuffle: Option<M>,
    pub on_toggle_save: Option<M>,
    pub on_download: Option<M>,
    pub on_toggle_pin: Option<M>,
    pub on_menu: Option<M>,
}

impl<M> Default for CollectionHeaderActions<M> {
    fn default() -> Self {
        Self {
            on_play: None,
            on_shuffle: None,
            on_toggle_save: None,
            on_download: None,
            on_toggle_pin: None,
            on_menu: None,
        }
    }
}

/// Album, playlist, podcast, or artist detail header with 200x200 rounded
/// artwork, adaptive [`fit_title`] headline, creator/facts metadata, optional
/// capped description, and full primary/secondary action bar.
pub fn collection_header<'a, M: Clone + 'a>(
    props: CollectionHeaderProps<'a>,
    images: &'a ImageCache,
    palette: Palette,
    actions: CollectionHeaderActions<M>,
) -> Element<'a, M> {
    let is_artist = props.kind_label.trim().eq_ignore_ascii_case("artist");
    let cover_radius = if is_artist { 100.0 } else { 14.0 };

    let cover_el = container(cover(
        props.cover_url,
        200.0,
        14.0,
        is_artist,
        images,
        palette,
    ))
    .style(move |_theme| container::Style {
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: cover_radius.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.44 } else { 0.16 }),
            offset: Vector::new(0.0, 12.0),
            blur_radius: 30.0,
        },
        ..container::Style::default()
    });

    let mut info_col = Column::new().spacing(7.0).width(Length::Fill);

    let kind_trimmed = props.kind_label.trim();
    if !kind_trimmed.is_empty() {
        info_col = info_col.push(
            text(kind_trimmed.to_uppercase())
                .size(11.0)
                .font(FONT_BOLD)
                .line_height(1.2)
                .color(palette.ink3)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );
    }

    info_col = info_col.push(fit_title(props.title, 36.0, 22.0, palette.ink));

    if let Some(sub) = props.subtitle.map(str::trim).filter(|s| !s.is_empty()) {
        info_col = info_col.push(
            text(sub)
                .size(14.5)
                .font(FONT_MEDIUM)
                .line_height(1.3)
                .color(palette.ink2)
                .shaping(text::Shaping::Auto),
        );
    }

    let facts_line = props
        .facts
        .iter()
        .map(|f| f.trim())
        .filter(|f| !f.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");

    if !facts_line.is_empty() {
        info_col = info_col.push(
            text(facts_line)
                .size(13.0)
                .line_height(1.3)
                .color(palette.ink3)
                .shaping(text::Shaping::Auto),
        );
    }

    if let Some(desc) = props.description.map(str::trim).filter(|s| !s.is_empty()) {
        info_col = info_col.push(
            text(truncate_description(desc, 220))
                .size(13.0)
                .line_height(1.4)
                .color(palette.ink3)
                .shaping(text::Shaping::Auto),
        );
    }

    // Action bar: Play disc, Shuffle pill, Save/Library toggle, Download state pill, Pin, More
    let mut action_row = Row::new()
        .spacing(10.0)
        .align_y(Vertical::Center)
        .push(play_disc_button(
            props.is_playing,
            48.0,
            palette,
            actions.on_play,
        ));

    if let Some(shuffle_msg) = actions.on_shuffle {
        let shuffle_pill = button(
            row![
                icons::shuffle(15.0, palette.ink),
                text("Shuffle")
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Vertical::Center),
        )
        .padding(Padding::from([9.0_f32, 16.0_f32]))
        .style(theme::pill_button_style(palette, false))
        .on_press(shuffle_msg);

        action_row = action_row.push(shuffle_pill);
    }

    if props.is_saved.is_some() || actions.on_toggle_save.is_some() {
        let saved = props.is_saved.unwrap_or(false);
        let save_icon = if saved {
            icons::bookmark_check(15.0, palette.on_accent)
        } else {
            icons::bookmark(15.0, palette.ink)
        };
        let save_label = if saved { "Saved" } else { "Save" };

        let save_pill = button(
            row![
                save_icon,
                text(save_label)
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Vertical::Center),
        )
        .padding(Padding::from([9.0_f32, 16.0_f32]))
        .style(theme::pill_button_style(palette, saved))
        .on_press_maybe(actions.on_toggle_save);

        action_row = action_row.push(save_pill);
    }

    if actions.on_download.is_some() || props.download_progress.is_some() {
        action_row = action_row.push(collection_download_button(
            props.download_progress,
            palette,
            actions.on_download,
        ));
    }

    if let Some(pin_msg) = actions.on_toggle_pin {
        let pin_color = if props.is_pinned {
            palette.accent
        } else {
            palette.ink2
        };
        action_row = action_row.push(icon_button(
            icons::pin(16.0, pin_color).into(),
            38.0,
            props.is_pinned,
            palette,
            Some(pin_msg),
        ));
    }

    if let Some(menu_msg) = actions.on_menu {
        action_row = action_row.push(icon_button(
            icons::more(18.0, palette.ink2).into(),
            38.0,
            false,
            palette,
            Some(menu_msg),
        ));
    }

    let action_bar = container(action_row.wrap().vertical_spacing(8.0)).padding(Padding {
        top: 8.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    });

    let right_col = column![info_col, action_bar]
        .spacing(6.0)
        .width(Length::Fill);

    let header_row = row![cover_el, right_col]
        .spacing(24.0)
        .align_y(Vertical::Center)
        .width(Length::Fill);

    container(header_row)
        .width(Length::Fill)
        .padding(Padding::from([20.0_f32, 24.0_f32]))
        .style(collection_header_surface_style(palette))
        .into()
}

// ---------------------------------------------------------------------------
// Internal UI Helpers & Styles
// ---------------------------------------------------------------------------

fn explicit_badge<'a, M: 'a>(palette: Palette) -> Element<'a, M> {
    container(
        text("E")
            .size(9.5)
            .font(FONT_BOLD)
            .line_height(1.0)
            .color(palette.ink2),
    )
    .center(Length::Fixed(15.0))
    .style(move |_theme| container::Style {
        background: Some(Background::Color(palette.raise2)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: 3.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn download_artwork_badge<'a, M: 'a>() -> Element<'a, M> {
    let check_color = oklch_to_color(0.78, 0.17, 152.0, 1.0);
    container(icons::check(12.0, check_color))
        .center(Length::Fixed(22.0))
        .style(|_theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.06, 0.06, 0.09, 0.82))),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.18),
                width: 1.0,
                radius: 999.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
                offset: Vector::new(0.0, 2.0),
                blur_radius: 6.0,
            },
            ..container::Style::default()
        })
        .into()
}

fn artwork_menu_button<'a, M: Clone + 'a>(on_menu: M) -> Element<'a, M> {
    button(
        container(icons::more(14.0, Color::WHITE))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(Length::Fixed(28.0))
    .height(Length::Fixed(28.0))
    .padding(Padding::ZERO)
    .style(|_theme, status| {
        let bg_alpha = match status {
            button::Status::Active => 0.72,
            button::Status::Hovered => 0.88,
            button::Status::Pressed => 0.96,
            button::Status::Disabled => 0.40,
        };
        button::Style {
            background: Some(Background::Color(Color::from_rgba(
                0.06, 0.06, 0.09, bg_alpha,
            ))),
            text_color: Color::WHITE,
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.18),
                width: 1.0,
                radius: 999.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.35),
                offset: Vector::new(0.0, 2.0),
                blur_radius: 8.0,
            },
            ..button::Style::default()
        }
    })
    .on_press(on_menu)
    .into()
}

fn collection_download_button<'a, M: Clone + 'a>(
    progress: Option<CollectionDownloadProgress>,
    palette: Palette,
    on_download: Option<M>,
) -> Element<'a, M> {
    let state = progress
        .map(|p| p.state)
        .unwrap_or(CollectionDownloadState::None);

    let (icon, label): (Element<'a, M>, Cow<'static, str>) = match (state, progress) {
        (CollectionDownloadState::Downloading, Some(p)) => (
            icons::download(15.0, palette.accent).into(),
            Cow::Owned(format!("Downloading {}%", p.percent.min(100))),
        ),
        (CollectionDownloadState::Partial, Some(p)) => {
            let text_label = if p.total > 0 {
                Cow::Owned(format!("Download ({}/{})", p.done, p.total))
            } else {
                Cow::Borrowed("Download remaining")
            };
            (
                icons::circle_arrow_down(15.0, palette.accent).into(),
                text_label,
            )
        }
        (CollectionDownloadState::Done, _) => (
            icons::check_circle(15.0, palette.success).into(),
            Cow::Borrowed("Downloaded"),
        ),
        _ => (
            icons::circle_arrow_down(15.0, palette.ink).into(),
            Cow::Borrowed("Download"),
        ),
    };

    let content = row![
        icon,
        text(label)
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(7.0)
    .align_y(Vertical::Center);

    let btn = button(content)
        .padding(Padding::from([9.0_f32, 16.0_f32]))
        .on_press_maybe(on_download);

    match state {
        CollectionDownloadState::Downloading => btn
            .style(tinted_pill_style(palette, palette.accent, palette.accent))
            .into(),
        CollectionDownloadState::Done => btn
            .style(tinted_pill_style(palette, palette.success, palette.ink))
            .into(),
        CollectionDownloadState::Partial => btn
            .style(tinted_pill_style(palette, palette.accent, palette.ink))
            .into(),
        CollectionDownloadState::None => btn.style(theme::pill_button_style(palette, false)).into(),
    }
}

fn tinted_pill_style(
    p: Palette,
    tint: Color,
    label_color: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let base_alpha = if p.dark { 0.16 } else { 0.12 };
    let hover_alpha = if p.dark { 0.24 } else { 0.18 };
    let press_alpha = if p.dark { 0.30 } else { 0.24 };

    move |_theme, status| {
        let border = Border {
            color: tint.scale_alpha(0.42),
            width: 1.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(tint.scale_alpha(base_alpha))),
                text_color: label_color,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(tint.scale_alpha(hover_alpha))),
                text_color: label_color,
                border: Border {
                    color: tint.scale_alpha(0.68),
                    ..border
                },
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(tint.scale_alpha(press_alpha))),
                text_color: label_color,
                border: Border {
                    color: tint.scale_alpha(0.75),
                    ..border
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(tint.scale_alpha(base_alpha * 0.6))),
                text_color: label_color.scale_alpha(0.60),
                border: Border {
                    color: tint.scale_alpha(0.24),
                    ..border
                },
                ..button::Style::default()
            },
        }
    }
}

fn card_surface_style(
    p: Palette,
    is_current: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let active_bg = if is_current {
        Some(Background::Color(p.accent.scale_alpha(if p.dark {
            0.12
        } else {
            0.08
        })))
    } else {
        None
    };
    let active_border = if is_current {
        p.accent.scale_alpha(0.32)
    } else {
        Color::TRANSPARENT
    };

    move |_theme, status| {
        let base_radius = 12.0.into();
        match status {
            button::Status::Active => button::Style {
                background: active_bg,
                text_color: p.ink,
                border: Border {
                    color: active_border,
                    width: 1.0,
                    radius: base_radius,
                },
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.raise)),
                text_color: p.ink,
                border: Border {
                    color: if is_current {
                        p.accent.scale_alpha(0.45)
                    } else {
                        p.border
                    },
                    width: 1.0,
                    radius: base_radius,
                },
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.raise2)),
                text_color: p.ink,
                border: Border {
                    color: p.border_strong,
                    width: 1.0,
                    radius: base_radius,
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: active_bg,
                text_color: p.ink3,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 1.0,
                    radius: base_radius,
                },
                ..button::Style::default()
            },
        }
    }
}

fn quick_tile_style(
    p: Palette,
    is_current: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let active_bg = if is_current {
        p.accent.scale_alpha(if p.dark { 0.14 } else { 0.09 })
    } else {
        p.surface
    };
    let active_border = if is_current {
        p.accent.scale_alpha(0.36)
    } else {
        p.border
    };

    move |_theme, status| {
        let radius = 10.0.into();
        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(active_bg)),
                text_color: p.ink,
                border: Border {
                    color: active_border,
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.raise)),
                text_color: p.ink,
                border: Border {
                    color: if is_current {
                        p.accent.scale_alpha(0.52)
                    } else {
                        p.border_strong
                    },
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.raise2)),
                text_color: p.ink,
                border: Border {
                    color: p.border_strong,
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.surface.scale_alpha(0.55))),
                text_color: p.ink3,
                border: Border {
                    color: p.border.scale_alpha(0.55),
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            },
        }
    }
}

fn feature_card_style(
    dark: Palette,
    is_current: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let tint_chroma = if dark.seed.vivid {
        dark.seed.chroma.clamp(0.055, 0.095)
    } else {
        (dark.seed.chroma * 0.9).clamp(0.02, 0.045)
    };
    let hue = dark.seed.hue;
    let angle = Radians(std::f32::consts::FRAC_PI_4 * 3.0);

    let active_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.24, tint_chroma, hue, 1.0))
        .add_stop(
            1.0,
            oklch_to_color(0.15, (tint_chroma * 0.45).min(0.032), hue, 1.0),
        );

    let hover_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.28, tint_chroma * 1.08, hue, 1.0))
        .add_stop(
            1.0,
            oklch_to_color(0.175, (tint_chroma * 0.50).min(0.036), hue, 1.0),
        );

    let press_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.21, tint_chroma * 0.95, hue, 1.0))
        .add_stop(
            1.0,
            oklch_to_color(0.135, (tint_chroma * 0.40).min(0.028), hue, 1.0),
        );

    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.34),
        offset: Vector::new(0.0, 10.0),
        blur_radius: 26.0,
    };

    let active_border = if is_current {
        dark.accent.scale_alpha(0.55)
    } else {
        dark.border_strong
    };

    move |_theme, status| {
        let radius = 16.0.into();
        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(active_grad))),
                text_color: dark.ink,
                border: Border {
                    color: active_border,
                    width: 1.0,
                    radius,
                },
                shadow,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(hover_grad))),
                text_color: dark.ink,
                border: Border {
                    color: dark.accent.scale_alpha(0.65),
                    width: 1.0,
                    radius,
                },
                shadow,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(press_grad))),
                text_color: dark.ink,
                border: Border {
                    color: dark.accent.scale_alpha(0.75),
                    width: 1.0,
                    radius,
                },
                shadow: Shadow {
                    offset: Vector::new(0.0, 4.0),
                    blur_radius: 14.0,
                    ..shadow
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(active_grad))),
                text_color: dark.ink3,
                border: Border {
                    color: dark.border,
                    width: 1.0,
                    radius,
                },
                shadow: Shadow::default(),
                ..button::Style::default()
            },
        }
    }
}

fn mood_tile_style(p: Palette, accent: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let radius = 10.0.into();
        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.surface)),
                text_color: p.ink,
                border: Border {
                    color: p.border,
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.raise)),
                text_color: p.ink,
                border: Border {
                    color: accent.scale_alpha(0.55),
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.raise2)),
                text_color: p.ink,
                border: Border {
                    color: accent.scale_alpha(0.78),
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.surface.scale_alpha(0.55))),
                text_color: p.ink3,
                border: Border {
                    color: p.border.scale_alpha(0.55),
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            },
        }
    }
}

fn collection_header_surface_style(p: Palette) -> impl Fn(&Theme) -> container::Style {
    let tint_chroma = if p.seed.vivid {
        (p.seed.chroma * if p.dark { 0.30 } else { 0.16 }).clamp(0.012, 0.048)
    } else {
        (p.seed.chroma * 0.20).clamp(0.004, 0.018)
    };
    let top_color = if p.dark {
        oklch_to_color(0.21, tint_chroma, p.seed.hue, 0.72)
    } else {
        oklch_to_color(0.955, tint_chroma, p.seed.hue, 0.86)
    };
    let bottom_color = p.glass.scale_alpha(if p.dark { 0.56 } else { 0.82 });

    let grad = gradient::Linear::new(Radians(std::f32::consts::PI))
        .add_stop(0.0, top_color)
        .add_stop(1.0, bottom_color);

    let shadow = if p.dark {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.28),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.08),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 20.0,
        }
    };

    move |_theme| container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Gradient(Gradient::Linear(grad))),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 16.0.into(),
        },
        shadow,
        ..container::Style::default()
    }
}

fn shelf_scrollable_style(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let p = theme.palette();
    let rest_thumb = p.text.scale_alpha(0.16);
    let hover_thumb = p.text.scale_alpha(0.34);
    let drag_thumb = p.primary.scale_alpha(0.85);

    let make_rail = |thumb_color: Color, disabled: bool| scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(if disabled {
                Color::TRANSPARENT
            } else {
                thumb_color
            }),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 999.0.into(),
            },
        },
    };

    let auto_scroll = scrollable::AutoScroll {
        background: Background::Color(p.background.scale_alpha(0.88)),
        border: Border {
            color: p.text.scale_alpha(0.22),
            width: 1.0,
            radius: 999.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.30),
            offset: Vector::ZERO,
            blur_radius: 8.0,
        },
        icon: p.text.scale_alpha(0.75),
    };

    let (v_rail, h_rail) = match status {
        scrollable::Status::Active {
            is_horizontal_scrollbar_disabled,
            is_vertical_scrollbar_disabled,
        } => (
            make_rail(rest_thumb, is_vertical_scrollbar_disabled),
            make_rail(rest_thumb, is_horizontal_scrollbar_disabled),
        ),
        scrollable::Status::Hovered {
            is_horizontal_scrollbar_hovered,
            is_vertical_scrollbar_hovered,
            is_horizontal_scrollbar_disabled,
            is_vertical_scrollbar_disabled,
        } => (
            make_rail(
                if is_vertical_scrollbar_hovered {
                    hover_thumb
                } else {
                    rest_thumb
                },
                is_vertical_scrollbar_disabled,
            ),
            make_rail(
                if is_horizontal_scrollbar_hovered {
                    hover_thumb
                } else {
                    rest_thumb
                },
                is_horizontal_scrollbar_disabled,
            ),
        ),
        scrollable::Status::Dragged {
            is_horizontal_scrollbar_dragged,
            is_vertical_scrollbar_dragged,
            is_horizontal_scrollbar_disabled,
            is_vertical_scrollbar_disabled,
        } => (
            make_rail(
                if is_vertical_scrollbar_dragged {
                    drag_thumb
                } else {
                    rest_thumb
                },
                is_vertical_scrollbar_disabled,
            ),
            make_rail(
                if is_horizontal_scrollbar_dragged {
                    drag_thumb
                } else {
                    rest_thumb
                },
                is_horizontal_scrollbar_disabled,
            ),
        ),
    };

    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: v_rail,
        horizontal_rail: h_rail,
        gap: None,
        auto_scroll,
    }
}

// ---------------------------------------------------------------------------
// Text & Color Formatting Helpers
// ---------------------------------------------------------------------------

/// Golden-angle distributed OKLCH accent color for Moods & Genres tiles.
fn mood_accent_color(accent_index: usize, dark: bool) -> Color {
    let hue = (24.0 + (accent_index as f32) * 137.508).rem_euclid(360.0);
    if dark {
        oklch_to_color(0.72, 0.17, hue, 1.0)
    } else {
        oklch_to_color(0.56, 0.18, hue, 1.0)
    }
}

fn item_kind_label(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Song => "Song",
        ItemKind::Video => "Video",
        ItemKind::Episode => "Episode",
        ItemKind::Album => "Album",
        ItemKind::Playlist => "Playlist",
        ItemKind::Artist => "Artist",
        ItemKind::Podcast => "Podcast",
        ItemKind::Mood => "Mood",
        ItemKind::Other => "Music",
    }
}

fn item_subtitle(item: &Item) -> String {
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

    let details = item
        .details
        .iter()
        .map(|link| link.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");

    if !details.is_empty() {
        return details;
    }

    if let Some(album) = &item.album {
        let text = album.text.trim();
        if !text.is_empty() {
            return text.to_string();
        }
    }

    if let Some(plays) = &item.plays {
        let text = plays.trim();
        if !text.is_empty() {
            return text.to_string();
        }
    }

    item_kind_label(item.kind).to_string()
}

fn item_feature_subtitle(item: &Item) -> String {
    let mut parts: Vec<String> = Vec::new();

    let artists = item
        .artists
        .iter()
        .map(|link| link.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if !artists.is_empty() {
        parts.push(artists);
    }

    if let Some(album) = &item.album {
        let album_text = album.text.trim();
        if !album_text.is_empty() && !parts.iter().any(|p| p == album_text) {
            parts.push(album_text.to_string());
        }
    }

    for detail in &item.details {
        let text = detail.text.trim();
        if !text.is_empty() && !parts.iter().any(|p| p == text) {
            parts.push(text.to_string());
        }
    }

    if let Some(plays) = &item.plays {
        let text = plays.trim();
        if !text.is_empty() && !parts.iter().any(|p| p == text) {
            parts.push(text.to_string());
        }
    }

    if let Some(duration) = &item.duration {
        let text = duration.trim();
        if !text.is_empty() && !parts.iter().any(|p| p == text) {
            parts.push(text.to_string());
        }
    }

    if parts.is_empty() {
        item_kind_label(item.kind).to_string()
    } else {
        parts.join(" · ")
    }
}

/// Estimates single-line glyph advance and appends `…` when text would exceed
/// `max_width_px`. Always paired with `text::Wrapping::None` + `clip(true)` so
/// cards never wrap, jump, or overflow regardless of script or font metrics.
fn ellipsize_for_width<'a>(input: &'a str, max_width_px: f32, font_size: f32) -> Cow<'a, str> {
    let trimmed = input.trim();
    if trimmed.is_empty() || !max_width_px.is_finite() || max_width_px <= 0.0 || font_size <= 0.0 {
        return Cow::Borrowed(trimmed);
    }

    let char_width = |ch: char| -> f32 {
        match ch {
            'i' | 'l' | 'I' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' | ' ' | '·' => {
                font_size * 0.32
            }
            'm' | 'w' | 'M' | 'W' | '@' | '%' => font_size * 0.82,
            c if is_wide_glyph(c) => font_size * 1.0,
            c if c.is_ascii_uppercase() => font_size * 0.64,
            _ => font_size * 0.54,
        }
    };

    let total_px: f32 = trimmed.chars().map(char_width).sum();
    if total_px <= max_width_px {
        return Cow::Borrowed(trimmed);
    }

    let ellipsis_px = font_size * 0.72;
    let budget = (max_width_px - ellipsis_px).max(0.0);
    let mut used = 0.0_f32;
    let mut end_byte = 0usize;

    for (idx, ch) in trimmed.char_indices() {
        let w = char_width(ch);
        if used + w > budget && end_byte > 0 {
            break;
        }
        used += w;
        end_byte = idx + ch.len_utf8();
        if used >= budget {
            break;
        }
    }

    let prefix = trimmed[..end_byte].trim_end();
    if prefix.is_empty() {
        Cow::Borrowed("…")
    } else {
        let mut out = String::with_capacity(prefix.len() + 3);
        out.push_str(prefix);
        out.push('…');
        Cow::Owned(out)
    }
}

fn is_wide_glyph(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x2FFFD
    )
}

fn truncate_description<'a>(input: &'a str, max_chars: usize) -> Cow<'a, str> {
    let trimmed = input.trim();
    if max_chars == 0 || trimmed.chars().count() <= max_chars {
        return Cow::Borrowed(trimmed);
    }

    let mut cut_byte = trimmed.len();
    for (count, (idx, _)) in trimmed.char_indices().enumerate() {
        if count == max_chars {
            cut_byte = idx;
            break;
        }
    }

    let slice = &trimmed[..cut_byte];
    let clean_cut = slice
        .rfind(char::is_whitespace)
        .filter(|&pos| pos >= cut_byte / 2)
        .unwrap_or(cut_byte);

    let prefix = trimmed[..clean_cut].trim_end();
    let mut out = String::with_capacity(prefix.len() + 3);
    out.push_str(prefix);
    out.push('…');
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::{Link, Thumbnail};

    #[derive(Clone)]
    enum Msg {
        Open,
        Play,
        Shuffle,
        Save,
        Download,
        Pin,
        Menu,
        More,
    }

    fn sample_item(kind: ItemKind, title: &str) -> Item {
        Item {
            key: format!("key:{title}"),
            kind,
            title: title.to_string(),
            artists: vec![Link {
                text: "Artist One".to_string(),
                browse: None,
            }],
            album: Some(Link {
                text: "Sample Album".to_string(),
                browse: None,
            }),
            details: vec![Link {
                text: "2025".to_string(),
                browse: None,
            }],
            thumbs: vec![Thumbnail {
                url: "https://example.com/art.jpg".to_string(),
                width: 544,
                height: 544,
            }],
            duration: Some("3:42".to_string()),
            plays: Some("1.2M plays".to_string()),
            explicit: true,
            unavailable: false,
            video_id: Some("vid123".to_string()),
            playlist_id: Some("PL123".to_string()),
            set_video_id: None,
            play: None,
            shuffle: None,
            radio: None,
            browse: None,
            like_status: None,
            in_library: Some(false),
            library_tokens: None,
        }
    }

    #[test]
    fn ellipsize_preserves_short_and_truncates_long_utf8_cleanly() {
        assert_eq!(
            ellipsize_for_width("Short Title", 180.0, 14.0),
            "Short Title"
        );

        let long = "An Extraordinarily Long Album Title That Must Ellipsize Without Wrapping";
        let clipped = ellipsize_for_width(long, 150.0, 14.0);
        assert!(clipped.ends_with('…'));
        assert!(clipped.len() < long.len());

        let cjk = "夜に駆ける・東京ミッドナイトサウンドトラック完全版";
        let clipped_cjk = ellipsize_for_width(cjk, 120.0, 14.0);
        assert!(clipped_cjk.ends_with('…'));
        assert!(clipped_cjk.chars().count() < cjk.chars().count());
    }

    #[test]
    fn mood_accents_spread_distinctly_across_indices() {
        let c0 = mood_accent_color(0, true);
        let c1 = mood_accent_color(1, true);
        let c2 = mood_accent_color(2, true);
        assert_ne!(c0, c1);
        assert_ne!(c1, c2);
        assert_ne!(c0, c2);
    }

    #[test]
    fn feature_subtitle_deduplicates_and_formats_metadata() {
        let item = sample_item(ItemKind::Song, "Midnight City");
        assert_eq!(
            item_feature_subtitle(&item),
            "Artist One · Sample Album · 2025 · 1.2M plays · 3:42"
        );
    }

    #[test]
    fn all_card_and_header_widgets_construct_in_dark_and_light_modes() {
        let images = ImageCache::new();
        let seed = Seed {
            hue: 215.0,
            chroma: 0.16,
            vivid: true,
        };
        let album = sample_item(ItemKind::Album, "Neon Horizons");
        let artist = sample_item(ItemKind::Artist, "Aurora Echo");
        let video = sample_item(ItemKind::Video, "Live Studio Session");
        let mood = sample_item(ItemKind::Mood, "Focus & Deep Work");
        let facts = vec![
            "2025".to_string(),
            "12 songs".to_string(),
            "44 min".to_string(),
        ];

        for dark in [true, false] {
            let p = Palette::build(seed, dark);

            let c1 = card(
                &album,
                180.0,
                false,
                false,
                true,
                &images,
                p,
                CardActions {
                    on_open: Msg::Open,
                    on_play: Some(Msg::Play),
                    on_menu: Some(Msg::Menu),
                },
            );
            let c2 = card(
                &artist,
                180.0,
                true,
                true,
                false,
                &images,
                p,
                CardActions {
                    on_open: Msg::Open,
                    on_play: Some(Msg::Play),
                    on_menu: None,
                },
            );
            let _shelf = card_shelf(vec![c1, c2], 14.0);

            let qt = quick_tile(&album, true, false, &images, p, Msg::Play, Msg::Menu);
            let mt = mood_tile(&mood, 3, p, Msg::Open);
            let _grid = card_grid(vec![qt, mt], 3, 12.0);
            let _empty_grid: Element<'_, Msg> = card_grid(Vec::new(), 4, 12.0);
            let _empty_shelf: Element<'_, Msg> = card_shelf(Vec::new(), 12.0);

            let _hero_song = feature_card(
                &album,
                true,
                true,
                &images,
                p,
                Msg::Open,
                Some(Msg::Play),
                Msg::Menu,
            );
            let _hero_video = feature_card(
                &video,
                false,
                false,
                &images,
                p,
                Msg::Open,
                Some(Msg::Play),
                Msg::Menu,
            );

            let _hdr = section_header(
                Some("FOR YOU"),
                "Listen Again",
                Some("More all"),
                Some(Msg::More),
                p,
            );

            for dl_state in [
                None,
                Some(CollectionDownloadProgress {
                    total: 12,
                    done: 0,
                    percent: 0,
                    state: CollectionDownloadState::None,
                }),
                Some(CollectionDownloadProgress {
                    total: 12,
                    done: 5,
                    percent: 42,
                    state: CollectionDownloadState::Downloading,
                }),
                Some(CollectionDownloadProgress {
                    total: 12,
                    done: 6,
                    percent: 50,
                    state: CollectionDownloadState::Partial,
                }),
                Some(CollectionDownloadProgress {
                    total: 12,
                    done: 12,
                    percent: 100,
                    state: CollectionDownloadState::Done,
                }),
            ] {
                let _coll = collection_header(
                    CollectionHeaderProps {
                        kind_label: "Album",
                        title: "Neon Horizons (Deluxe Edition)",
                        subtitle: Some("Aurora Echo"),
                        description: Some("A lush synthwave journey recorded live."),
                        facts: &facts,
                        cover_url: Some("https://example.com/art.jpg"),
                        is_playing: true,
                        is_saved: Some(true),
                        is_pinned: true,
                        download_progress: dl_state,
                    },
                    &images,
                    p,
                    CollectionHeaderActions {
                        on_play: Some(Msg::Play),
                        on_shuffle: Some(Msg::Shuffle),
                        on_toggle_save: Some(Msg::Save),
                        on_download: Some(Msg::Download),
                        on_toggle_pin: Some(Msg::Pin),
                        on_menu: Some(Msg::Menu),
                    },
                );
            }
        }
    }
}

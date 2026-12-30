//! Clean-room browsing cards, quick-pick tiles, editorial feature heroes, mood
//! tiles, shelves, grids, section headers, and open collection headers for
//! `ytmusic-ui`.

use std::borrow::Cow;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Id, Row, Stack, button, column, container, hover, image, mouse_area, row, scrollable,
    space, stack, text,
};
use iced::{
    Background, Border, Color, ContentFit, Element, Gradient, Length, Padding, Radians, Shadow,
    Theme, Vector, border, gradient,
};
use lucide_icons::iced as lc;
use ytmusic_core::{
    CollectionDownloadProgress, CollectionDownloadState, Item, ItemKind, best_thumbnail,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::theme::{
    FONT_BOLD, FONT_EXTRABOLD, FONT_MEDIUM, FONT_SEMIBOLD, Palette, oklch_to_color,
};
use crate::widgets::controls::{play_disc_button, solid_pause_glyph, solid_play_glyph};
use crate::widgets::media::fit_title;

/// Maximum total width (`248px`) for 16:9 wide music-video cards so ~3 wide
/// cards fit cleanly across a desktop shelf instead of oversized billboards.
const MAX_WIDE_CARD_WIDTH: f32 = 248.0;

/// Always-dark hero base surface (`#1b1718`) for editorial feature cards.
const FEATURE_BASE: Color = Color::from_rgba(27.0 / 255.0, 23.0 / 255.0, 24.0 / 255.0, 1.0);

/// Deep bottom-right readability anchor (`#120f10`) for feature card washes.
const FEATURE_DEEP: Color = Color::from_rgba(18.0 / 255.0, 15.0 / 255.0, 16.0 / 255.0, 1.0);

/// Interactive callbacks bound to a browsing [`card`].
#[derive(Clone)]
pub struct CardActions<M> {
    pub on_open: M,
    pub on_play: Option<M>,
    pub on_menu: Option<M>,
}

/// Borderless fixed-width browsing card matching `Card.vue`: `12px` padding,
/// `16px` hover surface radius (`var(--hover)`), square artwork (`10px` radius,
/// `50%` circle for artists) cast with `--shadow-sleeve`, stationary Mona Sans
/// `15px` / `13px` title and subtitle, hover-only `30px` overflow menu button
/// at top-right, and a `48px` (proportionally scaled on narrow rails) accent
/// play disc revealed only on hover or while actively playing.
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
    const CARD_PAD: f32 = 12.0;

    let card_width = if width.is_finite() {
        width.max(96.0)
    } else {
        176.0
    };
    let art_size = (card_width - CARD_PAD * 2.0).max(64.0);
    let is_artist = item.kind == ItemKind::Artist;
    let art_radius = if is_artist { art_size * 0.5 } else { 10.0 };
    let thumb_url = best_thumbnail(&item.thumbs, (art_size.ceil() as u32).max(200));
    let play_diameter = 48.0_f32.min((art_size * 0.32).round()).max(34.0);
    let play_inset = if is_artist {
        (art_size * 0.04).round().max(4.0)
    } else {
        10.0
    };

    let artwork = container(borderless_cover(
        thumb_url,
        art_size,
        art_size,
        border::radius(art_radius),
        is_artist,
        images,
        palette,
    ))
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(art_size))
    .style(move |_theme| container::Style {
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: art_radius.into(),
        },
        shadow: sleeve_shadow(palette.dark),
        ..container::Style::default()
    });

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

    let title_label = ellipsize_for_width(&item.title, art_size, 15.0);
    let title_row = container(
        text(title_label)
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .line_height(1.3)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(21.0))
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
    let subtitle_label = ellipsize_for_width(&subtitle_raw, sub_budget, 13.0).into_owned();
    let subtitle_text = text(subtitle_label)
        .size(13.0)
        .line_height(1.38)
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
        .height(Length::Fixed(19.0))
        .align_x(text_align)
        .align_y(Vertical::Center)
        .clip(true);

    let card_body = column![
        artwork_box,
        column![title_row, subtitle_row]
            .spacing(2.0)
            .width(Length::Fixed(art_size)),
    ]
    .spacing(12.0)
    .width(Length::Fixed(art_size));

    let card_button = button(card_body)
        .width(Length::Fixed(card_width))
        .padding(Padding::from(CARD_PAD))
        .style(card_surface_style(palette))
        .on_press(actions.on_open);

    let show_persistent_play = is_current && actions.on_play.is_some();
    let show_hover_play = !is_current && actions.on_play.is_some();
    let show_hover_menu = actions.on_menu.is_some();

    let base_card: Element<'a, M> =
        if show_persistent_play && let Some(play_msg) = actions.on_play.clone() {
            let persistent_play = container(
                container(card_play_button(
                    is_playing,
                    play_diameter,
                    palette,
                    (!item.unavailable).then_some(play_msg),
                ))
                .width(Length::Fixed(art_size))
                .height(Length::Fixed(art_size))
                .align_x(Horizontal::Right)
                .align_y(Vertical::Bottom)
                .padding(play_inset),
            )
            .width(Length::Fixed(card_width))
            .height(Length::Fixed(CARD_PAD + art_size))
            .padding(Padding {
                top: CARD_PAD,
                right: CARD_PAD,
                bottom: 0.0,
                left: CARD_PAD,
            });

            stack![card_button, persistent_play].into()
        } else {
            card_button.into()
        };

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
                    .padding(8.0),
            );
        }

        if show_hover_play && let Some(play_msg) = actions.on_play {
            overlay_layers = overlay_layers.push(
                container(card_play_button(
                    false,
                    play_diameter,
                    palette,
                    (!item.unavailable).then_some(play_msg),
                ))
                .width(Length::Fixed(art_size))
                .height(Length::Fixed(art_size))
                .align_x(Horizontal::Right)
                .align_y(Vertical::Bottom)
                .padding(play_inset),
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

        hover(base_card, overlay)
    } else {
        base_card
    };

    if let Some(menu_msg) = actions.on_menu {
        mouse_area(interactive_card).on_right_press(menu_msg).into()
    } else {
        interactive_card
    }
}

/// Borderless fixed-width `16:9` music video browsing card matching `Card.vue`
/// `:wide="true"`, capped at `248px` total width (`12px` padding, `10px` cover
/// radius, `--shadow-sleeve`, hover-only `30px` overflow menu button and accent
/// play disc).
#[allow(clippy::too_many_arguments)]
pub fn wide_card<'a, M: Clone + 'a>(
    item: &'a Item,
    width: f32,
    is_current: bool,
    is_playing: bool,
    is_downloaded: bool,
    images: &'a ImageCache,
    palette: Palette,
    actions: CardActions<M>,
) -> Element<'a, M> {
    const CARD_PAD: f32 = 12.0;

    let card_width = if width.is_finite() {
        width.clamp(200.0, MAX_WIDE_CARD_WIDTH)
    } else {
        MAX_WIDE_CARD_WIDTH
    };
    let art_w = (card_width - CARD_PAD * 2.0).max(160.0);
    let art_h = (art_w * 9.0 / 16.0).round();
    let thumb_url = best_thumbnail(&item.thumbs, (art_w.ceil() as u32).max(400));
    let play_diameter = 42.0_f32.min((art_h * 0.36).round()).max(34.0);

    let artwork = container(borderless_cover(
        thumb_url,
        art_w,
        art_h,
        border::radius(10.0),
        false,
        images,
        palette,
    ))
    .width(Length::Fixed(art_w))
    .height(Length::Fixed(art_h))
    .style(move |_theme| container::Style {
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        },
        shadow: sleeve_shadow(palette.dark),
        ..container::Style::default()
    });

    let mut art_layers: Stack<'a, M> = stack![artwork];

    if is_downloaded {
        art_layers = art_layers.push(
            container(download_artwork_badge())
                .width(Length::Fixed(art_w))
                .height(Length::Fixed(art_h))
                .align_x(Horizontal::Left)
                .align_y(Vertical::Bottom)
                .padding(8.0),
        );
    }

    let artwork_box = art_layers
        .width(Length::Fixed(art_w))
        .height(Length::Fixed(art_h));

    let title_color = if item.unavailable {
        palette.ink3
    } else if is_current {
        palette.accent
    } else {
        palette.ink
    };

    let title_label = ellipsize_for_width(&item.title, art_w, 15.0);
    let title_row = container(
        text(title_label)
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .line_height(1.3)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(art_w))
    .height(Length::Fixed(21.0))
    .align_x(Horizontal::Left)
    .align_y(Vertical::Center)
    .clip(true);

    let subtitle_raw = item_subtitle(item);
    let sub_color = if item.unavailable {
        palette.ink3.scale_alpha(0.75)
    } else {
        palette.ink2
    };
    let sub_budget = if item.explicit {
        (art_w - 20.0).max(24.0)
    } else {
        art_w
    };
    let subtitle_label = ellipsize_for_width(&subtitle_raw, sub_budget, 13.0).into_owned();
    let subtitle_text = text(subtitle_label)
        .size(13.0)
        .line_height(1.38)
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
        .width(Length::Fixed(art_w))
        .height(Length::Fixed(19.0))
        .align_x(Horizontal::Left)
        .align_y(Vertical::Center)
        .clip(true);

    let card_body = column![
        artwork_box,
        column![title_row, subtitle_row]
            .spacing(2.0)
            .width(Length::Fixed(art_w)),
    ]
    .spacing(12.0)
    .width(Length::Fixed(art_w));

    let card_button = button(card_body)
        .width(Length::Fixed(card_width))
        .padding(Padding::from(CARD_PAD))
        .style(card_surface_style(palette))
        .on_press(actions.on_open);

    let show_persistent_play = is_current && actions.on_play.is_some();
    let show_hover_play = !is_current && actions.on_play.is_some();
    let show_hover_menu = actions.on_menu.is_some();

    let base_card: Element<'a, M> =
        if show_persistent_play && let Some(play_msg) = actions.on_play.clone() {
            let persistent_play = container(
                container(card_play_button(
                    is_playing,
                    play_diameter,
                    palette,
                    (!item.unavailable).then_some(play_msg),
                ))
                .width(Length::Fixed(art_w))
                .height(Length::Fixed(art_h))
                .align_x(Horizontal::Right)
                .align_y(Vertical::Bottom)
                .padding(10.0),
            )
            .width(Length::Fixed(card_width))
            .height(Length::Fixed(CARD_PAD + art_h))
            .padding(Padding {
                top: CARD_PAD,
                right: CARD_PAD,
                bottom: 0.0,
                left: CARD_PAD,
            });

            stack![card_button, persistent_play].into()
        } else {
            card_button.into()
        };

    let interactive_card: Element<'a, M> = if show_hover_play || show_hover_menu {
        let mut overlay_layers: Stack<'a, M> = stack![
            space()
                .width(Length::Fixed(art_w))
                .height(Length::Fixed(art_h))
        ];

        if let Some(menu_msg) = actions.on_menu.clone() {
            overlay_layers = overlay_layers.push(
                container(artwork_menu_button(menu_msg))
                    .width(Length::Fixed(art_w))
                    .height(Length::Fixed(art_h))
                    .align_x(Horizontal::Right)
                    .align_y(Vertical::Top)
                    .padding(8.0),
            );
        }

        if show_hover_play && let Some(play_msg) = actions.on_play {
            overlay_layers = overlay_layers.push(
                container(card_play_button(
                    false,
                    play_diameter,
                    palette,
                    (!item.unavailable).then_some(play_msg),
                ))
                .width(Length::Fixed(art_w))
                .height(Length::Fixed(art_h))
                .align_x(Horizontal::Right)
                .align_y(Vertical::Bottom)
                .padding(10.0),
            );
        }

        let overlay = container(
            overlay_layers
                .width(Length::Fixed(art_w))
                .height(Length::Fixed(art_h)),
        )
        .width(Length::Fixed(card_width))
        .height(Length::Fixed(CARD_PAD + art_h))
        .padding(Padding {
            top: CARD_PAD,
            right: CARD_PAD,
            bottom: 0.0,
            left: CARD_PAD,
        });

        hover(base_card, overlay)
    } else {
        base_card
    };

    if let Some(menu_msg) = actions.on_menu {
        mouse_area(interactive_card).on_right_press(menu_msg).into()
    } else {
        interactive_card
    }
}

/// Borderless horizontal Quick Picks tile matching `Tile.vue`: `66px` tall,
/// `12px` radius, flush-left `66×66` square artwork, `14px` gap, translucent
/// `ink @ 8%` rest surface (`16%` hover), Mona Sans `15px` / `13px` typography,
/// and a shadowless `38px` accent play disc at `right: 12px` revealed only on
/// hover or while `is_current` (right-click opens the context menu).
pub fn quick_tile<'a, M: Clone + 'a>(
    item: &'a Item,
    is_current: bool,
    is_playing: bool,
    images: &'a ImageCache,
    palette: Palette,
    on_play: M,
    on_menu: M,
) -> Element<'a, M> {
    const TILE_HEIGHT: f32 = 66.0;
    const TILE_RADIUS: f32 = 12.0;
    const PLAY_DIAMETER: f32 = 38.0;
    const PLAY_RIGHT_PAD: f32 = 12.0;

    let thumb_url = best_thumbnail(&item.thumbs, 132);
    let art_radius = border::Radius {
        top_left: TILE_RADIUS,
        top_right: 0.0,
        bottom_right: 0.0,
        bottom_left: TILE_RADIUS,
    };
    let artwork = borderless_cover(
        thumb_url,
        TILE_HEIGHT,
        TILE_HEIGHT,
        art_radius,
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
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .line_height(1.35)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(Length::Fixed(21.0))
    .align_y(Vertical::Center)
    .clip(true);

    let subtitle_raw = item_subtitle(item);
    let subtitle_color = if item.unavailable {
        palette.ink3.scale_alpha(0.75)
    } else {
        palette.ink2
    };
    let subtitle_text = text(subtitle_raw)
        .size(13.0)
        .line_height(1.35)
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
        .height(Length::Fixed(18.0))
        .align_y(Vertical::Center)
        .clip(true);

    let meta_col = column![title_row, subtitle_row]
        .spacing(1.0)
        .width(Length::Fill);

    let content = row![artwork, meta_col]
        .spacing(14.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fixed(TILE_HEIGHT));

    let text_right_pad = if is_current {
        PLAY_RIGHT_PAD + PLAY_DIAMETER + 10.0
    } else {
        14.0
    };

    let tile_btn = button(content)
        .width(Length::Fill)
        .height(Length::Fixed(TILE_HEIGHT))
        .padding(Padding {
            top: 0.0,
            right: text_right_pad,
            bottom: 0.0,
            left: 0.0,
        })
        .clip(true)
        .style(quick_tile_style(palette, is_current))
        .on_press_maybe((!item.unavailable).then_some(on_play.clone()));

    let interactive_tile: Element<'a, M> = if is_current {
        let persistent_play = container(tile_play_button(
            is_playing,
            PLAY_DIAMETER,
            palette,
            (!item.unavailable).then_some(on_play),
        ))
        .width(Length::Fill)
        .height(Length::Fixed(TILE_HEIGHT))
        .align_x(Horizontal::Right)
        .align_y(Vertical::Center)
        .padding(Padding {
            top: 0.0,
            right: PLAY_RIGHT_PAD,
            bottom: 0.0,
            left: 0.0,
        });

        stack![tile_btn, persistent_play]
            .width(Length::Fill)
            .height(Length::Fixed(TILE_HEIGHT))
            .into()
    } else {
        let play_overlay = container(tile_play_button(
            false,
            PLAY_DIAMETER,
            palette,
            (!item.unavailable).then_some(on_play),
        ))
        .width(Length::Fill)
        .height(Length::Fixed(TILE_HEIGHT))
        .align_x(Horizontal::Right)
        .align_y(Vertical::Center)
        .padding(Padding {
            top: 0.0,
            right: PLAY_RIGHT_PAD,
            bottom: 0.0,
            left: 0.0,
        });

        hover(tile_btn, play_overlay)
    };

    mouse_area(interactive_tile).on_right_press(on_menu).into()
}

/// Editorial hero card rendered on an always-dark `#1b1718` surface with a
/// deep tinted artwork wash, `18px` corners, `--shadow-sleeve`, zero border,
/// and a permanently visible crisp white `42px` play disc (`#fff` / `#000`,
/// `20px` icon) matching `Feature.vue`.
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
    let thumb_url = best_thumbnail(&item.thumbs, 400);

    let is_artist = item.kind == ItemKind::Artist;
    let (art_w, art_h, art_radius) = if item.kind == ItemKind::Video {
        (160.0_f32, 90.0_f32, 10.0_f32)
    } else if is_artist {
        (112.0_f32, 112.0_f32, 56.0_f32)
    } else {
        (112.0_f32, 112.0_f32, 10.0_f32)
    };

    let artwork = feature_cover(
        thumb_url,
        art_w,
        art_h,
        border::radius(art_radius),
        is_artist,
        images,
    );

    let artwork_frame = container(artwork)
        .width(Length::Fixed(art_w))
        .height(Length::Fixed(art_h))
        .style(move |_theme| container::Style {
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: art_radius.into(),
            },
            shadow: sleeve_shadow(true),
            ..container::Style::default()
        });

    let kind_badge = container(
        text(item_kind_label(item.kind).to_uppercase())
            .size(10.5)
            .font(FONT_BOLD)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.90)),
    )
    .padding(Padding::from([3.0_f32, 9.0_f32]))
    .style(|_theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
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
        Color::from_rgba(1.0, 1.0, 1.0, 0.48)
    } else {
        Color::WHITE
    };

    let title_row = container(
        text(item.title.as_str())
            .size(20.0)
            .font(FONT_EXTRABOLD)
            .line_height(1.2)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(Length::Fixed(26.0))
    .align_y(Vertical::Center)
    .clip(true);

    let subtitle = item_feature_subtitle(item);
    let subtitle_row = container(
        text(subtitle)
            .size(13.5)
            .font(FONT_MEDIUM)
            .line_height(1.32)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.78))
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(Length::Fixed(20.0))
    .align_y(Vertical::Center)
    .clip(true);

    let meta_col = column![badge_row, title_row, subtitle_row]
        .spacing(5.0)
        .width(Length::Fill);

    let mut actions_row = Row::new().spacing(10.0).align_y(Vertical::Center);
    if let Some(play_msg) = on_play {
        actions_row = actions_row.push(white_play_disc_button(
            is_current && is_playing,
            42.0,
            (!item.unavailable).then_some(play_msg),
        ));
    }
    actions_row = actions_row.push(feature_menu_button(on_menu.clone()));

    let body = row![artwork_frame, meta_col, actions_row]
        .spacing(18.0)
        .align_y(Vertical::Center)
        .width(Length::Fill);

    let card_btn = button(body)
        .width(Length::Fill)
        .padding(Padding::from([18.0_f32, 18.0_f32]))
        .clip(true)
        .style(feature_card_style(dark))
        .on_press(on_open);

    mouse_area(card_btn).on_right_press(on_menu).into()
}

/// Vertical editorial poster card matching `Feature.vue` (e.g. Home's lead
/// playlist/album shelf such as `"Hits by decade"`): `18px` corner radius,
/// always-dark `#1b1718` surface, zero border, `--shadow-sleeve`, full-bleed
/// square artwork fading smoothly into the dark base, `18px` ExtraBold white
/// title, `13px` `white @ 0.72` detail copy, and a `42px` white circular play
/// disc anchored bottom-right (`14px` inset) on hover or while actively
/// playing/current.
#[allow(clippy::too_many_arguments)]
pub fn vertical_feature_card<'a, M: Clone + 'a>(
    item: &'a Item,
    width: f32,
    is_current: bool,
    is_playing: bool,
    images: &'a ImageCache,
    dark_palette: Palette,
    actions: CardActions<M>,
) -> Element<'a, M> {
    let dark = Palette::forced_dark(dark_palette.seed);
    let card_w = if width.is_finite() {
        width.clamp(200.0, 270.0)
    } else {
        240.0
    };
    let thumb_url = best_thumbnail(&item.thumbs, (card_w.ceil() as u32).max(400));

    let art_top_radius = border::Radius {
        top_left: 18.0,
        top_right: 18.0,
        bottom_right: 0.0,
        bottom_left: 0.0,
    };

    let artwork = feature_cover(
        thumb_url,
        card_w,
        card_w,
        art_top_radius,
        item.kind == ItemKind::Artist,
        images,
    );

    // Smooth dark bottom scrim melting the square artwork seamlessly into `#1b1718`.
    let fade_scrim = container(
        space()
            .width(Length::Fixed(card_w))
            .height(Length::Fixed(card_w)),
    )
    .width(Length::Fixed(card_w))
    .height(Length::Fixed(card_w))
    .style(|_theme| {
        let grad = gradient::Linear::new(Radians(std::f32::consts::PI))
            .add_stop(0.0, Color::TRANSPARENT)
            .add_stop(0.54, Color::TRANSPARENT)
            .add_stop(0.76, FEATURE_BASE.scale_alpha(0.44))
            .add_stop(0.90, FEATURE_BASE.scale_alpha(0.86))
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

    let has_play = actions.on_play.is_some();
    let title_color = if item.unavailable {
        Color::from_rgba(1.0, 1.0, 1.0, 0.48)
    } else if is_current {
        dark.accent
    } else {
        Color::WHITE
    };

    let title_budget = (card_w - 36.0).max(80.0);
    let title_label = ellipsize_for_width(&item.title, title_budget, 18.0);
    let title_row = container(
        text(title_label)
            .size(18.0)
            .font(FONT_EXTRABOLD)
            .line_height(1.2)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .height(Length::Fixed(23.0))
    .align_y(Vertical::Center)
    .clip(true);

    let detail_str = item_vertical_feature_detail(item);
    let detail_row = container(
        text(detail_str)
            .size(13.0)
            .line_height(1.32)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.72))
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(Length::Fill)
    .height(Length::Fixed(35.0))
    .padding(Padding {
        top: 0.0,
        right: if has_play { 54.0 } else { 0.0 },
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
        top: 10.0,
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
        .style(vertical_feature_card_style(dark))
        .on_press(actions.on_open);

    let interactive: Element<'a, M> = if let Some(play_msg) = actions.on_play {
        let play_disc = white_play_disc_button(
            is_current && is_playing,
            42.0,
            (!item.unavailable).then_some(play_msg),
        );
        let play_overlay = container(play_disc)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Right)
            .align_y(Vertical::Bottom)
            .padding(14.0);

        if is_current {
            stack![card_btn, play_overlay]
                .width(Length::Fixed(card_w))
                .into()
        } else {
            hover(card_btn, play_overlay)
        }
    } else {
        card_btn.into()
    };

    if let Some(menu_msg) = actions.on_menu {
        mouse_area(interactive).on_right_press(menu_msg).into()
    } else {
        interactive
    }
}

/// Borderless Moods & Genres tile matching `Sections.vue`'s `.mood`: `92px`
/// tall, `14px` radius, `14px 16px` padding, full-bleed `150deg` OKLCH tinted
/// gradient darkened toward the bottom for crisp bottom-left `17px` bold white
/// typography, brightening on hover.
pub fn mood_tile<'a, M: Clone + 'a>(
    item: &'a Item,
    accent_index: usize,
    palette: Palette,
    on_open: M,
) -> Element<'a, M> {
    const MOOD_HEIGHT: f32 = 92.0;

    let label = container(
        text(item.title.as_str())
            .size(17.0)
            .font(FONT_BOLD)
            .line_height(1.12)
            .color(Color::WHITE)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Horizontal::Left)
    .align_y(Vertical::Bottom)
    .clip(true);

    button(label)
        .width(Length::Fill)
        .height(Length::Fixed(MOOD_HEIGHT))
        .padding(Padding::from([14.0_f32, 16.0_f32]))
        .clip(true)
        .style(mood_tile_style(palette, accent_index))
        .on_press(on_open)
        .into()
}

/// Editorial section heading matching `Shelf.vue` + `Sections.vue`: `25px`
/// ExtraBold `palette.ink` title (`line-height: 1.15`), calmed sentence-case
/// strapline (prepended into the title for `"MORE FROM"` / `"SIMILAR TO"` lead
/// straps, otherwise placed underneath at `14px` `palette.ink2`), and an
/// optional right-aligned borderless `.button.quiet` `"Show all"` button.
pub fn section_header<'a, M: Clone + 'a>(
    strapline: Option<&'a str>,
    title: &'a str,
    more_label: Option<&'a str>,
    on_more: Option<M>,
    palette: Palette,
) -> Element<'a, M> {
    shelf_header_with_nav(strapline, title, more_label, on_more, None, None, palette)
}

/// Editorial shelf heading matching `Shelf.vue` + `Sections.vue` with optional
/// right-aligned `"Show all"` button and crisp `32×32` circular `<` `>` scroll
/// arrow buttons (`ink @ 0.09` fill, `ink2 -> ink` chevrons, `6px` gap).
pub fn shelf_header_with_nav<'a, M: Clone + 'a>(
    strapline: Option<&'a str>,
    title: &'a str,
    more_label: Option<&'a str>,
    on_more: Option<M>,
    on_scroll_prev: Option<M>,
    on_scroll_next: Option<M>,
    palette: Palette,
) -> Element<'a, M> {
    let clean_title = title.trim();
    let clean_strap = strapline.map(str::trim).filter(|s| !s.is_empty());

    let (display_title, display_strap): (Cow<'a, str>, Option<Cow<'a, str>>) = match clean_strap {
        Some(strap) if !clean_title.is_empty() && is_lead_strapline(strap) => (
            Cow::Owned(format!("{} {clean_title}", calm_strapline(strap))),
            None,
        ),
        Some(strap) if clean_title.is_empty() => (calm_strapline(strap), None),
        Some(strap) => (Cow::Borrowed(clean_title), Some(calm_strapline(strap))),
        None => (Cow::Borrowed(clean_title), None),
    };

    let mut heading_col = Column::new().spacing(3.0).width(Length::Fill);

    if !display_title.is_empty() {
        let title_el: Element<'a, M> = if let Some(msg) = on_more.clone() {
            button(
                text(display_title)
                    .size(25.0)
                    .font(FONT_EXTRABOLD)
                    .line_height(1.15)
                    .shaping(text::Shaping::Auto),
            )
            .padding(Padding::ZERO)
            .style(section_title_button_style(palette))
            .on_press(msg)
            .into()
        } else {
            text(display_title)
                .size(25.0)
                .font(FONT_EXTRABOLD)
                .line_height(1.15)
                .color(palette.ink)
                .shaping(text::Shaping::Auto)
                .into()
        };
        heading_col = heading_col.push(title_el);
    }

    if let Some(strap) = display_strap.filter(|s| !s.is_empty()) {
        heading_col = heading_col.push(
            text(strap)
                .size(14.0)
                .line_height(1.35)
                .color(palette.ink2)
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
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .center_y(Length::Fill),
        )
        .height(Length::Fixed(38.0))
        .padding(Padding::from([0.0_f32, 18.0_f32]))
        .style(section_more_button_style(palette))
        .on_press(msg);

        header_row = header_row.push(more_btn);
    }

    if on_scroll_prev.is_some() || on_scroll_next.is_some() {
        header_row = header_row.push(shelf_nav_arrows(on_scroll_prev, on_scroll_next, palette));
    }

    header_row.into()
}

/// Pair of crisp borderless `32×32` circular `<` `>` horizontal shelf scroll
/// buttons matching `Shelf.vue` (`ink @ 0.09` rest fill, `ink @ 0.15` hover,
/// `ink2 -> ink` chevron, `6px` gap).
pub fn shelf_nav_arrows<'a, M: Clone + 'a>(
    on_prev: Option<M>,
    on_next: Option<M>,
    palette: Palette,
) -> Element<'a, M> {
    let prev_btn = button(
        container(lc::icon_chevron_left().size(16.0))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(Length::Fixed(32.0))
    .height(Length::Fixed(32.0))
    .padding(Padding::ZERO)
    .style(shelf_arrow_button_style(palette))
    .on_press_maybe(on_prev);

    let next_btn = button(
        container(lc::icon_chevron_right().size(16.0))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(Length::Fixed(32.0))
    .height(Length::Fixed(32.0))
    .padding(Padding::ZERO)
    .style(shelf_arrow_button_style(palette))
    .on_press_maybe(on_next);

    row![prev_btn, next_btn]
        .spacing(6.0)
        .align_y(Vertical::Center)
        .into()
}

/// Horizontally scrollable card shelf with a completely hidden scrollbar
/// (`scrollbar-width: none` parity with `Shelf.vue`) and generous bottom
/// clearance so `--shadow-sleeve` never clips.
pub fn card_shelf<'a, M: 'a>(cards: Vec<Element<'a, M>>, spacing: f32) -> Element<'a, M> {
    card_shelf_inner(cards, spacing, None)
}

/// Horizontally scrollable card shelf with a deterministic [`Id`] so shelf
/// header `<` / `>` buttons can scroll the rail programmatically.
pub fn card_shelf_with_id<'a, M: 'a>(
    id: impl Into<Id>,
    cards: Vec<Element<'a, M>>,
    spacing: f32,
) -> Element<'a, M> {
    card_shelf_inner(cards, spacing, Some(id.into()))
}

fn card_shelf_inner<'a, M: 'a>(
    cards: Vec<Element<'a, M>>,
    spacing: f32,
    id: Option<Id>,
) -> Element<'a, M> {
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
            top: 4.0,
            right: 4.0,
            bottom: 20.0,
            left: 4.0,
        });

    let mut scroller = scrollable(strip)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new()
                .width(0.0)
                .margin(0.0)
                .scroller_width(0.0),
        ))
        .width(Length::Fill)
        .style(shelf_scrollable_style);

    if let Some(widget_id) = id {
        scroller = scroller.id(widget_id);
    }

    scroller.into()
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

/// Open, borderless album, playlist, podcast, or artist detail header matching
/// `CollectionHeader.vue`: `240×240` cover (`14px` radius, circle for artists)
/// cast with `--shadow-float`, bold adaptive [`fit_title`] (`56px..24px`),
/// inline `.by` creator/facts metadata, a single loud `58px` accent
/// [`play_disc_button`] (`margin-right: 10px`), and clean `46px` circular
/// `.icon-button.big` actions.
pub fn collection_header<'a, M: Clone + 'a>(
    props: CollectionHeaderProps<'a>,
    images: &'a ImageCache,
    palette: Palette,
    actions: CollectionHeaderActions<M>,
) -> Element<'a, M> {
    const COVER_SIZE: f32 = 240.0;
    const ACTION_ICON_BTN: f32 = 46.0;

    let is_artist = props.kind_label.trim().eq_ignore_ascii_case("artist");
    let cover_radius = if is_artist { COVER_SIZE * 0.5 } else { 14.0 };

    let cover_el = container(borderless_cover(
        props.cover_url,
        COVER_SIZE,
        COVER_SIZE,
        border::radius(cover_radius),
        is_artist,
        images,
        palette,
    ))
    .width(Length::Fixed(COVER_SIZE))
    .height(Length::Fixed(COVER_SIZE))
    .style(move |_theme| container::Style {
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: cover_radius.into(),
        },
        shadow: float_shadow(palette.dark),
        ..container::Style::default()
    });

    let mut info_col = Column::new().spacing(8.0).width(Length::Fill);

    let kind_trimmed = props.kind_label.trim();
    if !kind_trimmed.is_empty() {
        info_col = info_col.push(
            text(kind_trimmed)
                .size(14.0)
                .font(FONT_SEMIBOLD)
                .line_height(1.25)
                .color(palette.ink)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );
    }

    info_col = info_col.push(fit_title(props.title, 56.0, 24.0, palette.ink));

    if let Some(desc) = props.description.map(str::trim).filter(|s| !s.is_empty()) {
        info_col = info_col.push(
            container(
                text(truncate_description(desc, 220))
                    .size(14.0)
                    .line_height(1.42)
                    .color(palette.ink.scale_alpha(0.74))
                    .shaping(text::Shaping::Auto),
            )
            .max_width(640.0)
            .padding(Padding {
                top: 6.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }),
        );
    }

    let mut by_row = Row::new().spacing(10.0).align_y(Vertical::Center);
    let mut has_meta = false;

    if let Some(sub) = props.subtitle.map(str::trim).filter(|s| !s.is_empty()) {
        has_meta = true;
        by_row = by_row.push(
            text(sub)
                .size(15.0)
                .font(FONT_BOLD)
                .line_height(1.3)
                .color(palette.ink)
                .shaping(text::Shaping::Auto),
        );
    }

    let facts_line = props
        .facts
        .iter()
        .map(|f| f.trim())
        .filter(|f| !f.is_empty())
        .collect::<Vec<_>>()
        .join(", ");

    if !facts_line.is_empty() {
        has_meta = true;
        by_row = by_row.push(
            text(facts_line)
                .size(14.0)
                .line_height(1.35)
                .color(palette.ink.scale_alpha(0.78))
                .shaping(text::Shaping::Auto),
        );
    }

    if has_meta {
        info_col = info_col.push(
            container(by_row.wrap().vertical_spacing(4.0)).padding(Padding {
                top: 6.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }),
        );
    }

    let hero_row = row![cover_el, info_col]
        .spacing(30.0)
        .align_y(Vertical::Bottom)
        .width(Length::Fill);

    // Action bar: single loud 58px accent play disc + 46px borderless circular icon buttons
    let primary_play = container(play_disc_button(
        props.is_playing,
        58.0,
        palette,
        actions.on_play,
    ))
    .padding(Padding {
        top: 0.0,
        right: 10.0,
        bottom: 0.0,
        left: 0.0,
    });

    let mut action_row = Row::new()
        .spacing(10.0)
        .align_y(Vertical::Center)
        .push(primary_play);

    if let Some(shuffle_msg) = actions.on_shuffle {
        action_row = action_row.push(borderless_icon_button(
            icons::shuffle(22.0, palette.ink2).into(),
            ACTION_ICON_BTN,
            palette,
            Some(shuffle_msg),
        ));
    }

    if props.is_saved.is_some() || actions.on_toggle_save.is_some() {
        let saved = props.is_saved.unwrap_or(false);
        let enabled = actions.on_toggle_save.is_some();
        let save_color = if saved {
            if enabled {
                palette.accent
            } else {
                palette.accent.scale_alpha(0.32)
            }
        } else if enabled {
            palette.ink2
        } else {
            palette.ink2.scale_alpha(0.32)
        };
        let save_icon = if saved {
            icons::bookmark_check(22.0, save_color)
        } else {
            icons::bookmark(22.0, save_color)
        };

        action_row = action_row.push(borderless_icon_button(
            save_icon.into(),
            ACTION_ICON_BTN,
            palette,
            actions.on_toggle_save,
        ));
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
        action_row = action_row.push(borderless_icon_button(
            icons::pin(21.0, pin_color).into(),
            ACTION_ICON_BTN,
            palette,
            Some(pin_msg),
        ));
    }

    if let Some(menu_msg) = actions.on_menu {
        action_row = action_row.push(borderless_icon_button(
            icons::more(24.0, palette.ink2).into(),
            ACTION_ICON_BTN,
            palette,
            Some(menu_msg),
        ));
    }

    let action_bar = action_row.wrap().vertical_spacing(10.0);

    column![hero_row, action_bar]
        .spacing(26.0)
        .width(Length::Fill)
        .padding(Padding {
            top: 16.0,
            right: 0.0,
            bottom: 20.0,
            left: 0.0,
        })
        .into()
}

// ---------------------------------------------------------------------------
// Internal UI Helpers & Borderless Styles
// ---------------------------------------------------------------------------

fn sleeve_shadow(dark: bool) -> Shadow {
    if dark {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.38),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 28.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.18),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 22.0,
        }
    }
}

fn float_shadow(dark: bool) -> Shadow {
    if dark {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.50),
            offset: Vector::new(0.0, 18.0),
            blur_radius: 50.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.20),
            offset: Vector::new(0.0, 16.0),
            blur_radius: 44.0,
        }
    }
}

/// Renders borderless artwork clipped cleanly to `radius`, falling back to a
/// translucent `ink @ 0.08` placeholder with a music-note or artist silhouette
/// glyph until cached (matching `Cover.vue`).
/// Compensates for `iced_wgpu 0.14.0`'s `image.wgsl` corner swizzle where
/// `rounded_box_sdf` reads `(tl, tr, br, bl)` as visual `(br, bl, tl, tr)`.
const fn image_shader_radius(r: border::Radius) -> border::Radius {
    border::Radius {
        top_left: r.bottom_right,
        top_right: r.bottom_left,
        bottom_right: r.top_left,
        bottom_left: r.top_right,
    }
}

fn borderless_cover<'a, M: 'a>(
    url: Option<&str>,
    width: f32,
    height: f32,
    radius: border::Radius,
    round: bool,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, M> {
    if let Some(handle) = url
        .filter(|u| !u.is_empty())
        .and_then(|u| images.get(u))
        .cloned()
    {
        let img = image(handle)
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .content_fit(ContentFit::Cover)
            .border_radius(image_shader_radius(radius));

        container(img)
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .clip(true)
            .style(move |_theme| container::Style {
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
            icons::user(icon_size, palette.ink3)
        } else {
            icons::music(icon_size, palette.ink3)
        };

        container(glyph)
            .center_x(Length::Fixed(width))
            .center_y(Length::Fixed(height))
            .clip(true)
            .style(move |_theme| container::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.08))),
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

/// Renders artwork on always-dark editorial feature cards with `Feature.vue`'s
/// `rgb(255 255 255 / 0.06)` blank frame and `rgb(255 255 255 / 0.35)` glyph.
fn feature_cover<'a, M: 'a>(
    url: Option<&str>,
    width: f32,
    height: f32,
    radius: border::Radius,
    round: bool,
    images: &'a ImageCache,
) -> Element<'a, M> {
    if let Some(handle) = url
        .filter(|u| !u.is_empty())
        .and_then(|u| images.get(u))
        .cloned()
    {
        let img = image(handle)
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .content_fit(ContentFit::Cover)
            .border_radius(image_shader_radius(radius));

        container(img)
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .clip(true)
            .style(move |_theme| container::Style {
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
        let fallback_color = Color::from_rgba(1.0, 1.0, 1.0, 0.35);
        let glyph = if round {
            icons::user(40.0, fallback_color)
        } else {
            icons::music(40.0, fallback_color)
        };

        container(glyph)
            .center_x(Length::Fixed(width))
            .center_y(Length::Fixed(height))
            .clip(true)
            .style(move |_theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.06))),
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

fn explicit_badge<'a, M: 'a>(palette: Palette) -> Element<'a, M> {
    container(
        text("E")
            .size(10.0)
            .font(FONT_BOLD)
            .line_height(1.0)
            .color(palette.ink),
    )
    .center(Length::Fixed(14.0))
    .style(move |_theme| container::Style {
        background: Some(Background::Color(palette.ink.scale_alpha(0.24))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 2.0.into(),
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
            background: Some(Background::Color(Color::from_rgba(0.06, 0.06, 0.09, 0.80))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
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
        container(icons::more(16.0, Color::WHITE))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .width(Length::Fixed(30.0))
    .height(Length::Fixed(30.0))
    .padding(Padding::ZERO)
    .style(|_theme, status| {
        let bg_alpha = match status {
            button::Status::Active => 0.64,
            button::Status::Hovered => 0.86,
            button::Status::Pressed => 0.94,
            button::Status::Disabled => 0.38,
        };
        button::Style {
            background: Some(Background::Color(Color::from_rgba(
                0.06, 0.06, 0.09, bg_alpha,
            ))),
            text_color: Color::WHITE,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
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

/// Accent play disc for browsing cards matching `Card.vue`'s `.play`
/// (`box-shadow: 0 8px 20px rgb(0 0 0 / 0.4)`, `20px` icon at `48px`).
fn card_play_button<'a, M: Clone + 'a>(
    playing: bool,
    diameter: f32,
    palette: Palette,
    on_press: Option<M>,
) -> Element<'a, M> {
    let icon_size = (diameter * 0.42).round().clamp(14.0, 22.0);
    let icon_color = if on_press.is_some() {
        palette.on_accent
    } else {
        palette.on_accent.scale_alpha(0.55)
    };

    let glyph: Element<'a, M> = if playing {
        solid_pause_glyph(icon_size, icon_color)
    } else {
        solid_play_glyph(icon_size, icon_color)
    };

    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, 0.40),
        offset: Vector::new(0.0, 8.0),
        blur_radius: 20.0,
    };

    button(container(glyph).center(Length::Fill))
        .width(Length::Fixed(diameter))
        .height(Length::Fixed(diameter))
        .padding(Padding::ZERO)
        .on_press_maybe(on_press)
        .style(move |_theme, status| {
            let border = Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 999.0.into(),
            };
            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(palette.accent)),
                    text_color: palette.on_accent,
                    border,
                    shadow,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.accent_hover)),
                    text_color: palette.on_accent,
                    border,
                    shadow,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.accent.scale_alpha(0.90))),
                    text_color: palette.on_accent,
                    border,
                    shadow: Shadow {
                        offset: Vector::new(0.0, 4.0),
                        blur_radius: 12.0,
                        ..shadow
                    },
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(palette.accent.scale_alpha(0.38))),
                    text_color: palette.on_accent.scale_alpha(0.55),
                    border,
                    shadow: Shadow::default(),
                    ..button::Style::default()
                },
            }
        })
        .into()
}

/// Shadowless `38px` accent play disc for Quick Picks tiles matching `Tile.vue`
/// (zero box-shadow, `18px` play/pause glyph).
fn tile_play_button<'a, M: Clone + 'a>(
    playing: bool,
    diameter: f32,
    palette: Palette,
    on_press: Option<M>,
) -> Element<'a, M> {
    let icon_color = if on_press.is_some() {
        palette.on_accent
    } else {
        palette.on_accent.scale_alpha(0.55)
    };

    let glyph: Element<'a, M> = if playing {
        solid_pause_glyph(18.0, icon_color)
    } else {
        solid_play_glyph(18.0, icon_color)
    };

    button(container(glyph).center(Length::Fill))
        .width(Length::Fixed(diameter))
        .height(Length::Fixed(diameter))
        .padding(Padding::ZERO)
        .on_press_maybe(on_press)
        .style(move |_theme, status| {
            let border = Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 999.0.into(),
            };
            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(palette.accent)),
                    text_color: palette.on_accent,
                    border,
                    shadow: Shadow::default(),
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.accent_hover)),
                    text_color: palette.on_accent,
                    border,
                    shadow: Shadow::default(),
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.accent.scale_alpha(0.88))),
                    text_color: palette.on_accent,
                    border,
                    shadow: Shadow::default(),
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(palette.accent.scale_alpha(0.38))),
                    text_color: palette.on_accent.scale_alpha(0.55),
                    border,
                    shadow: Shadow::default(),
                    ..button::Style::default()
                },
            }
        })
        .into()
}

/// Inverted crisp monochrome white play/pause disc (`#fff` / `#000`, `20px`
/// solid filled glyph) used on dark editorial feature cards (`Feature.vue`).
fn white_play_disc_button<'a, M: Clone + 'a>(
    playing: bool,
    diameter: f32,
    on_press: Option<M>,
) -> Element<'a, M> {
    let icon_size = (diameter * 0.46).round().clamp(16.0, 24.0);
    let icon_color = if on_press.is_some() {
        Color::BLACK
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.45)
    };

    let glyph: Element<'a, M> = if playing {
        solid_pause_glyph(icon_size, icon_color)
    } else {
        solid_play_glyph(icon_size, icon_color)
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

fn feature_menu_button<'a, M: Clone + 'a>(on_menu: M) -> Element<'a, M> {
    button(container(icons::more(18.0, Color::from_rgba(1.0, 1.0, 1.0, 0.82))).center(Length::Fill))
        .width(Length::Fixed(36.0))
        .height(Length::Fixed(36.0))
        .padding(Padding::ZERO)
        .on_press(on_menu)
        .style(|_theme, status| {
            let border = Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 999.0.into(),
            };
            match status {
                button::Status::Active => button::Style {
                    background: None,
                    text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.82),
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14))),
                    text_color: Color::WHITE,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.22))),
                    text_color: Color::WHITE,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: None,
                    text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.34),
                    border,
                    ..button::Style::default()
                },
            }
        })
        .into()
}

fn borderless_icon_button<'a, M: Clone + 'a>(
    icon: Element<'a, M>,
    size: f32,
    palette: Palette,
    on_press: Option<M>,
) -> Element<'a, M> {
    button(container(icon).center(Length::Fill))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .padding(Padding::ZERO)
        .on_press_maybe(on_press)
        .style(move |_theme, status| {
            let border = Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 999.0.into(),
            };
            match status {
                button::Status::Active => button::Style {
                    background: None,
                    text_color: palette.ink2,
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
                    text_color: palette.ink,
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

fn collection_download_button<'a, M: Clone + 'a>(
    progress: Option<CollectionDownloadProgress>,
    palette: Palette,
    on_download: Option<M>,
) -> Element<'a, M> {
    let state = progress
        .map(|p| p.state)
        .unwrap_or(CollectionDownloadState::None);
    let enabled = on_download.is_some();

    match (state, progress) {
        (CollectionDownloadState::Downloading, Some(p)) => {
            let content = row![
                icons::download(16.0, palette.accent),
                text(format!("{}%", p.percent.min(100)))
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Vertical::Center);

            button(container(content).center_y(Length::Fill))
                .height(Length::Fixed(38.0))
                .padding(Padding::from([0.0_f32, 16.0_f32]))
                .on_press_maybe(on_download)
                .style(collection_tinted_pill_style(
                    palette,
                    palette.accent,
                    palette.accent,
                ))
                .into()
        }
        (CollectionDownloadState::Partial, Some(p)) => {
            let text_label: Cow<'static, str> = if p.total > 0 {
                Cow::Owned(format!("{}/{}", p.done, p.total))
            } else {
                Cow::Borrowed("Finish download")
            };
            let content = row![
                icons::circle_arrow_down(16.0, palette.accent),
                text(text_label)
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Vertical::Center);

            button(container(content).center_y(Length::Fill))
                .height(Length::Fixed(38.0))
                .padding(Padding::from([0.0_f32, 16.0_f32]))
                .on_press_maybe(on_download)
                .style(collection_pill_style(palette))
                .into()
        }
        (CollectionDownloadState::Done, _) => {
            let color = if enabled {
                palette.accent
            } else {
                palette.accent.scale_alpha(0.32)
            };
            borderless_icon_button(
                icons::circle_arrow_down(22.0, color).into(),
                46.0,
                palette,
                on_download,
            )
        }
        _ => {
            let color = if enabled {
                palette.ink2
            } else {
                palette.ink2.scale_alpha(0.32)
            };
            borderless_icon_button(
                icons::circle_arrow_down(22.0, color).into(),
                46.0,
                palette,
                on_download,
            )
        }
    }
}

fn collection_pill_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 19.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.12))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.20))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.26))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.06))),
                text_color: p.ink.scale_alpha(0.45),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn collection_tinted_pill_style(
    p: Palette,
    tint: Color,
    label_color: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let base_alpha = if p.dark { 0.16 } else { 0.12 };
    let hover_alpha = if p.dark { 0.24 } else { 0.18 };
    let press_alpha = if p.dark { 0.30 } else { 0.24 };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 19.0.into(),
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
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(tint.scale_alpha(press_alpha))),
                text_color: label_color,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(tint.scale_alpha(base_alpha * 0.5))),
                text_color: label_color.scale_alpha(0.45),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn section_title_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border::default();

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: None,
                text_color: p.ink.scale_alpha(0.84),
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: None,
                text_color: p.ink.scale_alpha(0.72),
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

fn section_more_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 19.0.into(),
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

fn card_surface_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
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

fn quick_tile_style(
    p: Palette,
    _is_current: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 12.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.08))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.16))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.20))),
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

fn feature_card_style(dark: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let tint_chroma = if dark.seed.vivid {
        dark.seed.chroma.clamp(0.06, 0.11)
    } else {
        (dark.seed.chroma * 0.95).clamp(0.024, 0.052)
    };
    let hue = dark.seed.hue;
    let angle = Radians(std::f32::consts::FRAC_PI_4 * 3.0);

    let active_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.27, tint_chroma, hue, 1.0))
        .add_stop(0.55, FEATURE_BASE)
        .add_stop(1.0, FEATURE_DEEP);

    let hover_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.31, tint_chroma * 1.08, hue, 1.0))
        .add_stop(
            0.58,
            oklch_to_color(0.215, (tint_chroma * 0.35).min(0.032), hue, 1.0),
        )
        .add_stop(1.0, FEATURE_BASE);

    let press_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.23, tint_chroma * 0.92, hue, 1.0))
        .add_stop(0.55, FEATURE_BASE)
        .add_stop(1.0, FEATURE_DEEP);

    let shadow = sleeve_shadow(true);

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
            button::Status::Hovered => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(hover_grad))),
                text_color: Color::WHITE,
                border,
                shadow,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(press_grad))),
                text_color: Color::WHITE,
                border,
                shadow: Shadow {
                    offset: Vector::new(0.0, 5.0),
                    blur_radius: 16.0,
                    ..shadow
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(active_grad))),
                text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.45),
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
        }
    }
}

fn vertical_feature_card_style(dark: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let tint_chroma = if dark.seed.vivid {
        dark.seed.chroma.clamp(0.04, 0.08)
    } else {
        (dark.seed.chroma * 0.75).clamp(0.018, 0.036)
    };
    let hue = dark.seed.hue;
    let angle = Radians(std::f32::consts::PI);

    // Keep `0.0..=0.78` anchored to exact `FEATURE_BASE` so the square cover's
    // bottom fade scrim melts seamlessly into the card base with zero seam.
    let active_grad = gradient::Linear::new(angle)
        .add_stop(0.0, FEATURE_BASE)
        .add_stop(0.78, FEATURE_BASE)
        .add_stop(1.0, FEATURE_DEEP);

    let hover_grad = gradient::Linear::new(angle)
        .add_stop(0.0, FEATURE_BASE)
        .add_stop(0.78, FEATURE_BASE)
        .add_stop(1.0, oklch_to_color(0.185, tint_chroma, hue, 1.0));

    let press_grad = gradient::Linear::new(angle)
        .add_stop(0.0, FEATURE_BASE)
        .add_stop(0.78, FEATURE_BASE)
        .add_stop(1.0, FEATURE_DEEP);

    let shadow = sleeve_shadow(true);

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
            button::Status::Hovered => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(hover_grad))),
                text_color: Color::WHITE,
                border,
                shadow,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(press_grad))),
                text_color: Color::WHITE,
                border,
                shadow: Shadow {
                    offset: Vector::new(0.0, 5.0),
                    blur_radius: 16.0,
                    ..shadow
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(FEATURE_BASE)),
                text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.45),
                border,
                shadow: Shadow::default(),
                ..button::Style::default()
            },
        }
    }
}

fn shelf_arrow_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.09))),
                text_color: p.ink2,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.15))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.21))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.05))),
                text_color: p.ink3.scale_alpha(0.38),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn mood_tile_style(
    _p: Palette,
    accent_index: usize,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hue = mood_hue(accent_index);
    let angle = Radians(150.0_f32.to_radians());

    let active_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.55, 0.16, hue, 1.0))
        .add_stop(0.55, oklch_to_color(0.40, 0.12, hue, 1.0))
        .add_stop(1.0, oklch_to_color(0.24, 0.075, hue, 1.0));

    let hover_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.62, 0.175, hue, 1.0))
        .add_stop(0.55, oklch_to_color(0.46, 0.135, hue, 1.0))
        .add_stop(1.0, oklch_to_color(0.29, 0.085, hue, 1.0));

    let press_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.48, 0.145, hue, 1.0))
        .add_stop(0.55, oklch_to_color(0.35, 0.11, hue, 1.0))
        .add_stop(1.0, oklch_to_color(0.20, 0.065, hue, 1.0));

    let disabled_grad = gradient::Linear::new(angle)
        .add_stop(0.0, oklch_to_color(0.40, 0.08, hue, 0.65))
        .add_stop(1.0, oklch_to_color(0.22, 0.04, hue, 0.65));

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 14.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(active_grad))),
                text_color: Color::WHITE,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(hover_grad))),
                text_color: Color::WHITE,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(press_grad))),
                text_color: Color::WHITE,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Gradient(Gradient::Linear(disabled_grad))),
                text_color: Color::from_rgba(1.0, 1.0, 1.0, 0.45),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn shelf_scrollable_style(theme: &Theme, _status: scrollable::Status) -> scrollable::Style {
    let p = theme.palette();

    let hidden_rail = || scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(Color::TRANSPARENT),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 0.0.into(),
            },
        },
    };

    let auto_scroll = scrollable::AutoScroll {
        background: Background::Color(p.background.scale_alpha(0.88)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.30),
            offset: Vector::ZERO,
            blur_radius: 8.0,
        },
        icon: p.text.scale_alpha(0.75),
    };

    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: hidden_rail(),
        horizontal_rail: hidden_rail(),
        gap: None,
        auto_scroll,
    }
}

// ---------------------------------------------------------------------------
// Text & Color Formatting Helpers
// ---------------------------------------------------------------------------

fn mood_hue(accent_index: usize) -> f32 {
    (24.0 + (accent_index as f32) * 137.508).rem_euclid(360.0)
}

/// Golden-angle distributed OKLCH accent color for Moods & Genres tiles.
#[cfg(test)]
fn mood_accent_color(accent_index: usize, dark: bool) -> Color {
    let hue = mood_hue(accent_index);
    if dark {
        oklch_to_color(0.72, 0.17, hue, 1.0)
    } else {
        oklch_to_color(0.56, 0.18, hue, 1.0)
    }
}

fn is_lead_strapline(strap: &str) -> bool {
    let Some(last_word) = strap
        .split(|c: char| !c.is_alphanumeric())
        .rfind(|w| !w.is_empty())
    else {
        return false;
    };
    last_word.eq_ignore_ascii_case("from")
        || last_word.eq_ignore_ascii_case("to")
        || last_word.eq_ignore_ascii_case("with")
}

fn calm_strapline(input: &str) -> Cow<'_, str> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Cow::Borrowed("");
    }
    let has_letter = trimmed.chars().any(char::is_alphabetic);
    if has_letter && trimmed == trimmed.to_uppercase() {
        let mut chars = trimmed.chars();
        let mut out = String::with_capacity(trimmed.len());
        if let Some(first) = chars.next() {
            for ch in first.to_uppercase() {
                out.push(ch);
            }
            for ch in chars {
                for lo in ch.to_lowercase() {
                    out.push(lo);
                }
            }
        }
        Cow::Owned(out)
    } else {
        Cow::Borrowed(trimmed)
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

fn item_vertical_feature_detail(item: &Item) -> String {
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

    String::new()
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
    fn interactive_surface_styles_are_strictly_borderless() {
        let seed = Seed {
            hue: 215.0,
            chroma: 0.16,
            vivid: true,
        };
        let statuses = [
            button::Status::Active,
            button::Status::Hovered,
            button::Status::Pressed,
            button::Status::Disabled,
        ];

        for dark in [true, false] {
            let p = Palette::build(seed, dark);
            let theme = p.iced_theme();

            let card_fn = card_surface_style(p);
            assert!(card_fn(&theme, button::Status::Active).background.is_none());
            for status in statuses {
                assert_eq!(card_fn(&theme, status).border.width, 0.0);
            }

            for current in [false, true] {
                let qt_fn = quick_tile_style(p, current);
                for status in statuses {
                    assert_eq!(qt_fn(&theme, status).border.width, 0.0);
                }
            }

            let feat_fn = feature_card_style(Palette::forced_dark(seed));
            for status in statuses {
                assert_eq!(feat_fn(&theme, status).border.width, 0.0);
            }

            let vfeat_fn = vertical_feature_card_style(Palette::forced_dark(seed));
            for status in statuses {
                assert_eq!(vfeat_fn(&theme, status).border.width, 0.0);
            }

            let arrow_fn = shelf_arrow_button_style(p);
            for status in statuses {
                assert_eq!(arrow_fn(&theme, status).border.width, 0.0);
            }

            let mood_fn = mood_tile_style(p, 0);
            for status in statuses {
                assert_eq!(mood_fn(&theme, status).border.width, 0.0);
            }

            let title_btn_fn = section_title_button_style(p);
            for status in statuses {
                assert_eq!(title_btn_fn(&theme, status).border.width, 0.0);
            }

            let pill_fn = collection_pill_style(p);
            for status in statuses {
                assert_eq!(pill_fn(&theme, status).border.width, 0.0);
            }

            let tinted_fn = collection_tinted_pill_style(p, p.accent, p.ink);
            for status in statuses {
                assert_eq!(tinted_fn(&theme, status).border.width, 0.0);
            }

            let more_fn = section_more_button_style(p);
            for status in statuses {
                assert_eq!(more_fn(&theme, status).border.width, 0.0);
            }
        }
    }

    #[test]
    fn strapline_helpers_match_electron_sections_rules() {
        assert!(is_lead_strapline("MORE FROM"));
        assert!(is_lead_strapline("Similar to"));
        assert!(is_lead_strapline("LISTEN WITH"));
        assert!(!is_lead_strapline("START RADIO FROM A SONG"));
        assert!(!is_lead_strapline("FOR YOU"));

        assert_eq!(calm_strapline("MORE FROM"), "More from");
        assert_eq!(
            calm_strapline("START RADIO FROM A SONG"),
            "Start radio from a song"
        );
        assert_eq!(calm_strapline("Already Mixed Case"), "Already Mixed Case");
        assert_eq!(calm_strapline("2025"), "2025");
    }

    #[test]
    fn shelf_scrollbar_is_completely_hidden() {
        let p = Palette::build(Seed::DEFAULT, true);
        let theme = p.iced_theme();
        let style = shelf_scrollable_style(
            &theme,
            scrollable::Status::Hovered {
                is_horizontal_scrollbar_hovered: true,
                is_vertical_scrollbar_hovered: true,
                is_horizontal_scrollbar_disabled: false,
                is_vertical_scrollbar_disabled: false,
            },
        );
        assert_eq!(
            style.horizontal_rail.scroller.background,
            Background::Color(Color::TRANSPARENT)
        );
        assert_eq!(
            style.vertical_rail.scroller.background,
            Background::Color(Color::TRANSPARENT)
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
            let wc = wide_card(
                &video,
                248.0,
                false,
                false,
                false,
                &images,
                p,
                CardActions {
                    on_open: Msg::Open,
                    on_play: Some(Msg::Play),
                    on_menu: Some(Msg::Menu),
                },
            );
            let vf = vertical_feature_card(
                &album,
                240.0,
                false,
                false,
                &images,
                p,
                CardActions {
                    on_open: Msg::Open,
                    on_play: Some(Msg::Play),
                    on_menu: Some(Msg::Menu),
                },
            );
            let _id_shelf =
                card_shelf_with_id("ytmusic-shelf-test".to_string(), vec![wc, vf], 14.0);

            let qt_idle = quick_tile(&album, false, false, &images, p, Msg::Play, Msg::Menu);
            let qt_curr = quick_tile(&album, true, true, &images, p, Msg::Play, Msg::Menu);
            let mt = mood_tile(&mood, 3, p, Msg::Open);
            let _grid = card_grid(vec![qt_idle, qt_curr, mt], 3, 12.0);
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
            let _hdr_nav = shelf_header_with_nav(
                Some("The biggest tracks from your favourite eras"),
                "Hits by decade",
                Some("Show all"),
                Some(Msg::More),
                Some(Msg::Open),
                Some(Msg::Play),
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

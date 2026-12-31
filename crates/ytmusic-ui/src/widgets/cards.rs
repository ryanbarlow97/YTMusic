//! Cards for albums, playlists, artists and videos, small as in Electron's `Card.vue` and large as in its
//! `Feature.vue`.

use std::borrow::Cow;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, button, column, container, hover, image, mouse_area, scrollable, space, stack,
};
use iced::{
    Background, Border, Color, ContentFit, Element, Length, Padding, Shadow, Size, Theme, Vector,
    border,
};
use ytmusic_core::{BrowseTarget, Item, ItemKind, Link, best_thumbnail};

use crate::glow::Made;
use crate::icons;
use crate::image_cache::ImageCache;
use crate::theme::{FONT_HEADING, FONT_REGULAR, FONT_SEMIBOLD, Palette};
use crate::widgets::ahead::Hints;
use crate::widgets::clip_text::clip_text;
use crate::widgets::controls::icon_in;
use crate::widgets::fit_title::text_width;
use crate::widgets::links::{Links, links};
use crate::widgets::sleeve::{Blank, image_radius, sleeve};
use crate::widgets::tip::tip;

const FEATURE_DETAIL_LEADING: f32 = 1.32;
const FEATURE_BASE: Color = Color::from_rgb8(0x1b, 0x17, 0x18);

/// What can be done with a [`card`].
#[derive(Clone)]
pub struct CardActions<M> {
    pub on_open: M,
    pub on_play: Option<M>,
    pub on_menu: M,
    /// Opens a name that is under the title.
    pub on_link: fn(&BrowseTarget) -> M,
}

/// A cover with its title, as Electron's `Card.vue`. `is_wide` is for the pictures of videos, and `now` tells
/// whether it is playing if it is what the player has.
pub fn card<'a, M: Clone + Hints + 'a>(
    item: &'a Item,
    width: f32,
    is_wide: bool,
    now: Option<bool>,
    images: &'a ImageCache,
    palette: Palette,
    actions: CardActions<M>,
) -> Element<'a, M> {
    const PAD: f32 = 12.0;
    const PLAY: f32 = 48.0;

    let CardActions {
        on_open,
        on_play,
        on_menu,
        on_link,
    } = actions;
    let side = (width - PAD * 2.0).max(64.0);
    let is_round = item.kind == ItemKind::Artist;
    let (size, wanted) = if is_wide {
        (Size::new(side, (side * 9.0 / 16.0).round()), 400)
    } else {
        (Size::new(side, side), 200)
    };
    let radius = if is_round { side / 2.0 } else { 10.0 };
    let picture = best_thumbnail(&item.thumbs, (side.ceil() as u32).max(wanted));
    let art = sleeve(
        picture,
        size,
        border::radius(radius),
        is_round,
        images,
        Blank::on(palette),
    );
    let art = container(art).style(move |_theme| container::Style {
        border: border::rounded(radius),
        shadow: sleeve_shadow(palette.dark),
        ..container::Style::default()
    });

    let title = clip_text(item.title.as_str())
        .size(15.0)
        .font(FONT_SEMIBOLD)
        .line_height(1.3)
        .color(match now {
            _ if item.unavailable => palette.ink3,
            Some(_) => palette.accent,
            None => palette.ink,
        });
    let detail = card_detail(item, on_link, palette);
    let (align, detail) = if is_round {
        (Horizontal::Center, detail.centred())
    } else {
        (Horizontal::Left, detail)
    };
    let line = |content: Element<'a, M>| container(content).width(side).align_x(align);
    let title = tip(line(title.into()), item.title.as_str(), palette);
    let detail = (!detail.is_empty()).then(|| line(detail.into()));
    let body = column![art, column![title].push(detail).spacing(2.0)].spacing(12.0);
    let body = button(body)
        .width(width)
        .padding(PAD)
        .style(card_surface_style(palette))
        .on_press(on_open);

    let card: Element<'a, M> = if let Some(play) = on_play {
        let inset = if is_round { side * 0.04 } else { 10.0 };
        let is_playing = now == Some(true);
        let play = card_play_button(
            is_playing,
            PLAY,
            palette,
            (!item.unavailable).then_some(play),
        );
        let play = container(tip(play, play_label(item, is_playing), palette))
            .align_right(width)
            .align_bottom(PAD + size.height)
            .padding(Padding::ZERO.right(PAD + inset).bottom(inset));
        if now.is_some() {
            stack![body, play].into()
        } else {
            hover(body, play)
        }
    } else {
        body.into()
    };
    mouse_area(card).on_right_press(on_menu).into()
}

/// What a play button says.
pub(crate) fn play_label(item: &Item, is_playing: bool) -> Cow<'_, str> {
    if is_playing {
        "Pause".into()
    } else {
        format!("Play {}", item.title).into()
    }
}

/// How many lines the longest description takes on large cards of this `width`, as all in a row are as
/// high as each other.
pub fn feature_lines<'a>(items: impl IntoIterator<Item = &'a Item>, width: f32) -> u8 {
    let is_long = |item: &Item| {
        let room = width - 36.0 - if item.play.is_some() { 54.0 } else { 0.0 };
        let detail = item_vertical_feature_detail(item);
        let letters = detail.chars().count() as f32;
        // Measuring takes a while, and most are clearly shorter
        letters * 11.0 > room && text_width(&detail, 13.0, FONT_REGULAR) > room
    };
    if items.into_iter().any(is_long) { 2 } else { 1 }
}

/// A large card, with a sleeve that fades into its own colours. `now` is as in [`card`].
pub fn vertical_feature_card<'a, M: Clone + 'a>(
    item: &'a Item,
    width: f32,
    lines: u8,
    now: Option<bool>,
    images: &'a ImageCache,
    dark_palette: Palette,
    actions: CardActions<M>,
) -> Element<'a, M> {
    let dark = Palette::forced_dark(dark_palette.seed);
    let card_w = width;
    let picture = best_thumbnail(&item.thumbs, 400).filter(|url| !url.is_empty());
    let made = |made: Made| {
        let handle = images.get(&made.of(picture?))?;
        Some(
            image(handle.clone())
                .content_fit(ContentFit::Fill)
                .width(Length::Fill),
        )
    };
    let light =
        made(Made::FeatureLight).map(|light| light.height(Length::Fill).border_radius(18.0));
    let art: Element<'a, M> = made(Made::FeatureArt).map_or_else(
        || {
            sleeve(
                None,
                Size::new(card_w, card_w),
                border::top(18.0),
                item.kind == ItemKind::Artist,
                images,
                Blank::ON_BLACK,
            )
        },
        |art| {
            art.height(Length::Fixed(card_w))
                .border_radius(image_radius(border::top(18.0)))
                .into()
        },
    );

    let has_play = actions.on_play.is_some();
    let title_color = if item.unavailable {
        Color::from_rgba(1.0, 1.0, 1.0, 0.48)
    } else if now.is_some() {
        dark.accent
    } else {
        Color::WHITE
    };

    let detail = clip_text(item_vertical_feature_detail(item))
        .size(13.0)
        .line_height(FEATURE_DETAIL_LEADING)
        .lines(lines)
        .color(Color::from_rgba(1.0, 1.0, 1.0, 0.78));
    let words = column![
        clip_text(item.title.as_str())
            .size(18.0)
            .font(FONT_HEADING)
            .line_height(1.2)
            .color(title_color),
        container(detail)
            .height(Length::Fixed(
                f32::from(lines) * 13.0 * FEATURE_DETAIL_LEADING
            ))
            .padding(Padding::ZERO.right(if has_play { 54.0 } else { 0.0 })),
    ]
    .spacing(4.0);
    let card_body = column![
        space().height(Length::Fixed(card_w)),
        container(words)
            .width(Length::Fill)
            .padding(Padding::new(18.0).top(10.0)),
    ];

    let mut layers = stack![card_body, art].width(Length::Fixed(card_w));
    if let Some(light) = light {
        layers = layers.push_under(light);
    }
    let card_btn = button(layers)
        .width(Length::Fixed(card_w))
        .padding(Padding::ZERO)
        .style(|_theme, _status| button::Style {
            background: Some(Background::Color(FEATURE_BASE)),
            text_color: Color::WHITE,
            border: border::rounded(18.0),
            shadow: sleeve_shadow(true),
            ..button::Style::default()
        })
        .on_press(actions.on_open);

    let interactive: Element<'a, M> = if let Some(play_msg) = actions.on_play {
        let is_playing = now == Some(true);
        let play = (!item.unavailable).then_some(play_msg);
        let play_disc = white_play_disc_button(is_playing, 42.0, play);
        let play_disc = tip(play_disc, play_label(item, is_playing), dark);
        stack![
            card_btn,
            container(play_disc)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Horizontal::Right)
                .align_y(Vertical::Bottom)
                .padding(14.0)
        ]
        .width(Length::Fixed(card_w))
        .into()
    } else {
        card_btn.into()
    };

    mouse_area(interactive)
        .on_right_press(actions.on_menu)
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

/// Accent play disc for browsing cards matching `Card.vue`'s `.play`
/// (`box-shadow: 0 8px 20px rgb(0 0 0 / 0.4)`, `20px` icon at `48px`).
fn card_play_button<'a, M: Clone + 'a>(
    playing: bool,
    diameter: f32,
    palette: Palette,
    on_press: Option<M>,
) -> Element<'a, M> {
    let icon_size = icon_in(diameter);
    let icon_color = if on_press.is_some() {
        palette.on_accent
    } else {
        palette.on_accent.scale_alpha(0.55)
    };

    let glyph = icons::play_or_pause(playing, icon_size, icon_color);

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

/// Inverted crisp monochrome white play/pause disc (`#fff` / `#000`, `20px`
/// solid filled glyph) used on dark editorial feature cards (`Feature.vue`).
fn white_play_disc_button<'a, M: Clone + 'a>(
    playing: bool,
    diameter: f32,
    on_press: Option<M>,
) -> Element<'a, M> {
    let icon_size = icon_in(diameter);
    let icon_color = if on_press.is_some() {
        Color::BLACK
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.45)
    };

    let glyph = icons::play_or_pause(playing, icon_size, icon_color);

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
                ..button::Style::default()
            }
        })
        .into()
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

pub(super) fn shelf_scrollable_style(
    theme: &Theme,
    _status: scrollable::Status,
) -> scrollable::Style {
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

/// What is under the title of a card, as in Electron's `Card.vue`.
fn card_detail<'a, M>(
    item: &'a Item,
    on_link: fn(&BrowseTarget) -> M,
    palette: Palette,
) -> Links<'a, M> {
    let color = if item.unavailable {
        palette.ink3.scale_alpha(0.75)
    } else {
        palette.ink2
    };
    let year = item.year();
    let detail = links(color, palette.ink)
        .size(13.0)
        .line_height(1.38)
        .lines(2);
    if item.artists.is_empty() {
        let is_year = |link: &Link| Some(link.text.trim()) == year;
        let only_year = item.details.iter().all(is_year);
        let rest = item.details.iter();
        return detail.names(rest.filter(|link| only_year || !is_year(link)), on_link);
    }
    let detail = detail.names(&item.artists, on_link);
    match year {
        Some(year) => detail.text(", ").text(year),
        None => detail,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::Thumbnail;

    #[derive(Clone)]
    enum Msg {
        Open,
        Play,
        Menu,
    }

    impl Hints for Msg {
        fn hint(&self) -> Option<Self> {
            None
        }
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
            video_id: Some("vid123".to_string()),
            playlist_id: Some("PL123".to_string()),
            in_library: Some(false),
            ..Item::default()
        }
    }

    #[test]
    fn cards_say_who_made_it_and_when() {
        let said = |item: &Item| {
            let palette = Palette::build(Seed::DEFAULT, true);
            card_detail(item, |_| Msg::Open, palette).to_string()
        };
        let mut album = sample_item(ItemKind::Album, "Hurry Up");
        assert_eq!(said(&album), "Artist One, 2025");
        album.artists.clear();
        assert_eq!(said(&album), "2025");
        let detail = |text: &str| Link {
            text: text.to_owned(),
            browse: None,
        };
        album.details.push(detail("12 songs"));
        assert_eq!(said(&album), "12 songs");
        album.details.clear();
        assert_eq!(said(&album), "");
    }

    #[test]
    fn interactive_surface_styles_are_strictly_borderless() {
        let seed = Seed::plain(215.0, 0.16);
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
        }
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
    fn cards_of_every_kind_build() {
        let images = ImageCache::new();
        let actions = || CardActions {
            on_open: Msg::Open,
            on_play: Some(Msg::Play),
            on_menu: Msg::Menu,
            on_link: |_| Msg::Open,
        };
        for dark in [true, false] {
            let p = Palette::build(Seed::DEFAULT, dark);
            for kind in [ItemKind::Album, ItemKind::Artist, ItemKind::Video] {
                let item = sample_item(kind, "Neon Horizons");
                for now in [None, Some(false), Some(true)] {
                    let is_wide = kind == ItemKind::Video;
                    let _ = card(&item, 180.0, is_wide, now, &images, p, actions());
                    let lines = feature_lines([&item], 240.0);
                    let _ = vertical_feature_card(&item, 240.0, lines, now, &images, p, actions());
                }
            }
        }
    }
}

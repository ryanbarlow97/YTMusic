//! Artist profile view for `ytmusic-ui`.
//!
//! Renders an artist hero banner inside a strictly clipped 260px rounded card
//! with forced-dark overlay typography (preserving crisp contrast in both Dark
//! and Light modes), a dedicated non-overlapping interactive action bar cleanly
//! below the hero, all catalog sections via [`crate::views::home_browse::render_sections`],
//! and a conditional About biography card.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, Stack, button, column, container, image, row, scrollable, space, stack, text,
};
use iced::{
    Background, Border, Color, ContentFit, Element, Font, Gradient, Length, Padding, Radians,
    Shadow, Theme, Vector, border, font, gradient,
};
use ytmusic_core::{Header, Item, Page, Route, Section, SectionLayout, best_thumbnail};

use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette, oklch_to_color};
use crate::views::home_browse::render_sections;
use crate::widgets::cards::section_header;
use crate::widgets::controls::play_disc_button;
use crate::widgets::media::{
    chips_bar, cover, empty_state, fit_title, skeleton_cards, skeleton_rows,
};

const HERO_HEIGHT: f32 = 260.0;
const HERO_RADIUS: f32 = 16.0;
const PLAY_DISC_SIZE: f32 = 48.0;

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

/// Renders the full Artist view for `browse_id`.
///
/// The hero banner is strictly clipped inside its own 260px rounded card with
/// forced-dark text over a bottom-weighted dark scrim, and the interactive
/// action bar is placed cleanly below the hero so no banner image or scrim can
/// ever overlap or intercept clicks.
pub fn artist_view<'a>(state: &'a UiState, browse_id: &'a str) -> Element<'a, UiMessage> {
    let palette = state.palette;

    let Some(page) = state.current_page.as_ref() else {
        if state.config.downloads.offline_mode {
            let downloads_btn = action_accent_button(
                icons::download(14.0, palette.on_accent).into(),
                "Open Downloads",
                palette,
                UiMessage::Navigate(Route::Downloads {
                    collection_id: None,
                }),
            );
            return empty_state(
                icons::wifi_off(26.0, palette.ink2),
                "You're offline",
                "Turn off Offline mode to view artist profiles, or listen to your Downloads.",
                Some(downloads_btn),
                palette,
            );
        }

        if state.page_loading {
            return wrap_scrollable(artist_loading_skeleton(palette), palette);
        }

        if let Some(err) = state.page_error.as_deref() {
            let subtitle = if err.trim().is_empty() {
                "Please check your connection and try again."
            } else {
                err.trim()
            };
            let retry_btn = action_accent_button(
                icons::refresh(14.0, palette.on_accent).into(),
                "Try again",
                palette,
                UiMessage::RefreshPage,
            );
            return empty_state(
                icons::alert(26.0, palette.danger),
                "Couldn't load artist",
                subtitle,
                Some(retry_btn),
                palette,
            );
        }

        let reload_btn = action_accent_button(
            icons::refresh(14.0, palette.on_accent).into(),
            "Reload",
            palette,
            UiMessage::RefreshPage,
        );
        return empty_state(
            icons::user(26.0, palette.ink3),
            "Artist unavailable",
            "We couldn't find any details for this artist right now.",
            Some(reload_btn),
            palette,
        );
    };

    if state.page_loading && page.header.is_none() && page.sections.is_empty() {
        return wrap_scrollable(artist_loading_skeleton(palette), palette);
    }

    let header = page.header.as_ref();
    let mut body: Column<'a, UiMessage> = Column::new().spacing(24.0).width(Length::Fill);

    // 1. Clipped 260px hero card + cleanly separated interactive action bar below it.
    let hero_block = Column::new()
        .spacing(16.0)
        .width(Length::Fill)
        .push(artist_hero_card(state, header))
        .push(artist_action_bar(state, page, header, browse_id));
    body = body.push(hero_block);

    // Optional inline error notice when refreshing stale data failed.
    if let Some(err) = state
        .page_error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        body = body.push(inline_error_banner(err, palette));
    }

    // Optional filter chips if the artist page exposes any.
    if !page.chips.is_empty() {
        body = body.push(chips_bar(&page.chips, palette, |_idx, chip| {
            UiMessage::SelectChip(chip.browse.clone())
        }));
    }

    // 2. All artist catalog sections (Top Songs, Albums, Singles, Videos, Featured On, Fans Might Also Like).
    if !page.sections.is_empty() {
        body = body.push(render_sections(state, &page.sections, false));
    } else if header.is_none() {
        body = body.push(
            container(
                text("No releases or tracks are available for this artist yet.")
                    .size(14.0)
                    .color(palette.ink2)
                    .shaping(text::Shaping::Auto),
            )
            .width(Length::Fill)
            .padding(Padding::from([20.0_f32, 4.0_f32])),
        );
    }

    // Optional continuation loader if more shelves/items are available.
    if page.continuation.is_some() {
        let loading_more = state.page_loading || state.collection.loading_more;
        let label = if loading_more {
            "Loading more…"
        } else {
            "Load more"
        };
        let load_more_btn = button(
            text(label)
                .size(13.0)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .padding(Padding::from([9.0_f32, 20.0_f32]))
        .style(theme::pill_button_style(palette, false))
        .on_press_maybe((!loading_more).then_some(UiMessage::LoadMorePage));

        body = body.push(
            container(load_more_btn)
                .width(Length::Fill)
                .align_x(Horizontal::Center),
        );
    }

    // 3. About biography card — rendered ONLY when `header.description` is non-empty.
    if let Some(description) = extract_about_description(header) {
        body = body.push(about_section_card(description, palette));
    }

    wrap_scrollable(body.into(), palette)
}

// ---------------------------------------------------------------------------
// Hero Banner (260px Clipped Card with Forced-Dark Overlay Typography)
// ---------------------------------------------------------------------------

fn artist_hero_card<'a>(state: &'a UiState, header: Option<&'a Header>) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let hero_dark = Palette::forced_dark(state.page_seed);

    let banner_url = header.and_then(|h| {
        best_thumbnail(&h.thumbs, 1200).or_else(|| best_thumbnail(&h.by_thumbs, 800))
    });
    let banner_handle = banner_url.and_then(|url| state.images.get(url)).cloned();

    let avatar_url = header
        .and_then(|h| best_thumbnail(&h.by_thumbs, 180))
        .filter(|url| Some(*url) != banner_url);

    // Layer 0: Background hero photograph (strictly clipped to 260px) or forced-dark artwork gradient.
    let backdrop: Element<'a, UiMessage> = if let Some(handle) = banner_handle {
        container(
            image(handle)
                .width(Length::Fill)
                .height(Length::Fixed(HERO_HEIGHT))
                .content_fit(ContentFit::Cover)
                .border_radius(border::radius(HERO_RADIUS)),
        )
        .width(Length::Fill)
        .height(Length::Fixed(HERO_HEIGHT))
        .clip(true)
        .into()
    } else {
        container(
            space()
                .width(Length::Fill)
                .height(Length::Fixed(HERO_HEIGHT)),
        )
        .width(Length::Fill)
        .height(Length::Fixed(HERO_HEIGHT))
        .style(hero_fallback_backdrop_style(hero_dark))
        .into()
    };

    // Layer 1: Dark vertical gradient scrim strictly UNDER foreground text so artist name
    // and subscriber count remain crisp white over bright photography in Dark & Light modes.
    let scrim = container(
        space()
            .width(Length::Fill)
            .height(Length::Fixed(HERO_HEIGHT)),
    )
    .width(Length::Fill)
    .height(Length::Fixed(HERO_HEIGHT))
    .style(hero_scrim_style(hero_dark));

    // Layer 2: Foreground text block styled strictly with `Palette::forced_dark(state.page_seed)`.
    let title = header
        .map(|h| h.title.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Artist");

    let artist_badge = container(
        text("ARTIST")
            .size(10.5)
            .font(FONT_BOLD)
            .line_height(1.1)
            .color(hero_dark.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([4.0_f32, 10.0_f32]))
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(hero_dark.well.scale_alpha(0.58))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.18),
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let mut text_col = Column::new()
        .spacing(6.0)
        .width(Length::Fill)
        .push(artist_badge)
        .push(fit_title(title, 44.0, 26.0, hero_dark.ink));

    let metadata_line = format_hero_metadata(header);
    if !metadata_line.is_empty() {
        text_col = text_col.push(
            text(metadata_line)
                .size(14.0)
                .font(FONT_MEDIUM)
                .line_height(1.3)
                .color(hero_dark.ink2)
                .shaping(text::Shaping::Auto),
        );
    }

    let foreground_inner: Element<'a, UiMessage> = if let Some(portrait_url) = avatar_url {
        let portrait = container(cover(
            Some(portrait_url),
            72.0,
            36.0,
            true,
            &state.images,
            hero_dark,
        ))
        .style(|_theme: &Theme| container::Style {
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.24),
                width: 1.5,
                radius: 999.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
                offset: Vector::new(0.0, 4.0),
                blur_radius: 14.0,
            },
            ..container::Style::default()
        });

        row![portrait, text_col]
            .spacing(16.0)
            .align_y(Vertical::Bottom)
            .width(Length::Fill)
            .into()
    } else {
        text_col.into()
    };

    let foreground = container(foreground_inner)
        .width(Length::Fill)
        .height(Length::Fixed(HERO_HEIGHT))
        .align_x(Horizontal::Left)
        .align_y(Vertical::Bottom)
        .padding(Padding {
            top: 20.0,
            right: 28.0,
            bottom: 22.0,
            left: 28.0,
        })
        .clip(true);

    let hero_stack: Stack<'a, UiMessage> = stack![backdrop, scrim, foreground]
        .width(Length::Fill)
        .height(Length::Fixed(HERO_HEIGHT));

    container(hero_stack)
        .width(Length::Fill)
        .height(Length::Fixed(HERO_HEIGHT))
        .clip(true)
        .style(hero_card_frame_style(palette, hero_dark))
        .into()
}

// ---------------------------------------------------------------------------
// Interactive Action Bar (Cleanly Below Hero — Zero Overlap)
// ---------------------------------------------------------------------------

fn artist_action_bar<'a>(
    state: &'a UiState,
    page: &'a Page,
    header: Option<&'a Header>,
    browse_id: &'a str,
) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let is_artist_playing = is_artist_currently_playing(state, page, header, browse_id);

    let play_msg = if is_artist_playing {
        Some(UiMessage::TogglePlayPause)
    } else {
        resolve_artist_play_action(page, header)
    };

    let mut action_row: Row<'a, UiMessage> = Row::new()
        .spacing(10.0)
        .align_y(Vertical::Center)
        .push(play_disc_button(
            is_artist_playing,
            PLAY_DISC_SIZE,
            palette,
            play_msg,
        ));

    // "Shuffle" pill (only when `header.shuffle` is present)
    if let Some(shuffle_ep) = header.and_then(|h| h.shuffle.clone()) {
        let shuffle_btn = button(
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
        .on_press(UiMessage::PlayWatchEndpoint(shuffle_ep));

        action_row = action_row.push(shuffle_btn);
    }

    // "Radio" pill (only when `header.radio` is present)
    if let Some(radio_ep) = header.and_then(|h| h.radio.clone()) {
        let radio_btn = button(
            row![
                icons::radio(15.0, palette.ink),
                text("Radio")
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
        .on_press(UiMessage::StartRadio(radio_ep));

        action_row = action_row.push(radio_btn);
    }

    // "Subscribe" / "Subscribed" pill with subscriber count (`header.channel`)
    if let Some(channel) = header.and_then(|h| h.channel.as_ref()) {
        let subscribed = channel.subscribed;
        let icon_color = if subscribed {
            palette.on_accent
        } else {
            palette.ink
        };
        let icon = if subscribed {
            icons::check(15.0, icon_color)
        } else {
            icons::plus(15.0, icon_color)
        };
        let base_label = if subscribed {
            "Subscribed"
        } else {
            "Subscribe"
        };
        let label = match compact_subscriber_count(channel.subscriber_count.as_deref()) {
            Some(count) => format!("{base_label} · {count}"),
            None => base_label.to_owned(),
        };

        let subscribe_btn = button(
            row![
                icon,
                text(label)
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Vertical::Center),
        )
        .padding(Padding::from([9.0_f32, 16.0_f32]))
        .style(theme::pill_button_style(palette, subscribed))
        .on_press(UiMessage::ToggleSubscribeArtist);

        action_row = action_row.push(subscribe_btn);
    }

    // "Pin" / "Pinned" toggle pill
    let is_pinned = state.is_pinned(browse_id)
        || header
            .and_then(|h| h.channel.as_ref())
            .is_some_and(|ch| state.is_pinned(&ch.id));
    let pin_icon_color = if is_pinned {
        palette.on_accent
    } else {
        palette.ink
    };
    let pin_label = if is_pinned { "Pinned" } else { "Pin" };
    let pin_btn = button(
        row![
            icons::pin(15.0, pin_icon_color),
            text(pin_label)
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Vertical::Center),
    )
    .padding(Padding::from([9.0_f32, 16.0_f32]))
    .style(theme::pill_button_style(palette, is_pinned))
    .on_press(UiMessage::TogglePinCurrentHeader);
    action_row = action_row.push(pin_btn);

    // "Copy link" ghost button
    let copy_link_btn = button(
        row![
            icons::copy(14.0, palette.ink2),
            text("Copy link")
                .size(13.0)
                .font(FONT_MEDIUM)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Vertical::Center),
    )
    .padding(Padding::from([9.0_f32, 12.0_f32]))
    .style(theme::ghost_button_style(palette))
    .on_press(UiMessage::CopyText(format!(
        "https://music.youtube.com/channel/{browse_id}"
    )));
    action_row = action_row.push(copy_link_btn);

    container(action_row.wrap().vertical_spacing(10.0))
        .width(Length::Fill)
        .padding(Padding::from([0.0_f32, 2.0_f32]))
        .into()
}

// ---------------------------------------------------------------------------
// About Section Card (Rendered Only When Description Is Non-Empty)
// ---------------------------------------------------------------------------

fn about_section_card(description: &str, palette: Palette) -> Element<'_, UiMessage> {
    let heading = section_header(None, "About", None, None::<UiMessage>, palette);

    let body_text = text(description)
        .size(14.0)
        .line_height(1.55_f32)
        .color(palette.ink2)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::WordOrGlyph);

    let card = container(container(body_text).width(Length::Fill).max_width(820.0))
        .width(Length::Fill)
        .padding(Padding::from([18.0_f32, 22.0_f32]))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(palette.surface)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: border::radius(14.0),
            },
            ..container::Style::default()
        });

    column![heading, card]
        .spacing(12.0)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// Loading Skeleton & Supporting Widgets
// ---------------------------------------------------------------------------

fn artist_loading_skeleton<'a>(palette: Palette) -> Element<'a, UiMessage> {
    let hero_placeholder = container(
        column![
            skeleton_bar(Length::Fixed(64.0), 18.0, 999.0, palette.raise2),
            skeleton_bar(Length::Fixed(260.0), 34.0, 8.0, palette.raise2),
            skeleton_bar(
                Length::Fixed(170.0),
                14.0,
                6.0,
                palette.raise2.scale_alpha(0.70)
            ),
        ]
        .spacing(10.0),
    )
    .width(Length::Fill)
    .height(Length::Fixed(HERO_HEIGHT))
    .align_x(Horizontal::Left)
    .align_y(Vertical::Bottom)
    .padding(Padding {
        top: 20.0,
        right: 28.0,
        bottom: 22.0,
        left: 28.0,
    })
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(palette.raise)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: border::radius(HERO_RADIUS),
        },
        ..container::Style::default()
    });

    let actions_placeholder = row![
        skeleton_bar(
            Length::Fixed(PLAY_DISC_SIZE),
            PLAY_DISC_SIZE,
            PLAY_DISC_SIZE * 0.5,
            palette.raise
        ),
        skeleton_bar(Length::Fixed(104.0), 36.0, 999.0, palette.raise),
        skeleton_bar(Length::Fixed(96.0), 36.0, 999.0, palette.raise),
        skeleton_bar(Length::Fixed(140.0), 36.0, 999.0, palette.raise),
    ]
    .spacing(10.0)
    .align_y(Vertical::Center);

    column![
        column![hero_placeholder, actions_placeholder]
            .spacing(16.0)
            .width(Length::Fill),
        skeleton_rows(5, palette),
        skeleton_cards(6, palette),
    ]
    .spacing(24.0)
    .width(Length::Fill)
    .into()
}

fn skeleton_bar<'a>(
    width: Length,
    height: f32,
    radius: f32,
    fill: Color,
) -> Element<'a, UiMessage> {
    container(space())
        .width(width)
        .height(Length::Fixed(height))
        .style(move |_theme: &Theme| container::Style {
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

fn inline_error_banner(message: &str, palette: Palette) -> Element<'_, UiMessage> {
    let retry_btn = button(
        row![
            icons::refresh(13.0, palette.ink),
            text("Retry")
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(5.0)
        .align_y(Vertical::Center),
    )
    .padding(Padding::from([6.0_f32, 12.0_f32]))
    .style(theme::pill_button_style(palette, false))
    .on_press(UiMessage::RefreshPage);

    let inner = row![
        icons::alert(16.0, palette.danger),
        text(message)
            .size(13.0)
            .color(palette.ink)
            .width(Length::Fill)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
        retry_btn,
    ]
    .spacing(10.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    container(inner)
        .width(Length::Fill)
        .padding(Padding::from([10.0_f32, 14.0_f32]))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(
                palette
                    .danger
                    .scale_alpha(if palette.dark { 0.14 } else { 0.09 }),
            )),
            border: Border {
                color: palette.danger.scale_alpha(0.45),
                width: 1.0,
                radius: border::radius(12.0),
            },
            ..container::Style::default()
        })
        .into()
}

fn action_accent_button<'a>(
    icon: Element<'a, UiMessage>,
    label: &'a str,
    palette: Palette,
    on_press: UiMessage,
) -> Element<'a, UiMessage> {
    button(
        row![
            icon,
            text(label)
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Vertical::Center),
    )
    .padding(Padding::from([9.0_f32, 18.0_f32]))
    .style(theme::accent_button_style(palette))
    .on_press(on_press)
    .into()
}

fn wrap_scrollable(content: Element<'_, UiMessage>, palette: Palette) -> Element<'_, UiMessage> {
    let padded = container(content).width(Length::Fill).padding(Padding {
        top: 20.0,
        right: 24.0,
        bottom: 36.0,
        left: 24.0,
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
        .style(theme::subtle_scrollable_style(palette))
        .into()
}

// ---------------------------------------------------------------------------
// Hero Styles
// ---------------------------------------------------------------------------

fn hero_fallback_backdrop_style(hero_dark: Palette) -> impl Fn(&Theme) -> container::Style {
    let tint_chroma = if hero_dark.seed.vivid {
        hero_dark.seed.chroma.clamp(0.07, 0.12)
    } else {
        (hero_dark.seed.chroma * 1.1).clamp(0.025, 0.055)
    };
    let hue = hero_dark.seed.hue;
    let warm_hue = (hue + 28.0).rem_euclid(360.0);

    let grad = gradient::Linear::new(Radians(std::f32::consts::FRAC_PI_4 * 3.0))
        .add_stop(0.0, oklch_to_color(0.32, tint_chroma, hue, 1.0))
        .add_stop(
            0.55,
            oklch_to_color(0.22, tint_chroma * 0.72, warm_hue, 1.0),
        )
        .add_stop(1.0, hero_dark.ground);

    move |_theme| container::Style {
        background: Some(Background::Gradient(Gradient::Linear(grad))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(HERO_RADIUS),
        },
        ..container::Style::default()
    }
}

fn hero_scrim_style(hero_dark: Palette) -> impl Fn(&Theme) -> container::Style {
    let dark_base = hero_dark.well;
    let grad = gradient::Linear::new(Radians(std::f32::consts::PI))
        .add_stop(0.0, dark_base.scale_alpha(0.14))
        .add_stop(0.42, dark_base.scale_alpha(0.38))
        .add_stop(0.74, dark_base.scale_alpha(0.76))
        .add_stop(1.0, dark_base.scale_alpha(0.92));

    move |_theme| container::Style {
        background: Some(Background::Gradient(Gradient::Linear(grad))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(HERO_RADIUS),
        },
        ..container::Style::default()
    }
}

fn hero_card_frame_style(
    palette: Palette,
    hero_dark: Palette,
) -> impl Fn(&Theme) -> container::Style {
    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.40 } else { 0.16 }),
        offset: Vector::new(0.0, 10.0),
        blur_radius: 28.0,
    };

    move |_theme| container::Style {
        text_color: Some(hero_dark.ink),
        background: Some(Background::Color(hero_dark.well)),
        border: Border {
            color: palette.border,
            width: 1.0,
            radius: border::radius(HERO_RADIUS),
        },
        shadow,
        ..container::Style::default()
    }
}

// ---------------------------------------------------------------------------
// Data & Playback Helpers
// ---------------------------------------------------------------------------

fn extract_about_description(header: Option<&Header>) -> Option<&str> {
    header
        .and_then(|h| h.description.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn is_bare_count(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    let body = trimmed
        .strip_suffix(['K', 'k', 'M', 'm', 'B', 'b', 'T', 't'])
        .unwrap_or(trimmed)
        .trim();
    !body.is_empty()
        && body.chars().any(|c| c.is_ascii_digit())
        && body
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ' ' | '+'))
}

fn compact_subscriber_count(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }

    let lower = trimmed.to_ascii_lowercase();
    for suffix in [" subscribers", " subscriber"] {
        if lower.ends_with(suffix) {
            let cut = trimmed.len().saturating_sub(suffix.len());
            let prefix = trimmed[..cut].trim();
            if !prefix.is_empty() {
                return Some(prefix.to_owned());
            }
        }
    }

    Some(trimmed.to_owned())
}

fn format_hero_metadata(header: Option<&Header>) -> String {
    let Some(header) = header else {
        return String::new();
    };

    let mut parts: Vec<String> = Vec::new();
    let mut push_unique = |candidate: String| {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            return;
        }
        if !parts
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            parts.push(trimmed.to_owned());
        }
    };

    if let Some(sub_raw) = header
        .channel
        .as_ref()
        .and_then(|c| c.subscriber_count.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if is_bare_count(sub_raw) {
            push_unique(format!("{sub_raw} subscribers"));
        } else {
            push_unique(sub_raw.to_owned());
        }
    }

    for fact in &header.facts {
        let trimmed = fact.trim();
        if !trimmed.is_empty() {
            push_unique(trimmed.to_owned());
        }
    }

    if let Some(subtitle) = header
        .subtitle
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !subtitle.eq_ignore_ascii_case(header.title.trim())
    {
        push_unique(subtitle.to_owned());
    }

    parts.join(" · ")
}

fn is_playable_track_item(item: &Item) -> bool {
    !item.unavailable
        && item.kind.is_playable_track()
        && (item.video_id.is_some() || item.play.is_some())
}

fn resolve_artist_play_action(page: &Page, header: Option<&Header>) -> Option<UiMessage> {
    // 1. Prefer the artist header's explicit play endpoint when provided.
    if let Some(play_ep) = header.and_then(|h| h.play.clone()) {
        return Some(UiMessage::PlayWatchEndpoint(play_ep));
    }

    let header_playlist_id = header.and_then(|h| h.playlist_id.as_deref());

    // 2. Otherwise play the first playable track in Top Songs (`SectionLayout::Tracks`)
    //    with the full Top Songs list as queue context.
    if let Some(msg) = first_track_message_in_sections(
        page.sections
            .iter()
            .filter(|s| s.layout == SectionLayout::Tracks),
        header_playlist_id,
    ) {
        return Some(msg);
    }

    // 3. Fallback: any playable track item across remaining sections.
    if let Some(msg) = first_track_message_in_sections(
        page.sections
            .iter()
            .filter(|s| s.layout != SectionLayout::Tracks),
        header_playlist_id,
    ) {
        return Some(msg);
    }

    // 4. Final fallback: artist shuffle endpoint when no tracks are present on the page.
    header
        .and_then(|h| h.shuffle.clone())
        .map(UiMessage::PlayWatchEndpoint)
}

fn first_track_message_in_sections<'a>(
    sections: impl Iterator<Item = &'a Section>,
    header_playlist_id: Option<&str>,
) -> Option<UiMessage> {
    for section in sections {
        let playable: Vec<Item> = section
            .items
            .iter()
            .filter(|item| is_playable_track_item(item))
            .cloned()
            .collect();

        if let Some(first) = playable.first() {
            if first.video_id.is_none()
                && let Some(ep) = first.play.as_ref()
            {
                return Some(UiMessage::PlayWatchEndpoint(ep.clone()));
            }
            let playlist_id = first
                .playlist_id
                .clone()
                .or_else(|| header_playlist_id.map(str::to_owned));
            let item = first.clone();
            return Some(UiMessage::PlayItem {
                item,
                context_items: playable,
                playlist_id,
            });
        }
    }
    None
}

fn is_artist_currently_playing(
    state: &UiState,
    page: &Page,
    header: Option<&Header>,
    browse_id: &str,
) -> bool {
    if !state.is_playing() {
        return false;
    }

    let current_pid = state.player.playlist_id.as_deref();
    if let Some(pid) = current_pid {
        let header_matches = header.is_some_and(|h| {
            h.playlist_id.as_deref() == Some(pid)
                || h.play.as_ref().and_then(|w| w.playlist_id.as_deref()) == Some(pid)
                || h.shuffle.as_ref().and_then(|w| w.playlist_id.as_deref()) == Some(pid)
        });
        if header_matches {
            return true;
        }
    }

    let Some(track) = state.player.track.as_ref() else {
        return false;
    };

    if let Some(ch_id) = track.channel_id.as_deref() {
        if ch_id == browse_id {
            return true;
        }
        if header
            .and_then(|h| h.channel.as_ref())
            .is_some_and(|ch| ch.id == ch_id)
        {
            return true;
        }
    }

    page.sections
        .iter()
        .filter(|s| s.layout == SectionLayout::Tracks)
        .flat_map(|s| s.items.iter())
        .any(|item| item.video_id.as_deref() == Some(track.id.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::{
        BrowseTarget, ChannelInfo, ItemKind, LikeStatus, Link, PinnedItem, PlaybackState,
        Thumbnail, Track, VideoType, WatchEndpoint,
    };

    fn sample_song(id: &str, title: &str, unavailable: bool) -> Item {
        Item {
            key: format!("song:{id}"),
            kind: ItemKind::Song,
            title: title.to_owned(),
            artists: vec![Link {
                text: "Aurora Echo".to_owned(),
                browse: Some(BrowseTarget {
                    id: "UCartist123".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Artist),
                }),
            }],
            album: Some(Link {
                text: "Midnight Signal".to_owned(),
                browse: None,
            }),
            details: Vec::new(),
            thumbs: vec![Thumbnail {
                url: "https://example.invalid/song.jpg".to_owned(),
                width: 226,
                height: 226,
            }],
            duration: Some("3:45".to_owned()),
            plays: Some("4.1M plays".to_owned()),
            explicit: false,
            unavailable,
            video_id: Some(id.to_owned()),
            playlist_id: Some("RDAMVMtop".to_owned()),
            set_video_id: None,
            play: None,
            shuffle: None,
            radio: None,
            browse: None,
            like_status: Some(LikeStatus::Indifferent),
            in_library: None,
            library_tokens: None,
        }
    }

    fn sample_artist_header(
        with_play: bool,
        subscribed: bool,
        description: Option<&str>,
    ) -> Header {
        Header {
            kind: ItemKind::Artist,
            title: "Aurora Echo".to_owned(),
            subtitle: None,
            description: description.map(str::to_owned),
            by: Vec::new(),
            by_thumbs: vec![Thumbnail {
                url: "https://example.invalid/avatar.jpg".to_owned(),
                width: 256,
                height: 256,
            }],
            facts: vec!["12M monthly audience".to_owned()],
            thumbs: vec![Thumbnail {
                url: "https://example.invalid/banner.jpg".to_owned(),
                width: 1440,
                height: 600,
            }],
            playlist_id: Some("OLAK5uy_artist".to_owned()),
            play: with_play.then(|| WatchEndpoint {
                video_id: None,
                playlist_id: Some("OLAK5uy_artist".to_owned()),
                params: None,
                index: None,
            }),
            shuffle: Some(WatchEndpoint {
                video_id: None,
                playlist_id: Some("OLAK5uy_artist".to_owned()),
                params: Some("wAEB8gECKAE%3D".to_owned()),
                index: None,
            }),
            radio: Some(WatchEndpoint {
                video_id: None,
                playlist_id: Some("RDEMartist".to_owned()),
                params: None,
                index: None,
            }),
            editable: false,
            saved: None,
            channel: Some(ChannelInfo {
                id: "UCartist123".to_owned(),
                subscribed,
                subscriber_count: Some("3.4M subscribers".to_owned()),
            }),
        }
    }

    fn sample_artist_page(with_play: bool, subscribed: bool, description: Option<&str>) -> Page {
        Page {
            header: Some(sample_artist_header(with_play, subscribed, description)),
            chips: Vec::new(),
            sections: vec![Section {
                key: "top_songs".to_owned(),
                title: Some("Songs".to_owned()),
                strapline: None,
                text: None,
                layout: SectionLayout::Tracks,
                items: vec![
                    sample_song("vid_unavailable", "Unavailable Track", true),
                    sample_song("vid_first", "First Top Song", false),
                    sample_song("vid_second", "Second Top Song", false),
                ],
                more: Some(BrowseTarget {
                    id: "VLOLAK5uy_artist".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Playlist),
                }),
                continuation: None,
            }],
            continuation: None,
        }
    }

    #[test]
    fn subscriber_count_and_hero_metadata_formatting() {
        assert_eq!(
            compact_subscriber_count(Some("3.4M subscribers")).as_deref(),
            Some("3.4M")
        );
        assert_eq!(
            compact_subscriber_count(Some("1 subscriber")).as_deref(),
            Some("1")
        );
        assert_eq!(
            compact_subscriber_count(Some("840K")).as_deref(),
            Some("840K")
        );
        assert_eq!(compact_subscriber_count(Some("   ")), None);
        assert_eq!(compact_subscriber_count(None), None);

        let hdr = sample_artist_header(true, false, None);
        assert_eq!(
            format_hero_metadata(Some(&hdr)),
            "3.4M subscribers · 12M monthly audience"
        );

        let mut bare_hdr = hdr;
        bare_hdr.channel.as_mut().expect("channel").subscriber_count = Some("3.4M".to_owned());
        bare_hdr.facts.clear();
        assert_eq!(format_hero_metadata(Some(&bare_hdr)), "3.4M subscribers");
    }

    #[test]
    fn play_action_prefers_header_play_then_first_playable_top_song() {
        let page_with_play = sample_artist_page(true, false, None);
        match resolve_artist_play_action(&page_with_play, page_with_play.header.as_ref()) {
            Some(UiMessage::PlayWatchEndpoint(ep)) => {
                assert_eq!(ep.playlist_id.as_deref(), Some("OLAK5uy_artist"));
            }
            other => panic!("expected header.play WatchEndpoint, got {other:?}"),
        }

        let page_without_play = sample_artist_page(false, false, None);
        match resolve_artist_play_action(&page_without_play, page_without_play.header.as_ref()) {
            Some(UiMessage::PlayItem {
                item,
                context_items,
                ..
            }) => {
                assert_eq!(item.video_id.as_deref(), Some("vid_first"));
                assert_eq!(context_items.len(), 2);
            }
            other => panic!("expected first playable Top Song PlayItem, got {other:?}"),
        }
    }

    #[test]
    fn about_description_is_hidden_when_empty_or_whitespace() {
        let empty_hdr = sample_artist_header(true, false, Some("   \n\t  "));
        assert!(extract_about_description(Some(&empty_hdr)).is_none());

        let none_hdr = sample_artist_header(true, false, None);
        assert!(extract_about_description(Some(&none_hdr)).is_none());

        let filled_hdr = sample_artist_header(true, false, Some("  Electronic duo from Lyon.  "));
        assert_eq!(
            extract_about_description(Some(&filled_hdr)),
            Some("Electronic duo from Lyon.")
        );
    }

    #[test]
    fn currently_playing_detects_matching_artist_track_or_playlist() {
        let page = sample_artist_page(false, false, None);
        let mut state = UiState::default();
        assert!(!is_artist_currently_playing(
            &state,
            &page,
            page.header.as_ref(),
            "UCartist123"
        ));

        state.player.state = PlaybackState::Playing;
        state.player.track = Some(Track {
            id: "vid_first".to_owned(),
            title: "First Top Song".to_owned(),
            author: "Aurora Echo".to_owned(),
            artists: Vec::new(),
            album: None,
            channel_id: Some("UCartist123".to_owned()),
            duration_seconds: 225,
            thumbnails: Vec::new(),
            like_status: LikeStatus::Indifferent,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: None,
        });
        assert!(is_artist_currently_playing(
            &state,
            &page,
            page.header.as_ref(),
            "UCartist123"
        ));
    }

    #[test]
    fn artist_view_constructs_cleanly_across_states_and_schemes() {
        let seed = Seed {
            hue: 205.0,
            chroma: 0.16,
            vivid: true,
        };

        for dark in [true, false] {
            let mut state = UiState {
                page_seed: seed,
                palette: Palette::build(seed, dark),
                ..UiState::default()
            };
            state.images.insert(
                "https://example.invalid/banner.jpg".to_owned(),
                image::Handle::from_rgba(4, 2, vec![220_u8; 32]),
            );
            state.images.insert(
                "https://example.invalid/avatar.jpg".to_owned(),
                image::Handle::from_rgba(2, 2, vec![180_u8; 16]),
            );

            // Loading state
            state.page_loading = true;
            let _ = artist_view(&state, "UCartist123");

            // Error state
            state.page_loading = false;
            state.page_error = Some("Network unreachable".to_owned());
            let _ = artist_view(&state, "UCartist123");

            // Full artist page with description, pinned, subscribed
            state.page_error = None;
            state.pins.push(PinnedItem {
                id: "UCartist123".to_owned(),
                kind: ItemKind::Artist,
                title: "Aurora Echo".to_owned(),
                subtitle: "Artist".to_owned(),
                thumb: None,
                browse: BrowseTarget {
                    id: "UCartist123".to_owned(),
                    params: None,
                    kind: Some(ItemKind::Artist),
                },
                playlist_id: None,
            });
            state.current_page = Some(sample_artist_page(
                true,
                true,
                Some("Synthwave pioneer blending analog modular leads with cinematic drums."),
            ));
            let _ = artist_view(&state, "UCartist123");

            // Minimal artist page without play endpoint or description
            state.current_page = Some(sample_artist_page(false, false, None));
            let _ = artist_view(&state, "UCartist123");
        }
    }
}

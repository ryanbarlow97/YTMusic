//! Artist profile view, laid out as in Electron's `ArtistView.vue`: the photo goes out like a light behind
//! the name and the actions, then the top songs, the releases and what is written about the artist.

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, Stack, button, column, container, row, scrollable, shader, space, text,
};
use iced::{
    Background, Border, Color, Element, Gradient, Length, Padding, Radians, Theme, border, gradient,
};
use ytmusic_core::{Header, Item, Page, Route, Section, SectionLayout, best_thumbnail};

use crate::icons;
use crate::shaders::FadingPhoto;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::views::home_browse::{
    main_pane_width, page_pad_x, render_sections, render_track_table, shelf_header,
};
use crate::widgets::controls::play_disc_button;
use crate::widgets::fit_title::fit_title;
use crate::widgets::media::{chips_bar, empty_state, skeleton_cards, skeleton_rows};
use crate::widgets::tip::tip;

/// How far the photo reaches below the name, as a share of the space above.
const PHOTO_REACH: f32 = 1.18;
const PLAY_DISC_SIZE: f32 = 58.0;
const ACTION_PILL_HEIGHT: f32 = 38.0;
const ICON_BUTTON_SIZE: f32 = 36.0;
const ABOUT_MAX_WIDTH: f32 = 720.0;
const PAGE_PAD_BOTTOM: f32 = 132.0;

/// Renders the full Artist view for `browse_id`.
pub fn artist_view<'a>(state: &'a UiState, browse_id: &'a str) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let pad_x = page_pad_x(state);
    let hero_h = hero_height(state);

    let Some(page) = state.current_page.as_ref() else {
        if state.config.downloads.offline_mode {
            let downloads_btn = action_accent_button(
                icons::DOWNLOAD_SIMPLE.at(14.0, palette.on_accent).into(),
                "Open Downloads",
                palette,
                UiMessage::Navigate(Route::Downloads {
                    collection_id: None,
                }),
            );
            return empty_state(
                icons::CLOUD_SLASH.at(26.0, palette.ink2),
                "You're offline",
                "Turn off Offline mode to view artist profiles, or listen to your Downloads.",
                Some(downloads_btn),
                palette,
            );
        }

        if state.page_loading {
            return wrap_scrollable(
                artist_loading_skeleton(hero_h, pad_x, state.skeleton_palette()),
                palette,
            );
        }

        if let Some(err) = state.page_error.as_deref() {
            let subtitle = if err.trim().is_empty() {
                "Please check your connection and try again."
            } else {
                err.trim()
            };
            let retry_btn = action_accent_button(
                icons::ARROW_CLOCKWISE
                    .bold()
                    .at(14.0, palette.on_accent)
                    .into(),
                "Try again",
                palette,
                UiMessage::RefreshPage,
            );
            return empty_state(
                icons::WARNING_CIRCLE.fill().at(26.0, palette.danger),
                "Couldn't load artist",
                subtitle,
                Some(retry_btn),
                palette,
            );
        }

        let reload_btn = action_accent_button(
            icons::ARROW_CLOCKWISE
                .bold()
                .at(14.0, palette.on_accent)
                .into(),
            "Reload",
            palette,
            UiMessage::RefreshPage,
        );
        return empty_state(
            icons::USER.at(26.0, palette.ink3),
            "Artist unavailable",
            "We couldn't find any details for this artist right now.",
            Some(reload_btn),
            palette,
        );
    };

    if state.page_loading && page.header.is_none() && page.sections.is_empty() {
        return wrap_scrollable(
            artist_loading_skeleton(hero_h, pad_x, state.skeleton_palette()),
            palette,
        );
    }

    let header = page.header.as_ref();

    // 1. The photo with the name on it, and the actions below.
    let photo_url = header.and_then(|h| best_thumbnail(&h.thumbs, 1200));
    let hero = artist_name(state, header, photo_url.is_some(), hero_h, pad_x);
    let actions = container(artist_action_bar(state, page, header, browse_id))
        .width(Length::Fill)
        .padding(Padding {
            top: 24.0,
            right: pad_x,
            bottom: 0.0,
            left: pad_x,
        });

    // 2. `.rest`: Top Songs table + Discography shelves + optional About biography.
    let mut rest: Column<'a, UiMessage> = Column::new().spacing(46.0).width(Length::Fill);

    if let Some(err) = state
        .page_error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        rest = rest.push(inline_error_banner(err, palette));
    }

    if !page.chips.is_empty() {
        rest = rest.push(chips_bar(&page.chips, palette, |_idx, chip| {
            UiMessage::SelectChip(chip.browse.clone())
        }));
    }

    // Match ArtistView.vue: first section as Top Songs table when `layout == Tracks`.
    let has_leading_top = page
        .sections
        .first()
        .is_some_and(|s| s.layout == SectionLayout::Tracks && !s.items.is_empty());

    let (top_section, discography_sections): (Option<&'a Section>, &'a [Section]) =
        if has_leading_top {
            (Some(&page.sections[0]), &page.sections[1..])
        } else {
            (None, &page.sections[..])
        };

    if let Some(top) = top_section {
        let heading = top
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Top songs");
        let on_more = top
            .more
            .as_ref()
            .map(|target| UiMessage::OpenBrowse(target.clone()));

        let top_block = Column::new()
            .spacing(10.0)
            .width(Length::Fill)
            .push(shelf_header(
                heading,
                None,
                Some("Show all"),
                on_more,
                palette,
            ))
            .push(render_track_table(state, &top.items));
        rest = rest.push(top_block);
    }

    if !discography_sections.is_empty() {
        rest = rest.push(render_sections(state, discography_sections, false));
    } else if top_section.is_none() && header.is_none() {
        rest = rest.push(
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

    if page.continuation.is_some() {
        let loading_more = state.page_loading || state.collection.loading_more;
        let label = if loading_more {
            "Loading more…"
        } else {
            "Load more"
        };
        let load_more_btn = button(
            container(
                text(label)
                    .size(14.0)
                    .font(theme::FONT_SEMIBOLD)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(ACTION_PILL_HEIGHT))
        .padding(Padding::from([0.0_f32, 22.0_f32]))
        .style(theme::secondary_button_style(palette))
        .on_press_maybe((!loading_more).then_some(UiMessage::LoadMorePage));

        rest = rest.push(
            container(load_more_btn)
                .width(Length::Fill)
                .align_x(Horizontal::Center),
        );
    }

    // Open borderless About section — rendered ONLY when `header.description` is non-empty
    // and not already duplicated by a parsed About message section.
    let has_about_section = discography_sections.iter().any(|s| {
        s.layout == SectionLayout::Message
            && s.title
                .as_deref()
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("about"))
            && s.text.as_deref().is_some_and(|t| !t.trim().is_empty())
    });
    if !has_about_section && let Some(description) = extract_about_description(header) {
        rest = rest.push(about_section(description, palette));
    }

    let rest_padded = container(rest).width(Length::Fill).padding(Padding {
        top: 30.0,
        right: pad_x,
        bottom: PAGE_PAD_BOTTOM,
        left: pad_x,
    });

    let root = Column::new()
        .spacing(0.0)
        .width(Length::Fill)
        .push(hero)
        .push(actions)
        .push(rest_padded);

    let mut layers = Stack::new().push(root).width(Length::Fill);
    if photo_url.is_some() && !palette.dark {
        layers = layers.push_under(shade(hero_h));
    }
    if let Some(photo) = photo_url.and_then(|url| state.images.get(url)) {
        let photo = shader(FadingPhoto {
            photo: photo.clone(),
            focus: [0.5, 0.18],
            fade: [0.38, 0.96],
        })
        .width(Length::Fill)
        .height(Length::Fixed((hero_h * PHOTO_REACH).round()));
        layers = layers.push_under(container(photo).width(Length::Fill).height(Length::Fill));
    }
    wrap_scrollable(layers.into(), palette)
}

fn hero_height(state: &UiState) -> f32 {
    (main_pane_width(state) * 0.50).clamp(340.0, 560.0).round()
}

/// On a light page the name keeps to the photo, on a shade of its own. It reaches a little further than in
/// Electron, where the words have a shadow as well.
fn shade<'a>(hero_h: f32) -> Element<'a, UiMessage> {
    let black = |alpha| Color::from_rgba(0.0, 0.0, 0.0, alpha);
    let gradient = gradient::Linear::new(Radians(std::f32::consts::PI))
        .add_stop(0.0, black(0.0))
        .add_stop(0.55, black(0.62))
        .add_stop(0.84, black(0.55))
        .add_stop(1.0, black(0.0));
    let shade = container(space())
        .width(Length::Fill)
        .height(Length::Fixed(hero_h * 0.77))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Gradient(Gradient::Linear(gradient))),
            ..container::Style::default()
        });
    container(shade)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: hero_h * 0.35,
            ..Padding::ZERO
        })
        .into()
}

fn artist_name<'a>(
    state: &'a UiState,
    header: Option<&'a Header>,
    pictured: bool,
    hero_h: f32,
    pad_x: f32,
) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let ink = if pictured { Color::WHITE } else { palette.ink };
    let title = header
        .map(|h| h.title.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Artist");
    let width = main_pane_width(state) - 2.0 * pad_x;

    let mut words = Column::new()
        .spacing(12.0)
        .width(Length::Fill)
        .push(fit_title(title, width, 240.0, 132.0, 2, ink));
    let facts = artist_facts(header);
    if !facts.is_empty() {
        words = words.push(
            text(facts)
                .size(16.0)
                .font(theme::FONT_MEDIUM)
                .line_height(1.4_f32)
                .color(ink)
                .shaping(text::Shaping::Auto),
        );
    }

    container(words)
        .width(Length::Fill)
        .height(if pictured {
            Length::Fixed(hero_h)
        } else {
            Length::Shrink
        })
        .align_y(Vertical::Bottom)
        .padding(Padding {
            top: 72.0,
            right: pad_x,
            bottom: 0.0,
            left: pad_x,
        })
        .into()
}

// ---------------------------------------------------------------------------
// Open Borderless Action Bar (Cleanly Below Hero — Zero Overlap)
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
        let shuffle = header.and_then(|h| h.shuffle.clone());
        shuffle
            .map(UiMessage::PlayWatchEndpoint)
            .or_else(|| resolve_artist_play_action(page, header))
    };

    let mut action_row: Row<'a, UiMessage> =
        Row::new().spacing(12.0).align_y(Vertical::Center).push(
            container(play_disc_button(
                is_artist_playing,
                PLAY_DISC_SIZE,
                palette,
                play_msg,
            ))
            .padding(Padding {
                top: 0.0,
                right: 8.0,
                bottom: 0.0,
                left: 0.0,
            }),
        );

    // "Subscribe" / "Subscribed" borderless pill (`accent` + `on_accent` when subscribed)
    if let Some(channel) = header.and_then(|h| h.channel.as_ref()) {
        let subscribed = channel.subscribed;
        let subscribe_btn = action_pill_button(
            None,
            if subscribed {
                "Subscribed"
            } else {
                "Subscribe"
            },
            subscribed,
            palette,
            UiMessage::ToggleSubscribeArtist,
        );
        action_row = action_row.push(subscribe_btn);
    }

    // "Radio" borderless pill (when `header.radio` is present)
    if let Some(radio_ep) = header.and_then(|h| h.radio.clone()) {
        let radio_btn = action_pill_button(
            Some(icons::BROADCAST.bold().at(17.0, palette.ink).into()),
            "Radio",
            false,
            palette,
            UiMessage::StartRadio(radio_ep),
        );
        action_row = action_row.push(radio_btn);
    }

    // 36×36 circular ghost icon button for Pin (`ArtistView.vue`)
    let is_pinned = state.is_pinned(browse_id)
        || header
            .and_then(|h| h.channel.as_ref())
            .is_some_and(|ch| state.is_pinned(&ch.id));
    action_row = action_row.push(tip(
        ghost_icon_button(
            icons::PUSH_PIN
                .fill_if(is_pinned)
                .at(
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
            UiMessage::TogglePinCurrentHeader,
        ),
        if is_pinned {
            "Unpin from sidebar"
        } else {
            "Pin to sidebar"
        },
        palette,
    ));

    // 36×36 circular ghost icon button for Copy link (`ArtistView.vue`)
    let share_channel_id = header
        .and_then(|h| h.channel.as_ref())
        .map(|c| c.id.as_str())
        .unwrap_or(browse_id);
    action_row = action_row.push(tip(
        ghost_icon_button(
            icons::LINK_SIMPLE.at(18.0, palette.ink2).into(),
            false,
            palette,
            UiMessage::CopyText(format!(
                "https://music.youtube.com/channel/{share_channel_id}"
            )),
        ),
        "Copy link",
        palette,
    ));

    container(action_row.wrap().vertical_spacing(10.0))
        .width(Length::Fill)
        .into()
}

fn ghost_icon_button<'a>(
    icon: Element<'a, UiMessage>,
    active: bool,
    palette: Palette,
    on_press: UiMessage,
) -> Element<'a, UiMessage> {
    button(container(icon).center(Length::Fill))
        .width(Length::Fixed(ICON_BUTTON_SIZE))
        .height(Length::Fixed(ICON_BUTTON_SIZE))
        .padding(Padding::ZERO)
        .on_press(on_press)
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

fn action_pill_button<'a>(
    icon: Option<Element<'a, UiMessage>>,
    label: &'a str,
    active: bool,
    palette: Palette,
    on_press: UiMessage,
) -> Element<'a, UiMessage> {
    let label = text(label)
        .size(14.0)
        .font(theme::FONT_SEMIBOLD)
        .wrapping(text::Wrapping::None);
    button(
        Row::new()
            .push(icon)
            .push(label)
            .spacing(8.0)
            .height(Length::Fill)
            .align_y(Vertical::Center),
    )
    .height(Length::Fixed(ACTION_PILL_HEIGHT))
    .padding(Padding::from([0.0_f32, 18.0_f32]))
    .style(action_pill_style(palette, active))
    .on_press(on_press)
    .into()
}

fn action_pill_style(p: Palette, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    let secondary = theme::secondary_button_style(p);
    move |theme, status| {
        if active {
            let border = Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 999.0.into(),
            };
            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(p.accent)),
                    text_color: p.on_accent,
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(p.accent_hover)),
                    text_color: p.on_accent,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(p.accent.scale_alpha(0.88))),
                    text_color: p.on_accent,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(p.accent.scale_alpha(0.45))),
                    text_color: p.on_accent.scale_alpha(0.55),
                    border,
                    ..button::Style::default()
                },
            }
        } else {
            secondary(theme, status)
        }
    }
}

// ---------------------------------------------------------------------------
// Open Borderless About Section (Rendered Only When Description Is Non-Empty)
// ---------------------------------------------------------------------------

fn about_section(description: &str, palette: Palette) -> Element<'_, UiMessage> {
    let heading = shelf_header("About", None, None, None, palette);

    let body_text = text(description)
        .size(15.0)
        .line_height(1.6_f32)
        .color(palette.ink2)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::WordOrGlyph);

    column![
        heading,
        container(body_text)
            .width(Length::Fill)
            .max_width(ABOUT_MAX_WIDTH),
    ]
    .spacing(12.0)
    .width(Length::Fill)
    .into()
}

// ---------------------------------------------------------------------------
// Loading Skeleton & Supporting Widgets
// ---------------------------------------------------------------------------

fn artist_loading_skeleton<'a>(
    hero_h: f32,
    pad_x: f32,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let hero_placeholder = container(
        column![
            skeleton_bar(
                Length::Fixed(420.0),
                96.0,
                12.0,
                palette.ink.scale_alpha(0.14)
            ),
            skeleton_bar(
                Length::Fixed(180.0),
                16.0,
                6.0,
                palette.ink.scale_alpha(0.09)
            ),
        ]
        .spacing(10.0),
    )
    .width(Length::Fill)
    .height(Length::Fixed(hero_h))
    .align_y(Vertical::Bottom)
    .padding([0.0, pad_x]);

    let actions_placeholder = container(
        row![
            skeleton_bar(
                Length::Fixed(PLAY_DISC_SIZE),
                PLAY_DISC_SIZE,
                PLAY_DISC_SIZE * 0.5,
                palette.ink.scale_alpha(0.12)
            ),
            skeleton_bar(
                Length::Fixed(112.0),
                ACTION_PILL_HEIGHT,
                19.0,
                palette.ink.scale_alpha(0.09)
            ),
            skeleton_bar(
                Length::Fixed(132.0),
                ACTION_PILL_HEIGHT,
                19.0,
                palette.ink.scale_alpha(0.09)
            ),
            skeleton_bar(
                Length::Fixed(96.0),
                ACTION_PILL_HEIGHT,
                19.0,
                palette.ink.scale_alpha(0.09)
            ),
        ]
        .spacing(12.0)
        .align_y(Vertical::Center),
    )
    .padding(Padding {
        top: 24.0,
        right: pad_x,
        bottom: 0.0,
        left: pad_x,
    });

    let body_placeholder = container(
        column![skeleton_rows(5, palette), skeleton_cards(6, palette)]
            .spacing(46.0)
            .width(Length::Fill),
    )
    .padding(Padding {
        top: 30.0,
        right: pad_x,
        bottom: PAGE_PAD_BOTTOM,
        left: pad_x,
    });

    column![hero_placeholder, actions_placeholder, body_placeholder]
        .spacing(0.0)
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
            icons::ARROW_CLOCKWISE.bold().at(13.0, palette.ink),
            text("Retry")
                .size(13.0)
                .font(theme::FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Vertical::Center),
    )
    .padding(Padding::from([7.0_f32, 14.0_f32]))
    .style(theme::secondary_button_style(palette))
    .on_press(UiMessage::RefreshPage);

    let inner = row![
        icons::WARNING_CIRCLE.fill().at(16.0, palette.danger),
        text(message)
            .size(13.5)
            .color(palette.ink)
            .width(Length::Fill)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
        retry_btn,
    ]
    .spacing(12.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    container(inner)
        .width(Length::Fill)
        .padding(Padding::from([12.0_f32, 16.0_f32]))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(
                palette
                    .danger
                    .scale_alpha(if palette.dark { 0.14 } else { 0.09 }),
            )),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(14.0),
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
                .size(14.0)
                .font(theme::FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(8.0)
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(ACTION_PILL_HEIGHT))
    .padding(Padding::from([0.0_f32, 18.0_f32]))
    .style(theme::accent_button_style(palette))
    .on_press(on_press)
    .into()
}

fn wrap_scrollable(content: Element<'_, UiMessage>, palette: Palette) -> Element<'_, UiMessage> {
    scrollable(container(content).width(Length::Fill))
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

/// What is known about the artist, or else how many follow them.
fn artist_facts(header: Option<&Header>) -> String {
    let Some(header) = header else {
        return String::new();
    };
    let facts: Vec<&str> = header
        .facts
        .iter()
        .map(|fact| fact.trim())
        .filter(|fact| !fact.is_empty())
        .collect();
    if !facts.is_empty() {
        return facts.join(", ");
    }
    let count = header.channel.as_ref().and_then(|channel| {
        let count = channel.subscriber_count.as_deref()?.trim();
        (!count.is_empty()).then_some(count)
    });
    match count {
        Some(count) if is_bare_count(count) => format!("{count} subscribers"),
        Some(count) => count.to_owned(),
        None => String::new(),
    }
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
                context_items: playable.into(),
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
    use iced::widget::image;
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
            colour: None,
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
    fn facts_go_before_the_number_of_subscribers() {
        let mut header = sample_artist_header(true, false, None);
        assert_eq!(artist_facts(Some(&header)), "12M monthly audience");
        header.facts.clear();
        assert_eq!(artist_facts(Some(&header)), "3.4M subscribers");
        header.channel.as_mut().expect("channel").subscriber_count = Some("840K".to_owned());
        assert_eq!(artist_facts(Some(&header)), "840K subscribers");
        header.channel = None;
        assert_eq!(artist_facts(Some(&header)), "");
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
        let seed = Seed::plain(205.0, 0.16);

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

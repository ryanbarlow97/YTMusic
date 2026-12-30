//! Left navigation sidebar for `ytmusic-ui` with expanded and slim collapsible
//! modes, live download status pills, and a persistent scrollable pinned
//! collections list designed to sit inside the shell's rounded glass pane.

use std::borrow::Cow;

use iced::alignment::{Horizontal, Vertical};
use iced::time::Duration;
use iced::widget::{
    Column, Row, button, column, container, hover, opaque, row, rule, scrollable, space, stack,
    text, tooltip,
};
use iced::{
    Background, Border, Color, Element, Font, Length, Padding, Shadow, Theme, Vector, font,
};
use ytmusic_core::{DownloadJobStatus, ItemKind, LibraryTab, PinnedItem, Route};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::widgets::controls::icon_button;
use crate::widgets::media::cover;

/// Fixed width in logical pixels of the collapsed/slim navigation rail.
pub const SIDEBAR_SLIM_WIDTH: f32 = 76.0;

const SIDEBAR_MIN_WIDTH: f32 = 248.0;
const SIDEBAR_MAX_WIDTH: f32 = 420.0;
const SIDEBAR_DEFAULT_WIDTH: f32 = 248.0;
const SIDEBAR_AUTO_SLIM_BREAKPOINT: f32 = 1080.0;

const NAV_ITEM_HEIGHT: f32 = 42.0;
const NAV_ICON_SIZE: f32 = 20.0;
const ITEM_RADIUS: f32 = 11.0;
const SLIM_ITEM_WIDTH: f32 = 56.0;

const PIN_ROW_HEIGHT: f32 = 64.0;
const PIN_COVER_SIZE: f32 = 48.0;
const PIN_COVER_RADIUS: f32 = 8.0;
const PIN_SCROLL_BOTTOM_CLEARANCE: f32 = 112.0;
const FLOATING_COLLAPSE_BOTTOM: f32 = 102.0;

const TOOLTIP_DELAY_MS: u64 = 260;

const FONT_MEDIUM: Font = Font {
    weight: font::Weight::Medium,
    ..Font::DEFAULT
};

const FONT_SEMIBOLD: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};

/// Renders the left navigation sidebar in either expanded or slim rail mode.
///
/// Designed as a clean, borderless translucent pane layout with no heavy brand
/// header or right border wall, allowing the parent shell to frame it inside a
/// `16px`-rounded glass pane. Automatically collapses to [`SIDEBAR_SLIM_WIDTH`]
/// when `state.config.appearance.sidebar_slim` is enabled or
/// `state.viewport_w < 1080.0`; otherwise clamps
/// `state.config.appearance.sidebar_width` into `248.0..=420.0`.
pub fn sidebar<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let slim = is_slim_mode(state);
    let width = resolved_width(state, slim);

    let main_col = column![
        primary_nav(state, slim, palette),
        pinned_section(state, slim, width, palette),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(if slim {
        Horizontal::Center
    } else {
        Horizontal::Left
    });

    let body = stack![main_col, floating_bottom_controls(state, slim, palette)]
        .width(Length::Fill)
        .height(Length::Fill);

    container(body)
        .width(Length::Fixed(width))
        .height(Length::Fill)
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(palette.ink),
            background: None,
            ..container::Style::default()
        })
        .into()
}

// ---------------------------------------------------------------------------
// Primary Navigation
// ---------------------------------------------------------------------------

fn primary_nav<'a>(state: &'a UiState, slim: bool, palette: Palette) -> Element<'a, UiMessage> {
    let home_active = matches!(state.route, Route::Home);
    let explore_active = matches!(state.route, Route::Explore);
    let releases_active = matches!(state.route, Route::NewReleases);
    let charts_active = matches!(state.route, Route::Charts);
    let moods_active = matches!(state.route, Route::Moods);
    let listening_active = matches!(state.route, Route::Listening);
    let library_active = is_library_route(&state.route);
    let downloads_active = is_downloads_route(&state.route);
    let history_active = matches!(state.route, Route::History);

    let dl_count = state.downloads.tracks.len();
    let active_jobs = active_download_count(state);

    let items: [NavItemSpec<'a>; 9] = [
        NavItemSpec {
            label: "Home",
            icon: icons::home(NAV_ICON_SIZE, nav_icon_color(home_active, palette)).into(),
            active: home_active,
            message: UiMessage::Navigate(Route::Home),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Explore",
            icon: icons::compass(NAV_ICON_SIZE, nav_icon_color(explore_active, palette)).into(),
            active: explore_active,
            message: UiMessage::Navigate(Route::Explore),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "New releases",
            icon: icons::sparkles(NAV_ICON_SIZE, nav_icon_color(releases_active, palette)).into(),
            active: releases_active,
            message: UiMessage::Navigate(Route::NewReleases),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Charts",
            icon: icons::flame(NAV_ICON_SIZE, nav_icon_color(charts_active, palette)).into(),
            active: charts_active,
            message: UiMessage::Navigate(Route::Charts),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Moods and genres",
            icon: icons::disc(NAV_ICON_SIZE, nav_icon_color(moods_active, palette)).into(),
            active: moods_active,
            message: UiMessage::Navigate(Route::Moods),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Your listening",
            icon: icons::chart(NAV_ICON_SIZE, nav_icon_color(listening_active, palette)).into(),
            active: listening_active,
            message: UiMessage::Navigate(Route::Listening),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Your library",
            icon: icons::library(NAV_ICON_SIZE, nav_icon_color(library_active, palette)).into(),
            active: library_active,
            message: UiMessage::Navigate(Route::Library {
                tab: LibraryTab::Playlists,
            }),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Downloads",
            icon: icons::download(NAV_ICON_SIZE, nav_icon_color(downloads_active, palette)).into(),
            active: downloads_active,
            message: UiMessage::Navigate(Route::Downloads {
                collection_id: None,
            }),
            badge: NavBadge::Downloads {
                downloaded_count: dl_count,
                active_jobs,
            },
            tooltip_override: Some(downloads_slim_tooltip(dl_count, active_jobs > 0)),
        },
        NavItemSpec {
            label: "History",
            icon: icons::clock(NAV_ICON_SIZE, nav_icon_color(history_active, palette)).into(),
            active: history_active,
            message: UiMessage::Navigate(Route::History),
            badge: NavBadge::None,
            tooltip_override: None,
        },
    ];

    let mut list: Column<'a, UiMessage> = Column::with_capacity(items.len())
        .spacing(0.0)
        .width(Length::Fill)
        .align_x(if slim {
            Horizontal::Center
        } else {
            Horizontal::Left
        });

    for spec in items {
        list = list.push(nav_item(spec, slim, palette));
    }

    container(list)
        .width(Length::Fill)
        .padding(Padding {
            top: 10.0,
            right: 10.0,
            bottom: 8.0,
            left: 10.0,
        })
        .into()
}

// ---------------------------------------------------------------------------
// Pinned Collections Section
// ---------------------------------------------------------------------------

fn pinned_section<'a>(
    state: &'a UiState,
    slim: bool,
    sidebar_w: f32,
    palette: Palette,
) -> Element<'a, UiMessage> {
    if slim {
        let mut col: Column<'a, UiMessage> = Column::new()
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center);

        if state.account.signed_in || !state.pins.is_empty() {
            col = col.push(section_hairline(palette));
        }

        if state.account.signed_in {
            let new_playlist_btn = with_tooltip(
                icon_button(
                    icons::plus(16.0, palette.ink2).into(),
                    32.0,
                    false,
                    palette,
                    Some(UiMessage::OpenCreatePlaylistModal),
                ),
                "New playlist",
                tooltip::Position::Right,
                palette,
            );
            col = col.push(
                container(new_playlist_btn)
                    .width(Length::Fill)
                    .align_x(Horizontal::Center)
                    .padding(Padding {
                        top: 8.0,
                        right: 0.0,
                        bottom: 4.0,
                        left: 0.0,
                    }),
            );
        }

        if state.pins.is_empty() {
            col = col.push(space().height(Length::Fill));
        } else {
            let mut list: Column<'a, UiMessage> = Column::with_capacity(state.pins.len())
                .spacing(4.0)
                .width(Length::Fill)
                .align_x(Horizontal::Center)
                .padding(Padding {
                    top: 4.0,
                    right: 0.0,
                    bottom: PIN_SCROLL_BOTTOM_CLEARANCE,
                    left: 0.0,
                });

            for pin in &state.pins {
                let active = is_pin_active(&state.route, pin);
                list = list.push(pinned_tile_slim(pin, active, &state.images, palette));
            }

            let scroller = scrollable(list)
                .direction(thin_vertical_scrollbar())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::subtle_scrollable_style(palette));

            col = col.push(scroller);
        }

        return col.into();
    }

    // Expanded mode: hairline separator + Pinned header (+ New Playlist button when signed in)
    let mut header_row: Row<'a, UiMessage> = Row::new()
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .push(
            text("Pinned")
                .size(13.0)
                .font(FONT_SEMIBOLD)
                .color(palette.ink3)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .push(space::horizontal());

    if state.account.signed_in {
        let new_playlist_btn = with_tooltip(
            icon_button(
                icons::plus(16.0, palette.ink2).into(),
                30.0,
                false,
                palette,
                Some(UiMessage::OpenCreatePlaylistModal),
            ),
            "New playlist",
            tooltip::Position::Top,
            palette,
        );
        header_row = header_row.push(new_playlist_btn);
    }

    let header = container(header_row)
        .width(Length::Fill)
        .align_y(Vertical::Center)
        .padding(Padding {
            top: 10.0,
            right: 10.0,
            bottom: 6.0,
            left: 16.0,
        });

    let body: Element<'a, UiMessage> = if state.pins.is_empty() {
        if !state.account.signed_in {
            signed_out_invite(palette)
        } else {
            container(
                text("Pin playlists, albums, or artists for quick access.")
                    .size(13.0)
                    .line_height(1.4_f32)
                    .color(palette.ink3)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: 4.0,
                right: 14.0,
                bottom: PIN_SCROLL_BOTTOM_CLEARANCE,
                left: 16.0,
            })
            .into()
        }
    } else {
        // Horizontal budget for single-line ellipsized pin title/subtitle:
        // sidebar_w - list pad (10+6) - row pad (8+32) - cover (48) - gap (12) - scrollbar (6)
        let text_budget = (sidebar_w - 122.0).max(56.0);

        let mut list: Column<'a, UiMessage> = Column::with_capacity(state.pins.len())
            .spacing(2.0)
            .width(Length::Fill)
            .padding(Padding {
                top: 0.0,
                right: 6.0,
                bottom: PIN_SCROLL_BOTTOM_CLEARANCE,
                left: 10.0,
            });

        for pin in &state.pins {
            let active = is_pin_active(&state.route, pin);
            let playing = is_pin_playing(state, pin);
            let downloaded = is_pin_downloaded(state, pin);
            list = list.push(pinned_row_expanded(
                pin,
                active,
                playing,
                downloaded,
                text_budget,
                &state.images,
                palette,
            ));
        }

        scrollable(list)
            .direction(thin_vertical_scrollbar())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::subtle_scrollable_style(palette))
            .into()
    };

    column![section_hairline(palette), header, body]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn signed_out_invite<'a>(palette: Palette) -> Element<'a, UiMessage> {
    let prompt = text(
        "Sign in to see your playlists, albums and likes, and to shape what gets recommended.",
    )
    .size(13.5)
    .line_height(1.45_f32)
    .color(palette.ink2)
    .shaping(text::Shaping::Auto)
    .wrapping(text::Wrapping::WordOrGlyph);

    let sign_in_btn = button(
        container(
            text("Sign in")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .center_y(Length::Fill),
    )
    .height(Length::Fixed(36.0))
    .padding(Padding::from([0.0_f32, 18.0_f32]))
    .on_press(UiMessage::OpenSignInModal)
    .style(primary_pill_style(palette));

    let card = container(
        column![prompt, sign_in_btn]
            .spacing(14.0)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(16.0)
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 14.0.into(),
        },
        ..container::Style::default()
    });

    scrollable(container(card).width(Length::Fill).padding(Padding {
        top: 4.0,
        right: 12.0,
        bottom: PIN_SCROLL_BOTTOM_CLEARANCE,
        left: 12.0,
    }))
    .direction(thin_vertical_scrollbar())
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::subtle_scrollable_style(palette))
    .into()
}

fn pin_artwork<'a>(
    pin: &'a PinnedItem,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, UiMessage> {
    if pin.thumb.is_none() && (pin.browse.id == "VLLM" || pin.id == "VLLM") {
        return container(icons::heart(20.0, palette.on_accent))
            .center_x(Length::Fixed(PIN_COVER_SIZE))
            .center_y(Length::Fixed(PIN_COVER_SIZE))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.accent)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: PIN_COVER_RADIUS.into(),
                },
                ..container::Style::default()
            })
            .into();
    }

    cover(
        pin.thumb.as_deref(),
        PIN_COVER_SIZE,
        PIN_COVER_RADIUS,
        pin.kind == ItemKind::Artist,
        images,
        palette,
    )
}

fn pinned_row_expanded<'a>(
    pin: &'a PinnedItem,
    active: bool,
    playing: bool,
    downloaded: bool,
    text_budget: f32,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let artwork = pin_artwork(pin, images, palette);

    let title_label = ellipsize_for_width(pin_title(pin), text_budget, 15.0);
    let icon_reserve = 15.0 + if downloaded { 15.0 } else { 0.0 };
    let subtitle_budget = (text_budget - icon_reserve).max(32.0);
    let subtitle_label = ellipsize_for_width(pin_subtitle(pin), subtitle_budget, 13.0);

    let title_el = container(
        text(title_label)
            .size(15.0)
            .font(FONT_MEDIUM)
            .line_height(1.2_f32)
            .color(if playing { palette.accent } else { palette.ink })
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true);

    let mut sub_row: Row<'a, UiMessage> = Row::new()
        .spacing(4.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .push(icons::pin(11.0, palette.accent));

    if downloaded {
        sub_row = sub_row.push(icons::circle_arrow_down(11.0, palette.accent));
    }

    sub_row = sub_row.push(
        container(
            text(subtitle_label)
                .size(13.0)
                .line_height(1.2_f32)
                .color(palette.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true),
    );

    let labels = column![title_el, sub_row].spacing(2.0).width(Length::Fill);

    let row_content = row![artwork, labels]
        .spacing(12.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fill);

    let row_btn = button(row_content)
        .width(Length::Fill)
        .height(Length::Fixed(PIN_ROW_HEIGHT))
        .padding(Padding {
            top: 8.0,
            right: 32.0,
            bottom: 8.0,
            left: 8.0,
        })
        .clip(true)
        .on_press(UiMessage::OpenBrowse(pin.browse.clone()))
        .style(pin_item_style(palette, active));

    let remove_id = if !pin.id.is_empty() {
        pin.id.clone()
    } else {
        pin.browse.id.clone()
    };

    let unpin_btn = with_tooltip(
        button(container(icons::close(13.0, palette.ink2)).center(Length::Fill))
            .width(Length::Fixed(26.0))
            .height(Length::Fixed(26.0))
            .padding(0.0)
            .on_press(UiMessage::RemovePin(remove_id))
            .style(unpin_button_style(palette))
            .into(),
        "Unpin",
        tooltip::Position::Top,
        palette,
    );

    let unpin_overlay = container(unpin_btn)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Right)
        .align_y(Vertical::Center)
        .padding(Padding {
            top: 0.0,
            right: 6.0,
            bottom: 0.0,
            left: 0.0,
        });

    hover(row_btn, unpin_overlay)
}

fn pinned_tile_slim<'a>(
    pin: &'a PinnedItem,
    active: bool,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let artwork = pin_artwork(pin, images, palette);

    let tile = button(container(artwork).center(Length::Fill))
        .width(Length::Fixed(SLIM_ITEM_WIDTH))
        .height(Length::Fixed(SLIM_ITEM_WIDTH))
        .padding(0.0)
        .on_press(UiMessage::OpenBrowse(pin.browse.clone()))
        .style(pin_item_style(palette, active));

    with_tooltip(
        tile.into(),
        pin_tooltip_label(pin),
        tooltip::Position::Right,
        palette,
    )
}

// ---------------------------------------------------------------------------
// Floating Collapse & Shortcuts Controls (Above Dock Clearance)
// ---------------------------------------------------------------------------

fn floating_bottom_controls<'a>(
    state: &'a UiState,
    slim: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let collapse_tip = if slim {
        "Expand sidebar"
    } else {
        "Collapse sidebar"
    };

    let collapse_btn = with_tooltip(
        button(container(icons::panel_left(17.0, palette.ink2)).center(Length::Fill))
            .width(Length::Fixed(34.0))
            .height(Length::Fixed(34.0))
            .padding(0.0)
            .on_press(UiMessage::ToggleSidebarSlim)
            .style(floating_circle_style(palette))
            .into(),
        collapse_tip,
        if slim {
            tooltip::Position::Right
        } else {
            tooltip::Position::Top
        },
        palette,
    );

    if slim {
        return container(opaque(collapse_btn))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Bottom)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: FLOATING_COLLAPSE_BOTTOM,
                left: 0.0,
            })
            .into();
    }

    let shortcuts_color = if state.shortcut_sheet_open {
        palette.accent
    } else {
        palette.ink2
    };
    let shortcuts_btn = with_tooltip(
        button(container(icons::keyboard(15.0, shortcuts_color)).center(Length::Fill))
            .width(Length::Fixed(32.0))
            .height(Length::Fixed(32.0))
            .padding(0.0)
            .on_press(UiMessage::ToggleShortcutSheet)
            .style(floating_circle_style(palette))
            .into(),
        "Keyboard shortcuts (?)",
        tooltip::Position::Top,
        palette,
    );

    let cluster = row![shortcuts_btn, collapse_btn]
        .spacing(6.0)
        .align_y(Vertical::Center);

    container(opaque(cluster))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Right)
        .align_y(Vertical::Bottom)
        .padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: FLOATING_COLLAPSE_BOTTOM,
            left: 0.0,
        })
        .into()
}

// ---------------------------------------------------------------------------
// Navigation Item & Download Badges
// ---------------------------------------------------------------------------

enum NavBadge {
    None,
    Downloads {
        downloaded_count: usize,
        active_jobs: usize,
    },
}

struct NavItemSpec<'a> {
    label: &'a str,
    icon: Element<'a, UiMessage>,
    active: bool,
    message: UiMessage,
    badge: NavBadge,
    tooltip_override: Option<Cow<'a, str>>,
}

fn nav_item<'a>(spec: NavItemSpec<'a>, slim: bool, palette: Palette) -> Element<'a, UiMessage> {
    if slim {
        let icon_layer = container(spec.icon).center(Length::Fill);

        let slim_content: Element<'a, UiMessage> = match spec.badge {
            NavBadge::Downloads {
                downloaded_count,
                active_jobs,
            } if active_jobs > 0 || downloaded_count > 0 => stack![
                icon_layer,
                container(download_slim_dot(active_jobs > 0, palette))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Right)
                    .align_y(Vertical::Top)
                    .padding(Padding {
                        top: 8.0,
                        right: 12.0,
                        bottom: 0.0,
                        left: 0.0,
                    }),
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
            _ => icon_layer.into(),
        };

        let btn = button(slim_content)
            .width(Length::Fixed(SLIM_ITEM_WIDTH))
            .height(Length::Fixed(NAV_ITEM_HEIGHT))
            .padding(0.0)
            .on_press(spec.message)
            .style(nav_pill_style(palette, spec.active));

        let tip_label = spec.tooltip_override.unwrap_or(Cow::Borrowed(spec.label));
        return with_tooltip(btn.into(), tip_label, tooltip::Position::Right, palette);
    }

    let icon_slot = container(spec.icon)
        .center_x(Length::Fixed(22.0))
        .center_y(Length::Fill);

    let label_el = container(
        text(spec.label)
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .align_y(Vertical::Center)
    .clip(true);

    let mut content: Row<'a, UiMessage> = Row::new()
        .spacing(14.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fill)
        .push(icon_slot)
        .push(label_el);

    if let NavBadge::Downloads {
        downloaded_count,
        active_jobs,
    } = spec.badge
        && (active_jobs > 0 || downloaded_count > 0)
    {
        content = content.push(download_expanded_badge(
            downloaded_count,
            active_jobs,
            palette,
        ));
    }

    button(content)
        .width(Length::Fill)
        .height(Length::Fixed(NAV_ITEM_HEIGHT))
        .padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 0.0,
            left: 12.0,
        })
        .clip(true)
        .on_press(spec.message)
        .style(nav_pill_style(palette, spec.active))
        .into()
}

fn download_expanded_badge<'a>(
    downloaded_count: usize,
    active_jobs: usize,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let busy = active_jobs > 0;
    let count = if busy { active_jobs } else { downloaded_count };

    let (bg, fg) = if busy {
        (palette.accent, palette.on_accent)
    } else {
        (palette.ink.scale_alpha(0.10), palette.ink2)
    };

    container(
        text(download_count_label(count))
            .size(11.5)
            .font(FONT_SEMIBOLD)
            .color(fg)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([1.0_f32, 7.0_f32]))
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn download_slim_dot<'a>(active_download: bool, palette: Palette) -> Element<'a, UiMessage> {
    let dot_color = if active_download {
        palette.accent
    } else {
        palette.ink2
    };

    container(space())
        .width(Length::Fixed(6.0))
        .height(Length::Fixed(6.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(dot_color)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 999.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

// ---------------------------------------------------------------------------
// Dividers, Tooltips & Styles
// ---------------------------------------------------------------------------

fn section_hairline<'a>(palette: Palette) -> Element<'a, UiMessage> {
    container(
        rule::horizontal(1.0).style(move |_theme: &Theme| rule::Style {
            color: palette.ink.scale_alpha(0.09),
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        }),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 0.0,
        right: 10.0,
        bottom: 0.0,
        left: 10.0,
    })
    .into()
}

fn thin_vertical_scrollbar() -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(4.0)
            .scroller_width(4.0)
            .margin(1.0),
    )
}

fn with_tooltip<'a>(
    content: Element<'a, UiMessage>,
    label: impl Into<Cow<'a, str>>,
    position: tooltip::Position,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let label = label.into();
    if label.is_empty() {
        return content;
    }

    let tip = container(
        text(label)
            .size(12.0)
            .font(FONT_MEDIUM)
            .color(palette.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([5.0_f32, 10.0_f32]));

    tooltip(content, tip, position)
        .gap(8.0)
        .padding(0.0)
        .delay(Duration::from_millis(TOOLTIP_DELAY_MS))
        .style(move |_theme: &Theme| tooltip_box_style(palette))
        .into()
}

fn nav_icon_color(active: bool, palette: Palette) -> Color {
    if active { palette.ink } else { palette.ink2 }
}

fn nav_pill_style(
    palette: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: ITEM_RADIUS.into(),
        };

        if active {
            match status {
                button::Status::Active | button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(0.18))),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(0.08))),
                    text_color: palette.ink3,
                    border,
                    ..button::Style::default()
                },
            }
        } else {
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
                    text_color: palette.ink3.scale_alpha(0.45),
                    border,
                    ..button::Style::default()
                },
            }
        }
    }
}

fn pin_item_style(
    palette: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: ITEM_RADIUS.into(),
        };

        if active {
            match status {
                button::Status::Active | button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(0.18))),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(0.08))),
                    text_color: palette.ink3,
                    border,
                    ..button::Style::default()
                },
            }
        } else {
            match status {
                button::Status::Active => button::Style {
                    background: None,
                    text_color: palette.ink,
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
                    text_color: palette.ink3.scale_alpha(0.45),
                    border,
                    ..button::Style::default()
                },
            }
        }
    }
}

fn floating_circle_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.30 } else { 0.12 }),
        offset: Vector::new(0.0, 4.0),
        blur_radius: 12.0,
    };

    move |_theme, status| {
        let border = Border {
            color: palette.border,
            width: 1.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(palette.raise.scale_alpha(0.82))),
                text_color: palette.ink2,
                border,
                shadow,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(palette.raise2.scale_alpha(0.92))),
                text_color: palette.ink,
                border: Border {
                    color: palette.border_strong,
                    ..border
                },
                shadow,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(palette.raise)),
                text_color: palette.ink,
                border,
                shadow,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(palette.raise.scale_alpha(0.45))),
                text_color: palette.ink3.scale_alpha(0.45),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn primary_pill_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = Color::from_rgba(
        palette.ink.r + (palette.well.r - palette.ink.r) * 0.14,
        palette.ink.g + (palette.well.g - palette.ink.g) * 0.14,
        palette.ink.b + (palette.well.b - palette.ink.b) * 0.14,
        1.0,
    );
    let press_bg = Color::from_rgba(
        palette.ink.r + (palette.well.r - palette.ink.r) * 0.22,
        palette.ink.g + (palette.well.g - palette.ink.g) * 0.22,
        palette.ink.b + (palette.well.b - palette.ink.b) * 0.22,
        1.0,
    );

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(palette.ink)),
                text_color: palette.well,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(hover_bg)),
                text_color: palette.well,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(press_bg)),
                text_color: palette.well,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.35))),
                text_color: palette.well.scale_alpha(0.60),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn unpin_button_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: palette.ink3,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.12))),
                text_color: palette.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.18))),
                text_color: palette.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: palette.ink3.scale_alpha(0.42),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn tooltip_box_style(palette: Palette) -> container::Style {
    container::Style {
        text_color: Some(palette.ink),
        background: Some(Background::Color(if palette.dark {
            palette.raise2
        } else {
            palette.surface
        })),
        border: Border {
            color: palette.border_strong,
            width: 1.0,
            radius: 8.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.40 } else { 0.14 }),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        },
        ..container::Style::default()
    }
}

// ---------------------------------------------------------------------------
// Pure Layout, Routing & Formatting Helpers
// ---------------------------------------------------------------------------

fn is_slim_mode(state: &UiState) -> bool {
    state.config.appearance.sidebar_slim || state.viewport_w < SIDEBAR_AUTO_SLIM_BREAKPOINT
}

fn resolved_width(state: &UiState, slim: bool) -> f32 {
    if slim {
        SIDEBAR_SLIM_WIDTH
    } else {
        let raw = state.config.appearance.sidebar_width;
        if raw.is_finite() {
            raw.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
        } else {
            SIDEBAR_DEFAULT_WIDTH
        }
    }
}

fn is_library_route(route: &Route) -> bool {
    matches!(route, Route::Library { .. })
}

fn is_downloads_route(route: &Route) -> bool {
    matches!(route, Route::Downloads { .. })
}

fn is_pin_active(route: &Route, pin: &PinnedItem) -> bool {
    let Route::Browse { target } = route else {
        return false;
    };

    if target.params != pin.browse.params {
        return false;
    }

    if !pin.browse.id.is_empty() && target.id == pin.browse.id {
        return true;
    }

    if !pin.id.is_empty() && target.id == pin.id {
        return true;
    }

    if let Some(pl_id) = pin.playlist_id.as_deref().filter(|s| !s.is_empty()) {
        let norm_target = target.id.strip_prefix("VL").unwrap_or(&target.id);
        let norm_pl = pl_id.strip_prefix("VL").unwrap_or(pl_id);
        if !norm_target.is_empty() && norm_target == norm_pl {
            return true;
        }
    }

    false
}

fn is_pin_playing(state: &UiState, pin: &PinnedItem) -> bool {
    if state.player.track.is_none() {
        return false;
    }

    let Some(active_pl) = state
        .player
        .playlist_id
        .as_deref()
        .map(|id| id.strip_prefix("VL").unwrap_or(id))
        .filter(|id| !id.is_empty())
    else {
        return false;
    };

    if let Some(pin_pl) = pin
        .playlist_id
        .as_deref()
        .map(|id| id.strip_prefix("VL").unwrap_or(id))
        .filter(|id| !id.is_empty())
        && pin_pl == active_pl
    {
        return true;
    }

    let norm_browse = pin.browse.id.strip_prefix("VL").unwrap_or(&pin.browse.id);
    !norm_browse.is_empty() && norm_browse == active_pl
}

fn is_pin_downloaded(state: &UiState, pin: &PinnedItem) -> bool {
    (!pin.browse.id.is_empty() && state.downloads.collections.contains_key(&pin.browse.id))
        || (!pin.id.is_empty() && state.downloads.collections.contains_key(&pin.id))
}

fn active_download_count(state: &UiState) -> usize {
    state
        .downloads
        .jobs
        .iter()
        .filter(|job| match job.status {
            DownloadJobStatus::Downloading => true,
            DownloadJobStatus::Queued => !state.downloads.paused,
            DownloadJobStatus::Failed => false,
        })
        .count()
}

fn download_count_label(count: usize) -> String {
    if count > 999 {
        "999+".to_owned()
    } else {
        count.to_string()
    }
}

fn downloads_slim_tooltip(count: usize, active_download: bool) -> Cow<'static, str> {
    match (count > 0, active_download) {
        (true, true) => Cow::Owned(format!(
            "Downloads ({}) · Downloading…",
            download_count_label(count)
        )),
        (true, false) => Cow::Owned(format!("Downloads ({})", download_count_label(count))),
        (false, true) => Cow::Borrowed("Downloads · Downloading…"),
        (false, false) => Cow::Borrowed("Downloads"),
    }
}

fn pin_title(pin: &PinnedItem) -> &str {
    let trimmed = pin.title.trim();
    if trimmed.is_empty() {
        "Untitled"
    } else {
        trimmed
    }
}

fn pin_subtitle(pin: &PinnedItem) -> &str {
    let trimmed = pin.subtitle.trim();
    if !trimmed.is_empty() {
        return trimmed;
    }

    match pin.kind {
        ItemKind::Album => "Album",
        ItemKind::Playlist => "Playlist",
        ItemKind::Artist => "Artist",
        ItemKind::Podcast => "Podcast",
        ItemKind::Mood => "Mood",
        ItemKind::Song => "Song",
        ItemKind::Video => "Video",
        ItemKind::Episode => "Episode",
        ItemKind::Other => "Collection",
    }
}

fn pin_tooltip_label(pin: &PinnedItem) -> Cow<'_, str> {
    let title = pin_title(pin);
    let sub = pin.subtitle.trim();
    if sub.is_empty() || sub == title {
        Cow::Borrowed(title)
    } else {
        Cow::Owned(format!("{title} · {sub}"))
    }
}

/// Estimates single-line glyph advance and appends `…` when text would exceed
/// `max_width_px`. Always paired with `text::Wrapping::None` + `clip(true)`.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::{BrowseTarget, DownloadJob, DownloadedTrack};

    fn sample_pin(id: &str, kind: ItemKind, title: &str, subtitle: &str) -> PinnedItem {
        PinnedItem {
            id: id.to_owned(),
            kind,
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            thumb: None,
            browse: BrowseTarget {
                id: id.to_owned(),
                params: None,
                kind: Some(kind),
            },
            playlist_id: (kind == ItemKind::Playlist)
                .then(|| id.trim_start_matches("VL").to_owned()),
        }
    }

    fn sample_job(video_id: &str, status: DownloadJobStatus) -> DownloadJob {
        DownloadJob {
            video_id: video_id.to_owned(),
            title: "Track".to_owned(),
            artist: "Artist".to_owned(),
            thumb_url: None,
            collection_id: None,
            status,
            progress: 40,
            speed: Some("1.4 MB/s".to_owned()),
            error: None,
        }
    }

    fn sample_downloaded_track(video_id: &str) -> DownloadedTrack {
        DownloadedTrack {
            video_id: video_id.to_owned(),
            title: "Offline Track".to_owned(),
            artists: Vec::new(),
            album: None,
            duration_seconds: 210,
            duration_text: "3:30".to_owned(),
            file: format!("/tmp/{video_id}.opus"),
            cover: None,
            size_bytes: 4_000_000,
            format: "opus".to_owned(),
            bitrate_kbps: Some(160),
            added_at_ms: 1_700_000_000_000,
            collection_ids: Vec::new(),
        }
    }

    #[test]
    fn slim_mode_and_width_clamping() {
        let mut state = UiState {
            viewport_w: 1380.0,
            ..UiState::default()
        };
        state.config.appearance.sidebar_slim = false;
        state.config.appearance.sidebar_width = 248.0;
        assert!(!is_slim_mode(&state));
        assert_eq!(resolved_width(&state, false), 248.0);

        state.config.appearance.sidebar_width = 120.0;
        assert_eq!(resolved_width(&state, false), SIDEBAR_MIN_WIDTH);

        state.config.appearance.sidebar_width = 540.0;
        assert_eq!(resolved_width(&state, false), SIDEBAR_MAX_WIDTH);

        state.config.appearance.sidebar_width = f32::NAN;
        assert_eq!(resolved_width(&state, false), SIDEBAR_DEFAULT_WIDTH);

        state.viewport_w = 1079.0;
        assert!(is_slim_mode(&state));
        assert_eq!(resolved_width(&state, true), SIDEBAR_SLIM_WIDTH);

        state.viewport_w = 1440.0;
        state.config.appearance.sidebar_slim = true;
        assert!(is_slim_mode(&state));
        assert_eq!(resolved_width(&state, true), SIDEBAR_SLIM_WIDTH);
    }

    #[test]
    fn nav_styles_are_borderless_with_neutral_ink_washes() {
        let palette = Palette::build(Seed::DEFAULT, true);
        let theme = palette.iced_theme();

        let active_style = nav_pill_style(palette, true)(&theme, button::Status::Active);
        assert_eq!(active_style.border.width, 0.0);
        assert_eq!(
            active_style.background,
            Some(Background::Color(palette.ink.scale_alpha(0.15)))
        );
        assert_eq!(active_style.text_color, palette.ink);
        assert_eq!(nav_icon_color(true, palette), palette.ink);

        let hover_style = nav_pill_style(palette, false)(&theme, button::Status::Hovered);
        assert_eq!(hover_style.border.width, 0.0);
        assert_eq!(
            hover_style.background,
            Some(Background::Color(palette.ink.scale_alpha(0.09)))
        );
        assert_eq!(hover_style.text_color, palette.ink);
    }

    #[test]
    fn route_and_pin_active_matching() {
        for tab in LibraryTab::ALL {
            assert!(is_library_route(&Route::Library { tab }));
        }
        assert!(!is_library_route(&Route::Home));

        assert!(is_downloads_route(&Route::Downloads {
            collection_id: None
        }));
        assert!(is_downloads_route(&Route::Downloads {
            collection_id: Some("album-1".to_owned())
        }));

        let playlist_pin = sample_pin("VLPL1234", ItemKind::Playlist, "Late Night", "Playlist");
        let browse_same = Route::Browse {
            target: BrowseTarget {
                id: "VLPL1234".to_owned(),
                params: None,
                kind: None,
            },
        };
        assert!(is_pin_active(&browse_same, &playlist_pin));

        let browse_bare_pl = Route::Browse {
            target: BrowseTarget {
                id: "PL1234".to_owned(),
                params: None,
                kind: Some(ItemKind::Playlist),
            },
        };
        assert!(is_pin_active(&browse_bare_pl, &playlist_pin));

        let browse_different_params = Route::Browse {
            target: BrowseTarget {
                id: "VLPL1234".to_owned(),
                params: Some("other".to_owned()),
                kind: Some(ItemKind::Playlist),
            },
        };
        assert!(!is_pin_active(&browse_different_params, &playlist_pin));
        assert!(!is_pin_active(&Route::Home, &playlist_pin));
    }

    #[test]
    fn download_indicators_handle_counts_and_jobs() {
        let mut state = UiState::default();
        assert_eq!(active_download_count(&state), 0);
        assert_eq!(download_count_label(42), "42");
        assert_eq!(download_count_label(1500), "999+");

        state
            .downloads
            .jobs
            .push(sample_job("v1", DownloadJobStatus::Failed));
        assert_eq!(active_download_count(&state), 0);

        state
            .downloads
            .jobs
            .push(sample_job("v2", DownloadJobStatus::Queued));
        assert_eq!(active_download_count(&state), 1);

        state.downloads.paused = true;
        assert_eq!(active_download_count(&state), 0);

        state
            .downloads
            .jobs
            .push(sample_job("v3", DownloadJobStatus::Downloading));
        assert_eq!(active_download_count(&state), 1);
    }

    #[test]
    fn ellipsize_handles_ascii_and_unicode() {
        assert_eq!(ellipsize_for_width("Short", 120.0, 15.0), "Short");
        let clipped = ellipsize_for_width(
            "An extraordinarily long playlist name that should ellipsize cleanly",
            100.0,
            15.0,
        );
        assert!(clipped.ends_with('…'));

        let cjk = "東京ミッドナイトサウンドトラック完全版";
        let clipped_cjk = ellipsize_for_width(cjk, 90.0, 15.0);
        assert!(clipped_cjk.ends_with('…'));
    }

    #[test]
    fn sidebar_builds_across_modes_themes_and_auth_states() {
        for dark in [true, false] {
            for slim in [false, true] {
                for signed_in in [false, true] {
                    let mut state = UiState {
                        palette: Palette::build(Seed::DEFAULT, dark),
                        ..UiState::default()
                    };
                    state.config.appearance.sidebar_slim = slim;
                    state.account.signed_in = signed_in;
                    state
                        .downloads
                        .tracks
                        .insert("vid-1".to_owned(), sample_downloaded_track("vid-1"));
                    state
                        .downloads
                        .jobs
                        .push(sample_job("vid-2", DownloadJobStatus::Downloading));
                    state.pins = vec![
                        sample_pin("UC_ARTIST_1", ItemKind::Artist, "Daft Punk", "Artist"),
                        sample_pin(
                            "MPREb_ALBUM_1",
                            ItemKind::Album,
                            "Random Access Memories",
                            "Album · 2013",
                        ),
                        sample_pin("VLLM", ItemKind::Playlist, "Liked Music", "Playlist"),
                    ];
                    state.route = Route::Browse {
                        target: BrowseTarget {
                            id: "UC_ARTIST_1".to_owned(),
                            params: None,
                            kind: Some(ItemKind::Artist),
                        },
                    };

                    let _view: Element<'_, UiMessage> = sidebar(&state);
                }
            }
        }
    }
}

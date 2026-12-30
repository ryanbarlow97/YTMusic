//! Left navigation sidebar for `ytmusic-ui` matching `Sidebar.vue` across
//! expanded (`248px`..`420px`) and slim (`76px`) modes, with exact primary
//! navigation hierarchy, linear-calibrated neutral ink washes, pinned
//! collections (`40px` sleeves), hover-only collapse control, invisible-at-rest
//! scrolling, and strict `PlayerDock` bottom clearance.

use std::borrow::Cow;

use iced::alignment::{Horizontal, Vertical};
use iced::time::Duration;
use iced::widget::{
    Column, Row, Text, button, column, container, hover, opaque, row, rule, scrollable, space,
    stack, text, tooltip,
};
use iced::{
    Background, Border, Color, Element, Gradient, Length, Padding, Radians, Shadow, Theme, Vector,
    gradient,
};
use lucide_icons::iced as lc;
use ytmusic_core::{DownloadJobStatus, ItemKind, LibraryTab, PinnedItem, Route};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{FONT_MEDIUM, FONT_REGULAR, FONT_SEMIBOLD, Palette};
use crate::widgets::media::cover;

/// Fixed width in logical pixels of the collapsed/slim navigation rail.
pub const SIDEBAR_SLIM_WIDTH: f32 = 76.0;

const SIDEBAR_MIN_WIDTH: f32 = 248.0;
const SIDEBAR_MAX_WIDTH: f32 = 420.0;
const SIDEBAR_DEFAULT_WIDTH: f32 = 248.0;
const SIDEBAR_AUTO_SLIM_BREAKPOINT: f32 = 1080.0;
const SIDEBAR_SHORT_VIEWPORT_HEIGHT: f32 = 640.0;

const NAV_ITEM_HEIGHT: f32 = 42.0;
const NAV_ICON_SIZE: f32 = 22.0;
const ITEM_RADIUS: f32 = 11.0;
const SLIM_ITEM_WIDTH: f32 = 56.0;

const PIN_ROW_HEIGHT: f32 = 56.0;
const PIN_COVER_SIZE: f32 = 40.0;
const PIN_COVER_RADIUS: f32 = 8.0;

/// Exact bottom clearance matching `calc(var(--dock) + 30px)` (`80px + 32px`)
/// so sidebar content never collides underneath the detached floating `PlayerDock`.
const SIDEBAR_DOCK_CLEARANCE: f32 = 112.0;

/// Bottom offset of the `36px` circular collapse toggle (`calc(var(--dock) + 22px)`).
const FLOATING_COLLAPSE_BOTTOM: f32 = 102.0;

/// Bottom clearance reserved in manual slim mode so pinned tiles stay above
/// both `PlayerDock` and the always-visible slim expand button (`102 + 36 + 8`).
const SLIM_COLLAPSE_CLEARANCE: f32 = 146.0;

/// Extra bottom padding inside the expanded scrollable list so the final item
/// can scroll past the hover-revealed collapse button (`112 + 40 = 152 = dock + 72`).
const PIN_LIST_SCROLL_TAIL: f32 = 40.0;

const TOOLTIP_DELAY_MS: u64 = 260;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CollapseVisibility {
    /// Viewport `< 1080px`: auto-collapsed rail hides the manual toggle.
    Hidden,
    /// Expanded sidebar: hidden at rest, revealed when hovering the sidebar.
    OnHover,
    /// Manual slim rail (`>= 1080px`): always visible so users can expand back.
    Always,
}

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
    let collapse_vis = collapse_visibility(state);
    let bottom_clearance = resolved_bottom_clearance(collapse_vis);
    let short_viewport = is_short_viewport(state);

    let inner_body: Element<'a, UiMessage> = if short_viewport {
        let combined = column![
            primary_nav(state, slim, palette),
            pinned_section(state, slim, width, true, palette),
        ]
        .width(Length::Fill)
        .align_x(if slim {
            Horizontal::Center
        } else {
            Horizontal::Left
        })
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: PIN_LIST_SCROLL_TAIL,
            left: 0.0,
        });

        scrollable(combined)
            .direction(sidebar_scrollable_direction(slim))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(sidebar_scrollable_style(palette))
            .into()
    } else {
        column![
            primary_nav(state, slim, palette),
            pinned_section(state, slim, width, false, palette),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(if slim {
            Horizontal::Center
        } else {
            Horizontal::Left
        })
        .into()
    };

    // Reserve exact bottom clearance above PlayerDock so scrolled or overflow
    // items never render underneath the floating dock.
    let cleared_content: Element<'a, UiMessage> = container(inner_body)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: bottom_clearance,
            left: 0.0,
        })
        .into();

    let body: Element<'a, UiMessage> = match collapse_vis {
        CollapseVisibility::Hidden => cleared_content,
        CollapseVisibility::OnHover => {
            hover(cleared_content, floating_collapse_control(false, palette))
        }
        CollapseVisibility::Always => {
            stack![cleared_content, floating_collapse_control(true, palette),]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        }
    };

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
// Primary Navigation (Exact 8 Places from Sidebar.vue)
// ---------------------------------------------------------------------------

fn primary_nav<'a>(state: &'a UiState, slim: bool, palette: Palette) -> Element<'a, UiMessage> {
    let browsing = |id: &str| {
        matches!(
            &state.route,
            Route::Browse { target } if target.id == id
        )
    };

    let home_active = matches!(state.route, Route::Home);
    let explore_active = matches!(state.route, Route::Explore);
    let releases_active =
        matches!(state.route, Route::NewReleases) || browsing("FEmusic_new_releases");
    let charts_active = matches!(state.route, Route::Charts) || browsing("FEmusic_charts");
    let moods_active = matches!(state.route, Route::Moods) || browsing("FEmusic_moods_and_genres");
    let listening_active = matches!(state.route, Route::Listening);
    let library_active = is_library_route(&state.route);
    let downloads_active = is_downloads_route(&state.route);

    let dl_count = state.downloads.tracks.len();
    let active_jobs = active_download_count(state);

    let items: [NavItemSpec<'a>; 8] = [
        NavItemSpec {
            label: "Home",
            icon: nav_glyph(lc::icon_home(), NAV_ICON_SIZE),
            active: home_active,
            message: UiMessage::Navigate(Route::Home),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Explore",
            icon: nav_glyph(lc::icon_compass(), NAV_ICON_SIZE),
            active: explore_active,
            message: UiMessage::Navigate(Route::Explore),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "New releases",
            icon: nav_glyph(lc::icon_sparkle(), NAV_ICON_SIZE),
            active: releases_active,
            message: UiMessage::Navigate(Route::NewReleases),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Charts",
            icon: nav_glyph(lc::icon_trending_up(), NAV_ICON_SIZE),
            active: charts_active,
            message: UiMessage::Navigate(Route::Charts),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Moods and genres",
            icon: nav_glyph(lc::icon_drama(), NAV_ICON_SIZE),
            active: moods_active,
            message: UiMessage::Navigate(Route::Moods),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Your listening",
            icon: nav_glyph(lc::icon_bar_chart_2(), NAV_ICON_SIZE),
            active: listening_active,
            message: UiMessage::Navigate(Route::Listening),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Your library",
            icon: nav_glyph(lc::icon_library(), NAV_ICON_SIZE),
            active: library_active,
            message: UiMessage::Navigate(Route::Library {
                tab: LibraryTab::Playlists,
            }),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Downloads",
            icon: nav_glyph(lc::icon_download(), NAV_ICON_SIZE),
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
// Pinned Collections & Guest Sign-In Section
// ---------------------------------------------------------------------------

fn pinned_section<'a>(
    state: &'a UiState,
    slim: bool,
    sidebar_w: f32,
    embed_in_outer_scroll: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    if slim {
        return pinned_section_slim(state, embed_in_outer_scroll, palette);
    }

    // Signed-out guest with no pins: show only the clean invite card (matches Sidebar.vue).
    if !state.account.signed_in && state.pins.is_empty() {
        let invite: Element<'a, UiMessage> = container(signed_out_invite_box(palette))
            .width(Length::Fill)
            .padding(Padding {
                top: 8.0,
                right: 12.0,
                bottom: 8.0,
                left: 12.0,
            })
            .into();
        if embed_in_outer_scroll {
            return invite;
        }
        return scrollable(invite)
            .direction(sidebar_scrollable_direction(false))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(sidebar_scrollable_style(palette))
            .into();
    }

    // Expanded header aligned to Sidebar.vue's `.head` / `.pin-heading`:
    // 1px top hairline inset 10px, `"Pinned"` aligned at 22px (matching nav icons),
    // and borderless 32px `+` New playlist button when signed in.
    let header_title = text("Pinned")
        .size(12.5)
        .font(FONT_SEMIBOLD)
        .color(palette.ink3)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::None);

    let header: Element<'a, UiMessage> = if state.account.signed_in {
        let new_playlist_btn = with_tooltip(
            small_icon_button(
                nav_glyph(lc::icon_plus(), 16.0),
                palette,
                UiMessage::OpenCreatePlaylistModal,
            ),
            "New playlist",
            tooltip::Position::Top,
            palette,
        );

        container(
            Row::new()
                .align_y(Vertical::Center)
                .width(Length::Fill)
                .push(header_title)
                .push(space::horizontal())
                .push(new_playlist_btn),
        )
        .width(Length::Fill)
        .align_y(Vertical::Center)
        .padding(Padding {
            top: 8.0,
            right: 10.0,
            bottom: 6.0,
            left: 22.0,
        })
        .into()
    } else {
        container(header_title)
            .width(Length::Fill)
            .align_y(Vertical::Center)
            .padding(Padding {
                top: 12.0,
                right: 12.0,
                bottom: 6.0,
                left: 22.0,
            })
            .into()
    };

    let body_content: Element<'a, UiMessage> = if state.pins.is_empty() {
        container(
            text("Pin playlists, albums, or artists for quick access.")
                .size(13.5)
                .font(FONT_REGULAR)
                .line_height(1.4_f32)
                .color(palette.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .width(Length::Fill)
        .padding(Padding {
            top: 6.0,
            right: 14.0,
            bottom: 12.0,
            left: 22.0,
        })
        .into()
    } else {
        let mut list: Column<'a, UiMessage> = Column::with_capacity(state.pins.len() + 1)
            .spacing(0.0)
            .width(Length::Fill)
            .padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: if embed_in_outer_scroll {
                    8.0
                } else {
                    PIN_LIST_SCROLL_TAIL
                },
                left: 10.0,
            });

        for pin in &state.pins {
            let active = is_pin_active(&state.route, pin);
            let playing = is_pin_playing(state, pin);
            let downloaded = is_pin_downloaded(state, pin);
            // Horizontal budget for single-line ellipsized pin text:
            // sidebar_w - list pad (20) - row pad (16) - cover (40) - gap (12) - optional speaker (24)
            let trailing_reserve = if playing { 24.0 } else { 0.0 };
            let text_budget = (sidebar_w - 88.0 - trailing_reserve).max(56.0);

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

        if !state.account.signed_in {
            list = list.push(
                container(signed_out_invite_box(palette))
                    .width(Length::Fill)
                    .padding(Padding {
                        top: 8.0,
                        right: 2.0,
                        bottom: 8.0,
                        left: 2.0,
                    }),
            );
        }

        list.into()
    };

    if embed_in_outer_scroll {
        column![section_hairline(palette), header, body_content]
            .width(Length::Fill)
            .into()
    } else {
        let scroller = scrollable(body_content)
            .direction(sidebar_scrollable_direction(false))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(sidebar_scrollable_style(palette));

        column![section_hairline(palette), header, scroller]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

fn pinned_section_slim<'a>(
    state: &'a UiState,
    embed_in_outer_scroll: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let mut col: Column<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .align_x(Horizontal::Center);

    if !embed_in_outer_scroll {
        col = col.height(Length::Fill);
    }

    if state.account.signed_in || !state.pins.is_empty() {
        col = col.push(section_hairline(palette));
    }

    if state.account.signed_in {
        let new_playlist_btn = with_tooltip(
            small_icon_button(
                nav_glyph(lc::icon_plus(), 16.0),
                palette,
                UiMessage::OpenCreatePlaylistModal,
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
                    bottom: 8.0,
                    left: 0.0,
                }),
        );
    }

    if state.pins.is_empty() {
        if !embed_in_outer_scroll {
            col = col.push(space().height(Length::Fill));
        }
        return col.into();
    }

    let mut list: Column<'a, UiMessage> = Column::with_capacity(state.pins.len())
        .spacing(0.0)
        .width(Length::Fill)
        .align_x(Horizontal::Center)
        .padding(Padding {
            top: if state.account.signed_in { 0.0 } else { 8.0 },
            right: 0.0,
            bottom: 8.0,
            left: 0.0,
        });

    for pin in &state.pins {
        let active = is_pin_active(&state.route, pin);
        list = list.push(pinned_tile_slim(pin, active, &state.images, palette));
    }

    if embed_in_outer_scroll {
        col.push(list).into()
    } else {
        let scroller = scrollable(list)
            .direction(sidebar_scrollable_direction(true))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(sidebar_scrollable_style(palette));

        col.push(scroller).into()
    }
}

fn signed_out_invite_box<'a>(palette: Palette) -> Element<'a, UiMessage> {
    let prompt = text(
        "Sign in to see your playlists, albums and likes, and to have your history shape what gets recommended.",
    )
    .size(14.0)
    .font(FONT_REGULAR)
    .line_height(1.4_f32)
    .color(palette.ink2)
    .shaping(text::Shaping::Auto)
    .wrapping(text::Wrapping::WordOrGlyph);

    let sign_in_btn = button(
        container(
            text("Sign in")
                .size(14.0)
                .font(FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .center_y(Length::Fill),
    )
    .height(Length::Fixed(38.0))
    .padding(Padding::from([0.0_f32, 18.0_f32]))
    .on_press(UiMessage::OpenSignInModal)
    .style(primary_pill_style(palette));

    container(
        column![prompt, sign_in_btn]
            .spacing(16.0)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding(18.0)
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(hover_wash(palette))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 14.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn pin_artwork<'a>(
    pin: &'a PinnedItem,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, UiMessage> {
    if is_liked_pin(pin) {
        let stop_end = if palette.dark {
            mix_color(palette.accent, palette.glow[0], 0.45)
        } else {
            mix_color(palette.accent, Color::BLACK, 0.28)
        };
        let grad = gradient::Linear::new(Radians(140.0_f32.to_radians()))
            .add_stop(0.0, palette.accent)
            .add_stop(1.0, stop_end);

        return container(icons::heart(18.0, palette.on_accent))
            .center_x(Length::Fixed(PIN_COVER_SIZE))
            .center_y(Length::Fixed(PIN_COVER_SIZE))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Gradient(Gradient::Linear(grad))),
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
    let icon_reserve = 16.0 + if downloaded { 16.0 } else { 0.0 };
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
        .push(icons::pin(12.0, palette.accent));

    if downloaded {
        sub_row = sub_row.push(icons::circle_arrow_down(12.0, palette.accent));
    }

    sub_row = sub_row.push(
        container(
            text(subtitle_label)
                .size(13.0)
                .font(FONT_REGULAR)
                .line_height(1.2_f32)
                .color(palette.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true),
    );

    let labels = column![title_el, sub_row].spacing(2.0).width(Length::Fill);

    let mut row_content = row![artwork, labels]
        .spacing(12.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fill);

    if playing {
        row_content = row_content.push(
            container(icons::volume_high(16.0, palette.accent))
                .align_y(Vertical::Center)
                .padding(Padding {
                    top: 0.0,
                    right: 2.0,
                    bottom: 0.0,
                    left: 0.0,
                }),
        );
    }

    let row_btn = button(row_content)
        .width(Length::Fill)
        .height(Length::Fixed(PIN_ROW_HEIGHT))
        .padding(Padding {
            top: 8.0,
            right: 8.0,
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
        button(container(nav_glyph(lc::icon_x(), 13.0)).center(Length::Fill))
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

    let unpin_overlay = container(opaque(unpin_btn))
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
// Floating Collapse Toggle (Matches Sidebar.vue `.collapse`)
// ---------------------------------------------------------------------------

fn floating_collapse_control<'a>(slim: bool, palette: Palette) -> Element<'a, UiMessage> {
    let collapse_tip = if slim {
        "Show names"
    } else {
        "Show covers only"
    };

    let collapse_btn = with_tooltip(
        button(container(nav_glyph(lc::icon_panel_left(), 18.0)).center(Length::Fill))
            .width(Length::Fixed(36.0))
            .height(Length::Fixed(36.0))
            .padding(0.0)
            .on_press(UiMessage::ToggleSidebarSlim)
            .style(floating_collapse_style(palette))
            .into(),
        collapse_tip,
        if slim {
            tooltip::Position::Right
        } else {
            tooltip::Position::Top
        },
        palette,
    );

    container(opaque(collapse_btn))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(if slim {
            Horizontal::Center
        } else {
            Horizontal::Right
        })
        .align_y(Vertical::Bottom)
        .padding(Padding {
            top: 0.0,
            right: if slim { 0.0 } else { 12.0 },
            bottom: FLOATING_COLLAPSE_BOTTOM,
            left: 0.0,
        })
        .into()
}

// ---------------------------------------------------------------------------
// Navigation Item & Download Badge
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

fn nav_glyph<'a>(icon: Text<'a, Theme>, size: f32) -> Element<'a, UiMessage> {
    icon.size(size).into()
}

fn nav_item<'a>(spec: NavItemSpec<'a>, slim: bool, palette: Palette) -> Element<'a, UiMessage> {
    if slim {
        let btn = button(container(spec.icon).center(Length::Fill))
            .width(Length::Fixed(SLIM_ITEM_WIDTH))
            .height(Length::Fixed(NAV_ITEM_HEIGHT))
            .padding(0.0)
            .on_press(spec.message)
            .style(nav_pill_style(palette, spec.active));

        let tip_label = spec.tooltip_override.unwrap_or(Cow::Borrowed(spec.label));
        return with_tooltip(btn.into(), tip_label, tooltip::Position::Right, palette);
    }

    let icon_slot = container(spec.icon)
        .center_x(Length::Fixed(NAV_ICON_SIZE))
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
        (badge_wash(palette), palette.ink2)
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

// ---------------------------------------------------------------------------
// Dividers, Scrollbars, Tooltips & Linear-Calibrated Styles
// ---------------------------------------------------------------------------

/// Neutral hover wash matching Electron's `--hover` (`9%` sRGB ink) after
/// accounting for wgpu's linear-light alpha compositing on sRGB surfaces.
fn hover_wash(palette: Palette) -> Color {
    palette
        .ink
        .scale_alpha(if palette.dark { 0.015 } else { 0.06 })
}

/// Neutral active/press wash matching Electron's `--press` (`15%` sRGB ink)
/// after accounting for wgpu's linear-light alpha compositing on sRGB surfaces.
fn press_wash(palette: Palette) -> Color {
    palette
        .ink
        .scale_alpha(if palette.dark { 0.030 } else { 0.10 })
}

/// Slightly stronger pressed feedback on an already-active row.
fn active_press_wash(palette: Palette) -> Color {
    palette
        .ink
        .scale_alpha(if palette.dark { 0.044 } else { 0.14 })
}

/// Neutral badge wash matching `color-mix(in oklab, var(--ink) 10%, transparent)`.
fn badge_wash(palette: Palette) -> Color {
    palette
        .ink
        .scale_alpha(if palette.dark { 0.020 } else { 0.12 })
}

/// Subtle 1px divider wash matching `color-mix(in oklab, var(--ink) 9%, transparent)`.
fn hairline_color(palette: Palette) -> Color {
    palette
        .ink
        .scale_alpha(if palette.dark { 0.018 } else { 0.10 })
}

fn mix_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::from_rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn section_hairline<'a>(palette: Palette) -> Element<'a, UiMessage> {
    container(
        rule::horizontal(1.0).style(move |_theme: &Theme| rule::Style {
            color: hairline_color(palette),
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

fn sidebar_scrollable_direction(slim: bool) -> scrollable::Direction {
    if slim {
        scrollable::Direction::Vertical(scrollable::Scrollbar::hidden())
    } else {
        scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(6.0)
                .scroller_width(6.0)
                .margin(3.0),
        )
    }
}

/// Zero-clutter scrollbar matching `tokens.css` & `Sidebar.vue`: completely
/// invisible at rest (`Status::Active`), gently revealed on container hover,
/// and deepened while hovering or dragging the thumb.
fn sidebar_scrollable_style(
    palette: Palette,
) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    let hover_container_thumb = palette
        .ink
        .scale_alpha(if palette.dark { 0.05 } else { 0.22 });
    let hover_thumb = palette
        .ink
        .scale_alpha(if palette.dark { 0.12 } else { 0.38 });
    let drag_thumb = palette
        .ink
        .scale_alpha(if palette.dark { 0.20 } else { 0.52 });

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
                radius: 6.0.into(),
            },
        },
    };

    let auto_scroll = scrollable::AutoScroll {
        background: Background::Color(palette.glass),
        border: Border {
            color: palette.border_strong,
            width: 1.0,
            radius: 999.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.45 } else { 0.16 }),
            offset: Vector::ZERO,
            blur_radius: 12.0,
        },
        icon: palette.ink2,
    };

    move |_theme, status| {
        let (v_rail, h_rail) = match status {
            scrollable::Status::Active {
                is_horizontal_scrollbar_disabled,
                is_vertical_scrollbar_disabled,
            } => (
                make_rail(Color::TRANSPARENT, is_vertical_scrollbar_disabled),
                make_rail(Color::TRANSPARENT, is_horizontal_scrollbar_disabled),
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
                        hover_container_thumb
                    },
                    is_vertical_scrollbar_disabled,
                ),
                make_rail(
                    if is_horizontal_scrollbar_hovered {
                        hover_thumb
                    } else {
                        hover_container_thumb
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
                        hover_container_thumb
                    },
                    is_vertical_scrollbar_disabled,
                ),
                make_rail(
                    if is_horizontal_scrollbar_dragged {
                        drag_thumb
                    } else {
                        hover_container_thumb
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
}

fn small_icon_button<'a>(
    icon: Element<'a, UiMessage>,
    palette: Palette,
    on_press: UiMessage,
) -> Element<'a, UiMessage> {
    button(container(icon).center(Length::Fill))
        .width(Length::Fixed(32.0))
        .height(Length::Fixed(32.0))
        .padding(0.0)
        .on_press(on_press)
        .style(move |_theme: &Theme, status| {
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
                    background: Some(Background::Color(hover_wash(palette))),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(press_wash(palette))),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: None,
                    text_color: palette.ink2.scale_alpha(0.32),
                    border,
                    ..button::Style::default()
                },
            }
        })
        .into()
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
                    background: Some(Background::Color(press_wash(palette))),
                    text_color: nav_icon_color(true, palette),
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(active_press_wash(palette))),
                    text_color: nav_icon_color(true, palette),
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(hover_wash(palette))),
                    text_color: palette.ink3,
                    border,
                    ..button::Style::default()
                },
            }
        } else {
            match status {
                button::Status::Active => button::Style {
                    background: None,
                    text_color: nav_icon_color(false, palette),
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(hover_wash(palette))),
                    text_color: nav_icon_color(true, palette),
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(press_wash(palette))),
                    text_color: nav_icon_color(true, palette),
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
                    background: Some(Background::Color(press_wash(palette))),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(active_press_wash(palette))),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(hover_wash(palette))),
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
                    background: Some(Background::Color(hover_wash(palette))),
                    text_color: palette.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(press_wash(palette))),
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

fn floating_collapse_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.28 } else { 0.10 }),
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
    let hover_bg = mix_color(palette.ink, palette.well, 0.14);
    let press_bg = mix_color(palette.ink, palette.well, 0.22);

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
                background: Some(Background::Color(palette.raise.scale_alpha(0.92))),
                text_color: palette.ink2,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(palette.raise2)),
                text_color: palette.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(palette.raise)),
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

fn is_short_viewport(state: &UiState) -> bool {
    state.viewport_h.is_finite()
        && state.viewport_h > 0.0
        && state.viewport_h <= SIDEBAR_SHORT_VIEWPORT_HEIGHT
}

fn collapse_visibility(state: &UiState) -> CollapseVisibility {
    if state.viewport_w < SIDEBAR_AUTO_SLIM_BREAKPOINT {
        CollapseVisibility::Hidden
    } else if state.config.appearance.sidebar_slim {
        CollapseVisibility::Always
    } else {
        CollapseVisibility::OnHover
    }
}

fn resolved_bottom_clearance(collapse_vis: CollapseVisibility) -> f32 {
    match collapse_vis {
        CollapseVisibility::Always => SLIM_COLLAPSE_CLEARANCE,
        CollapseVisibility::OnHover | CollapseVisibility::Hidden => SIDEBAR_DOCK_CLEARANCE,
    }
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

fn is_liked_pin(pin: &PinnedItem) -> bool {
    pin.browse.id == "VLLM" || pin.id == "VLLM"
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
        for dark in [true, false] {
            let palette = Palette::build(Seed::DEFAULT, dark);
            let theme = palette.iced_theme();

            let active_style = nav_pill_style(palette, true)(&theme, button::Status::Active);
            assert_eq!(active_style.border.width, 0.0);
            assert_eq!(
                active_style.background,
                Some(Background::Color(press_wash(palette)))
            );
            assert_eq!(active_style.text_color, palette.ink);
            assert_eq!(nav_icon_color(true, palette), palette.ink);

            let hover_style = nav_pill_style(palette, false)(&theme, button::Status::Hovered);
            assert_eq!(hover_style.border.width, 0.0);
            assert_eq!(
                hover_style.background,
                Some(Background::Color(hover_wash(palette)))
            );
            assert_eq!(hover_style.text_color, palette.ink);
        }

        // Verify dark-mode linear-blending calibration keeps active/hover pills subtle.
        let dark = Palette::build(Seed::DEFAULT, true);
        assert!(press_wash(dark).a <= 0.04);
        assert!(hover_wash(dark).a < press_wash(dark).a);
    }

    #[test]
    fn collapse_visibility_and_dock_clearance_match_sidebar_vue() {
        let mut state = UiState {
            viewport_w: 1380.0,
            viewport_h: 880.0,
            ..UiState::default()
        };
        state.config.appearance.sidebar_slim = false;
        assert_eq!(collapse_visibility(&state), CollapseVisibility::OnHover);
        assert_eq!(
            resolved_bottom_clearance(collapse_visibility(&state)),
            SIDEBAR_DOCK_CLEARANCE
        );

        state.config.appearance.sidebar_slim = true;
        assert_eq!(collapse_visibility(&state), CollapseVisibility::Always);
        assert_eq!(
            resolved_bottom_clearance(collapse_visibility(&state)),
            SLIM_COLLAPSE_CLEARANCE
        );

        state.viewport_w = 1000.0;
        assert_eq!(collapse_visibility(&state), CollapseVisibility::Hidden);
        assert_eq!(
            resolved_bottom_clearance(collapse_visibility(&state)),
            SIDEBAR_DOCK_CLEARANCE
        );
    }

    #[test]
    fn sidebar_scrollbar_is_invisible_at_rest_and_visible_on_hover() {
        let palette = Palette::build(Seed::DEFAULT, true);
        let theme = palette.iced_theme();
        let style_fn = sidebar_scrollable_style(palette);

        let rest = style_fn(
            &theme,
            scrollable::Status::Active {
                is_horizontal_scrollbar_disabled: true,
                is_vertical_scrollbar_disabled: false,
            },
        );
        assert_eq!(rest.vertical_rail.background, None);
        assert_eq!(
            rest.vertical_rail.scroller.background,
            Background::Color(Color::TRANSPARENT)
        );

        let hovered_container = style_fn(
            &theme,
            scrollable::Status::Hovered {
                is_horizontal_scrollbar_hovered: false,
                is_vertical_scrollbar_hovered: false,
                is_horizontal_scrollbar_disabled: true,
                is_vertical_scrollbar_disabled: false,
            },
        );
        let hovered_thumb = style_fn(
            &theme,
            scrollable::Status::Hovered {
                is_horizontal_scrollbar_hovered: false,
                is_vertical_scrollbar_hovered: true,
                is_horizontal_scrollbar_disabled: true,
                is_vertical_scrollbar_disabled: false,
            },
        );
        match (
            hovered_container.vertical_rail.scroller.background,
            hovered_thumb.vertical_rail.scroller.background,
        ) {
            (Background::Color(c_rest), Background::Color(c_thumb)) => {
                assert!(c_rest.a > 0.0);
                assert!(c_thumb.a > c_rest.a);
            }
            _ => panic!("expected solid scrollbar thumb colors"),
        }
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

    #[test]
    fn sidebar_builds_across_short_viewport_and_auto_slim() {
        for (vw, vh) in [(1380.0, 580.0), (960.0, 880.0), (960.0, 580.0)] {
            for signed_in in [false, true] {
                for with_pins in [false, true] {
                    let mut state = UiState {
                        viewport_w: vw,
                        viewport_h: vh,
                        ..UiState::default()
                    };
                    state.account.signed_in = signed_in;
                    if with_pins {
                        state.pins.push(sample_pin(
                            "VLPL_1",
                            ItemKind::Playlist,
                            "Focus Mix",
                            "Playlist",
                        ));
                    }
                    let _view: Element<'_, UiMessage> = sidebar(&state);
                }
            }
        }
    }
}

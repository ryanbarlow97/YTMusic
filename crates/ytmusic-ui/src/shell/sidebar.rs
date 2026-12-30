//! Left navigation sidebar for `ytmusic-ui` with expanded and slim collapsible
//! modes, live download status indicators, and a persistent scrollable pinned
//! collections list.

use std::borrow::Cow;

use iced::alignment::{Horizontal, Vertical};
use iced::time::Duration;
use iced::widget::{
    Column, Row, button, column, container, hover, row, rule, scrollable, space, stack, text,
    tooltip,
};
use iced::{
    Background, Border, Color, Element, Font, Length, Padding, Shadow, Theme, Vector, font,
};
use ytmusic_core::{DownloadJobStatus, ItemKind, LibraryTab, PinnedItem, Route, SettingsTab};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::widgets::controls::icon_button;
use crate::widgets::media::cover;

/// Fixed width in logical pixels of the collapsed/slim navigation rail.
pub const SIDEBAR_SLIM_WIDTH: f32 = 68.0;

const SIDEBAR_MIN_WIDTH: f32 = 210.0;
const SIDEBAR_MAX_WIDTH: f32 = 320.0;
const SIDEBAR_DEFAULT_WIDTH: f32 = 248.0;
const SIDEBAR_AUTO_SLIM_BREAKPOINT: f32 = 960.0;

const NAV_ITEM_HEIGHT: f32 = 36.0;
const NAV_ICON_SIZE: f32 = 18.0;
const SLIM_ITEM_WIDTH: f32 = 44.0;
const PIN_COVER_SIZE: f32 = 32.0;
const PIN_ROW_HEIGHT: f32 = 46.0;
const TOOLTIP_DELAY_MS: u64 = 260;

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

/// Renders the left navigation sidebar in either expanded or slim rail mode.
///
/// Automatically collapses to [`SIDEBAR_SLIM_WIDTH`] when
/// `state.config.appearance.sidebar_slim` is enabled or `state.viewport_w < 960.0`;
/// otherwise respects `state.config.appearance.sidebar_width.clamp(210.0, 320.0)`.
pub fn sidebar<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let palette = state.palette;
    let slim = is_slim_mode(state);
    let width = resolved_width(state, slim);

    let horizontal_pad = if slim { 8.0 } else { 10.0 };

    let content = column![
        brand_header(slim, palette),
        primary_nav(state, slim, palette),
        horizontal_divider(slim, palette),
        your_music_nav(state, slim, palette),
        pinned_section(state, slim, width, palette),
        footer_section(state, slim, palette),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(if slim {
        Horizontal::Center
    } else {
        Horizontal::Left
    })
    .padding(Padding {
        top: 12.0,
        right: horizontal_pad,
        bottom: 10.0,
        left: horizontal_pad,
    });

    let layout = row![content, right_hairline(palette)]
        .width(Length::Fill)
        .height(Length::Fill);

    container(layout)
        .width(Length::Fixed(width))
        .height(Length::Fill)
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(palette.ink),
            background: Some(Background::Color(palette.glass)),
            ..container::Style::default()
        })
        .into()
}

// ---------------------------------------------------------------------------
// Sections
// ---------------------------------------------------------------------------

fn brand_header<'a>(slim: bool, palette: Palette) -> Element<'a, UiMessage> {
    let toggle_tip = if slim {
        "Expand sidebar"
    } else {
        "Collapse sidebar"
    };
    let toggle_btn = with_tooltip(
        icon_button(
            icons::panel_left(16.0, palette.ink2).into(),
            32.0,
            false,
            palette,
            Some(UiMessage::ToggleSidebarSlim),
        ),
        toggle_tip,
        if slim {
            tooltip::Position::Right
        } else {
            tooltip::Position::Bottom
        },
        palette,
    );

    if slim {
        let brand_btn = button(brand_disc(30.0, palette))
            .padding(2.0)
            .on_press(UiMessage::Navigate(Route::Home))
            .style(brand_button_style(palette));

        let brand_with_tip = with_tooltip(
            brand_btn.into(),
            "YTMusic",
            tooltip::Position::Right,
            palette,
        );

        container(
            column![brand_with_tip, toggle_btn]
                .spacing(6.0)
                .align_x(Horizontal::Center)
                .width(Length::Fill),
        )
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 10.0,
            left: 0.0,
        })
        .width(Length::Fill)
        .into()
    } else {
        let brand_content = row![
            brand_disc(28.0, palette),
            text("YTMusic")
                .size(16.5)
                .font(FONT_BOLD)
                .color(palette.ink)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(10.0)
        .align_y(Vertical::Center);

        let brand_btn = button(brand_content)
            .padding(Padding::from([4.0_f32, 6.0_f32]))
            .on_press(UiMessage::Navigate(Route::Home))
            .style(brand_button_style(palette));

        let header_row = row![brand_btn, space::horizontal(), toggle_btn]
            .spacing(6.0)
            .align_y(Vertical::Center)
            .width(Length::Fill);

        container(header_row)
            .width(Length::Fill)
            .padding(Padding {
                top: 0.0,
                right: 2.0,
                bottom: 10.0,
                left: 2.0,
            })
            .into()
    }
}

fn brand_disc<'a>(diameter: f32, palette: Palette) -> Element<'a, UiMessage> {
    let glyph_size = (diameter * 0.44).round().max(11.0);
    let rim = palette.on_accent.scale_alpha(0.16);
    let shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if palette.dark { 0.30 } else { 0.16 }),
        offset: Vector::new(0.0, 2.0),
        blur_radius: 8.0,
    };

    container(icons::play_optical(glyph_size, palette.on_accent))
        .center_x(Length::Fixed(diameter))
        .center_y(Length::Fixed(diameter))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(palette.accent)),
            border: Border {
                color: rim,
                width: 1.0,
                radius: 999.0.into(),
            },
            shadow,
            ..container::Style::default()
        })
        .into()
}

fn primary_nav<'a>(state: &'a UiState, slim: bool, palette: Palette) -> Element<'a, UiMessage> {
    let home_active = matches!(state.route, Route::Home);
    let explore_active = matches!(state.route, Route::Explore);
    let releases_active = matches!(state.route, Route::NewReleases);
    let charts_active = matches!(state.route, Route::Charts);
    let moods_active = matches!(state.route, Route::Moods);

    let items: [NavItemSpec<'a>; 5] = [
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
            label: "New Releases",
            icon: icons::disc(NAV_ICON_SIZE, nav_icon_color(releases_active, palette)).into(),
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
            label: "Moods",
            icon: icons::sparkles(NAV_ICON_SIZE, nav_icon_color(moods_active, palette)).into(),
            active: moods_active,
            message: UiMessage::Navigate(Route::Moods),
            badge: NavBadge::None,
            tooltip_override: None,
        },
    ];

    let mut group: Column<'a, UiMessage> = Column::with_capacity(items.len())
        .spacing(2.0)
        .width(Length::Fill)
        .align_x(if slim {
            Horizontal::Center
        } else {
            Horizontal::Left
        });

    for spec in items {
        group = group.push(nav_item(spec, slim, palette));
    }

    group.into()
}

fn your_music_nav<'a>(state: &'a UiState, slim: bool, palette: Palette) -> Element<'a, UiMessage> {
    let library_active = is_library_route(&state.route);
    let listening_active = matches!(state.route, Route::Listening);
    let downloads_active = is_downloads_route(&state.route);
    let history_active = matches!(state.route, Route::History);

    let dl_count = state.downloads.tracks.len();
    let dl_active = has_active_download(state);

    let items: [NavItemSpec<'a>; 4] = [
        NavItemSpec {
            label: "Library",
            icon: icons::library(NAV_ICON_SIZE, nav_icon_color(library_active, palette)).into(),
            active: library_active,
            message: UiMessage::Navigate(Route::Library {
                tab: LibraryTab::Playlists,
            }),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        NavItemSpec {
            label: "Listening",
            icon: icons::chart(NAV_ICON_SIZE, nav_icon_color(listening_active, palette)).into(),
            active: listening_active,
            message: UiMessage::Navigate(Route::Listening),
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
                count: dl_count,
                active_download: dl_active,
            },
            tooltip_override: Some(downloads_slim_tooltip(dl_count, dl_active)),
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

    let mut group: Column<'a, UiMessage> = Column::with_capacity(items.len() + 1)
        .spacing(2.0)
        .width(Length::Fill)
        .align_x(if slim {
            Horizontal::Center
        } else {
            Horizontal::Left
        });

    if !slim {
        group = group.push(
            container(
                text("YOUR MUSIC")
                    .size(10.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.ink3)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .padding(Padding {
                top: 2.0,
                right: 10.0,
                bottom: 4.0,
                left: 10.0,
            }),
        );
    }

    for spec in items {
        group = group.push(nav_item(spec, slim, palette));
    }

    group.into()
}

fn pinned_section<'a>(
    state: &'a UiState,
    slim: bool,
    sidebar_w: f32,
    palette: Palette,
) -> Element<'a, UiMessage> {
    if slim {
        if state.pins.is_empty() {
            return space().height(Length::Fill).into();
        }

        let mut list: Column<'a, UiMessage> = Column::with_capacity(state.pins.len())
            .spacing(4.0)
            .width(Length::Fill)
            .align_x(Horizontal::Center)
            .padding(Padding {
                top: 2.0,
                right: 0.0,
                bottom: 4.0,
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

        return column![horizontal_divider(true, palette), scroller]
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .into();
    }

    // Expanded mode: identical structure whether signed in or signed out.
    // The `+` New Playlist trigger appears only when signed in and expanded.
    let mut header_row: Row<'a, UiMessage> = Row::new()
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .push(
            text("Pinned")
                .size(11.5)
                .font(FONT_SEMIBOLD)
                .color(palette.ink3)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .push(space::horizontal());

    if state.account.signed_in {
        let new_playlist_btn = with_tooltip(
            icon_button(
                icons::plus(15.0, palette.ink2).into(),
                26.0,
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
        .height(Length::Fixed(28.0))
        .align_y(Vertical::Center)
        .padding(Padding {
            top: 0.0,
            right: 4.0,
            bottom: 2.0,
            left: 10.0,
        });

    let body: Element<'a, UiMessage> = if state.pins.is_empty() {
        container(
            text("Pin playlists, albums, or artists for quick access.")
                .size(12.0)
                .line_height(1.4_f32)
                .color(palette.ink3)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 6.0,
            right: 10.0,
            bottom: 6.0,
            left: 10.0,
        })
        .into()
    } else {
        // Available horizontal pixels for ellipsized text inside a pin row:
        // sidebar_w - outer pad (20) - hairline (1) - row pad (8+32) - cover (32) - gap (10) - scrollbar room (8)
        let text_budget = (sidebar_w - 111.0).max(56.0);

        let mut list: Column<'a, UiMessage> = Column::with_capacity(state.pins.len())
            .spacing(2.0)
            .width(Length::Fill)
            .padding(Padding {
                top: 2.0,
                right: 2.0,
                bottom: 4.0,
                left: 0.0,
            });

        for pin in &state.pins {
            let active = is_pin_active(&state.route, pin);
            list = list.push(pinned_row_expanded(
                pin,
                active,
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

    column![horizontal_divider(false, palette), header, body]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn pinned_row_expanded<'a>(
    pin: &'a PinnedItem,
    active: bool,
    text_budget: f32,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let artwork = cover(
        pin.thumb.as_deref(),
        PIN_COVER_SIZE,
        6.0,
        pin.kind == ItemKind::Artist,
        images,
        palette,
    );

    let title_label = ellipsize_for_width(pin_title(pin), text_budget, 13.0);
    let subtitle_label = ellipsize_for_width(pin_subtitle(pin), text_budget, 11.5);

    let title_el = container(
        text(title_label)
            .size(13.0)
            .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
            .line_height(1.2_f32)
            .color(palette.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true);

    let subtitle_el = container(
        text(subtitle_label)
            .size(11.5)
            .line_height(1.2_f32)
            .color(if active { palette.ink2 } else { palette.ink3 })
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true);

    let labels = column![title_el, subtitle_el]
        .spacing(2.0)
        .width(Length::Fill);

    let row_content = row![artwork, labels]
        .spacing(10.0)
        .align_y(Vertical::Center)
        .width(Length::Fill);

    let row_btn = button(row_content)
        .width(Length::Fill)
        .height(Length::Fixed(PIN_ROW_HEIGHT))
        .padding(Padding {
            top: 6.0,
            right: 32.0,
            bottom: 6.0,
            left: 8.0,
        })
        .clip(true)
        .on_press(UiMessage::OpenBrowse(pin.browse.clone()))
        .style(pin_expanded_style(palette, active));

    let remove_id = if !pin.id.is_empty() {
        pin.id.clone()
    } else {
        pin.browse.id.clone()
    };

    let unpin_btn = with_tooltip(
        button(container(icons::close(12.0, palette.ink2)).center(Length::Fill))
            .width(Length::Fixed(24.0))
            .height(Length::Fixed(24.0))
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
    let artwork = cover(
        pin.thumb.as_deref(),
        PIN_COVER_SIZE,
        6.0,
        pin.kind == ItemKind::Artist,
        images,
        palette,
    );

    let tile = button(container(artwork).center(Length::Fill))
        .width(Length::Fixed(SLIM_ITEM_WIDTH))
        .height(Length::Fixed(SLIM_ITEM_WIDTH))
        .padding(0.0)
        .on_press(UiMessage::OpenBrowse(pin.browse.clone()))
        .style(pin_slim_style(palette, active));

    with_tooltip(
        tile.into(),
        pin_tooltip_label(pin),
        tooltip::Position::Right,
        palette,
    )
}

fn footer_section<'a>(state: &'a UiState, slim: bool, palette: Palette) -> Element<'a, UiMessage> {
    let settings_active = is_settings_route(&state.route);
    let settings_btn = nav_item(
        NavItemSpec {
            label: "Settings",
            icon: icons::settings(NAV_ICON_SIZE, nav_icon_color(settings_active, palette)).into(),
            active: settings_active,
            message: UiMessage::Navigate(Route::Settings {
                tab: SettingsTab::General,
            }),
            badge: NavBadge::None,
            tooltip_override: None,
        },
        slim,
        palette,
    );

    let shortcuts_color = if state.shortcut_sheet_open {
        palette.accent
    } else {
        palette.ink2
    };
    let shortcuts_btn = with_tooltip(
        icon_button(
            icons::keyboard(16.0, shortcuts_color).into(),
            if slim { 36.0 } else { NAV_ITEM_HEIGHT },
            state.shortcut_sheet_open,
            palette,
            Some(UiMessage::ToggleShortcutSheet),
        ),
        "Keyboard shortcuts",
        if slim {
            tooltip::Position::Right
        } else {
            tooltip::Position::Top
        },
        palette,
    );

    let controls: Element<'a, UiMessage> = if slim {
        column![settings_btn, shortcuts_btn]
            .spacing(4.0)
            .align_x(Horizontal::Center)
            .width(Length::Fill)
            .into()
    } else {
        row![settings_btn, shortcuts_btn]
            .spacing(6.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .into()
    };

    column![horizontal_divider(slim, palette), controls]
        .width(Length::Fill)
        .align_x(if slim {
            Horizontal::Center
        } else {
            Horizontal::Left
        })
        .into()
}

// ---------------------------------------------------------------------------
// Navigation Item & Badges
// ---------------------------------------------------------------------------

enum NavBadge {
    None,
    Downloads { count: usize, active_download: bool },
}

struct NavItemSpec<'a> {
    label: &'a str,
    icon: Element<'a, UiMessage>,
    active: bool,
    message: UiMessage,
    badge: NavBadge,
    tooltip_override: Option<Cow<'a, str>>,
}

fn nav_item<'a>(
    spec: NavItemSpec<'a>,
    slim: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    if slim {
        let icon_layer = container(spec.icon).center(Length::Fill);

        let slim_content: Element<'a, UiMessage> = match spec.badge {
            NavBadge::Downloads {
                count,
                active_download,
            } if active_download || count > 0 => stack![
                icon_layer,
                container(download_slim_dot(active_download, palette))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Right)
                    .align_y(Vertical::Top)
                    .padding(Padding {
                        top: 6.0,
                        right: 8.0,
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

        let tip_label = spec
            .tooltip_override
            .unwrap_or(Cow::Borrowed(spec.label));

        return with_tooltip(btn.into(), tip_label, tooltip::Position::Right, palette);
    }

    let icon_slot = container(spec.icon)
        .center_x(Length::Fixed(22.0))
        .center_y(Length::Fill);

    let label_el = container(
        text(spec.label)
            .size(13.5)
            .font(if spec.active {
                FONT_SEMIBOLD
            } else {
                FONT_MEDIUM
            })
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .align_y(Vertical::Center)
    .clip(true);

    let mut content: Row<'a, UiMessage> = Row::new()
        .spacing(10.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fill)
        .push(icon_slot)
        .push(label_el);

    if let NavBadge::Downloads {
        count,
        active_download,
    } = spec.badge
        && (active_download || count > 0)
    {
        content = content.push(download_expanded_badge(
            count,
            active_download,
            spec.active,
            palette,
        ));
    }

    button(content)
        .width(Length::Fill)
        .height(Length::Fixed(NAV_ITEM_HEIGHT))
        .padding(Padding {
            top: 0.0,
            right: 10.0,
            bottom: 0.0,
            left: 10.0,
        })
        .clip(true)
        .on_press(spec.message)
        .style(nav_pill_style(palette, spec.active))
        .into()
}

fn download_expanded_badge<'a>(
    count: usize,
    active_download: bool,
    row_active: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let mut badge_row: Row<'a, UiMessage> = Row::new()
        .spacing(5.0)
        .align_y(Vertical::Center);

    if active_download {
        badge_row = badge_row.push(active_download_dot(palette));
    }

    if count > 0 {
        let count_pill = container(
            text(download_count_label(count))
                .size(11.0)
                .font(FONT_SEMIBOLD)
                .color(if row_active {
                    palette.ink
                } else {
                    palette.ink2
                })
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .padding(Padding::from([2.0_f32, 6.0_f32]))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(if row_active {
                palette.surface
            } else {
                palette.raise
            })),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: 999.0.into(),
            },
            ..container::Style::default()
        });

        badge_row = badge_row.push(count_pill);
    }

    badge_row.into()
}

fn download_slim_dot<'a>(active_download: bool, palette: Palette) -> Element<'a, UiMessage> {
    if active_download {
        active_download_dot(palette)
    } else {
        container(space())
            .width(Length::Fixed(6.0))
            .height(Length::Fixed(6.0))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.ink2)),
                border: Border {
                    color: palette.glass,
                    width: 1.0,
                    radius: 999.0.into(),
                },
                ..container::Style::default()
            })
            .into()
    }
}

fn active_download_dot<'a>(palette: Palette) -> Element<'a, UiMessage> {
    let inner_dot = container(space())
        .width(Length::Fixed(6.0))
        .height(Length::Fixed(6.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(palette.accent)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 999.0.into(),
            },
            ..container::Style::default()
        });

    container(inner_dot)
        .center_x(Length::Fixed(11.0))
        .center_y(Length::Fixed(11.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(palette.accent.scale_alpha(0.24))),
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

fn horizontal_divider<'a>(slim: bool, palette: Palette) -> Element<'a, UiMessage> {
    let pad_x = if slim { 10.0 } else { 8.0 };

    container(rule::horizontal(1.0).style(move |_theme: &Theme| rule::Style {
        color: palette.border,
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    }))
    .width(Length::Fill)
    .padding(Padding::from([6.0_f32, pad_x]))
    .into()
}

fn right_hairline<'a>(palette: Palette) -> Element<'a, UiMessage> {
    rule::vertical(1.0)
        .style(move |_theme: &Theme| rule::Style {
            color: palette.border,
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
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
    if active { palette.accent } else { palette.ink2 }
}

fn brand_button_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: palette.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(palette.raise.scale_alpha(0.65))),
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
                text_color: palette.ink3,
                border,
                ..button::Style::default()
            },
        }
    }
}

fn nav_pill_style(
    palette: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let radius = 10.0.into();

        if active {
            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(palette.raise2)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.border,
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.raise2)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.border_strong,
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.raise)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.border,
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(palette.raise2.scale_alpha(0.50))),
                    text_color: palette.ink3,
                    border: Border {
                        color: palette.border.scale_alpha(0.50),
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
            }
        } else {
            let transparent_border = Border {
                color: Color::TRANSPARENT,
                width: 1.0,
                radius,
            };

            match status {
                button::Status::Active => button::Style {
                    background: None,
                    text_color: palette.ink2,
                    border: transparent_border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.raise)),
                    text_color: palette.ink,
                    border: transparent_border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.raise2.scale_alpha(0.82))),
                    text_color: palette.ink,
                    border: transparent_border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: None,
                    text_color: palette.ink3.scale_alpha(0.50),
                    border: transparent_border,
                    ..button::Style::default()
                },
            }
        }
    }
}

fn pin_expanded_style(
    palette: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let radius = 10.0.into();

        if active {
            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(palette.raise2)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.accent.scale_alpha(0.45),
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.raise2)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.accent.scale_alpha(0.65),
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.raise)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.accent.scale_alpha(0.45),
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(palette.raise2.scale_alpha(0.50))),
                    text_color: palette.ink3,
                    border: Border {
                        color: palette.border.scale_alpha(0.50),
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                },
            }
        } else {
            let transparent_border = Border {
                color: Color::TRANSPARENT,
                width: 1.0,
                radius,
            };

            match status {
                button::Status::Active => button::Style {
                    background: None,
                    text_color: palette.ink,
                    border: transparent_border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.raise)),
                    text_color: palette.ink,
                    border: transparent_border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.raise2.scale_alpha(0.82))),
                    text_color: palette.ink,
                    border: transparent_border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: None,
                    text_color: palette.ink3.scale_alpha(0.50),
                    border: transparent_border,
                    ..button::Style::default()
                },
            }
        }
    }
}

fn pin_slim_style(
    palette: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let radius = 10.0.into();

        if active {
            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(palette.raise2)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.accent.scale_alpha(0.70),
                        width: 1.5,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.raise2)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.accent,
                        width: 1.5,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.raise)),
                    text_color: palette.ink,
                    border: Border {
                        color: palette.accent.scale_alpha(0.70),
                        width: 1.5,
                        radius,
                    },
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(palette.raise2.scale_alpha(0.45))),
                    text_color: palette.ink3,
                    border: Border {
                        color: palette.border.scale_alpha(0.45),
                        width: 1.5,
                        radius,
                    },
                    ..button::Style::default()
                },
            }
        } else {
            let transparent_border = Border {
                color: Color::TRANSPARENT,
                width: 1.5,
                radius,
            };

            match status {
                button::Status::Active => button::Style {
                    background: None,
                    text_color: palette.ink,
                    border: transparent_border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(palette.raise)),
                    text_color: palette.ink,
                    border: transparent_border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(palette.raise2.scale_alpha(0.82))),
                    text_color: palette.ink,
                    border: transparent_border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: None,
                    text_color: palette.ink3.scale_alpha(0.50),
                    border: transparent_border,
                    ..button::Style::default()
                },
            }
        }
    }
}

fn unpin_button_style(palette: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_alpha = if palette.dark { 0.14 } else { 0.10 };
    let press_alpha = if palette.dark { 0.22 } else { 0.16 };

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
                background: Some(Background::Color(palette.ink.scale_alpha(hover_alpha))),
                text_color: palette.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(press_alpha))),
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

fn is_settings_route(route: &Route) -> bool {
    matches!(route, Route::Settings { .. })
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

fn has_active_download(state: &UiState) -> bool {
    state.downloads.jobs.iter().any(|job| match job.status {
        DownloadJobStatus::Downloading => true,
        DownloadJobStatus::Queued => !state.downloads.paused,
        DownloadJobStatus::Failed => false,
    })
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
            playlist_id: (kind == ItemKind::Playlist).then(|| id.trim_start_matches("VL").to_owned()),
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
        assert_eq!(resolved_width(&state, false), 210.0);

        state.config.appearance.sidebar_width = 480.0;
        assert_eq!(resolved_width(&state, false), 320.0);

        state.config.appearance.sidebar_width = f32::NAN;
        assert_eq!(resolved_width(&state, false), SIDEBAR_DEFAULT_WIDTH);

        state.viewport_w = 959.0;
        assert!(is_slim_mode(&state));
        assert_eq!(resolved_width(&state, true), SIDEBAR_SLIM_WIDTH);

        state.viewport_w = 1440.0;
        state.config.appearance.sidebar_slim = true;
        assert!(is_slim_mode(&state));
        assert_eq!(resolved_width(&state, true), SIDEBAR_SLIM_WIDTH);
    }

    #[test]
    fn route_and_pin_active_matching() {
        for tab in LibraryTab::ALL {
            assert!(is_library_route(&Route::Library { tab }));
        }
        assert!(!is_library_route(&Route::Home));

        for tab in SettingsTab::ALL {
            assert!(is_settings_route(&Route::Settings { tab }));
        }
        assert!(!is_settings_route(&Route::History));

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
        assert!(!has_active_download(&state));
        assert_eq!(download_count_label(42), "42");
        assert_eq!(download_count_label(1500), "999+");

        state
            .downloads
            .jobs
            .push(sample_job("v1", DownloadJobStatus::Failed));
        assert!(!has_active_download(&state));

        state
            .downloads
            .jobs
            .push(sample_job("v2", DownloadJobStatus::Queued));
        assert!(has_active_download(&state));

        state.downloads.paused = true;
        assert!(!has_active_download(&state));

        state
            .downloads
            .jobs
            .push(sample_job("v3", DownloadJobStatus::Downloading));
        assert!(has_active_download(&state));
    }

    #[test]
    fn ellipsize_handles_ascii_and_unicode() {
        assert_eq!(ellipsize_for_width("Short", 120.0, 13.0), "Short");
        let clipped = ellipsize_for_width(
            "An extraordinarily long playlist name that should ellipsize cleanly",
            100.0,
            13.0,
        );
        assert!(clipped.ends_with('…'));

        let cjk = ellipsize_for_width("東京ミッドナイトサウンドトラック完全版", 90.0, 13.0);
        assert!(cjk.ends_with('…'));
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
                    state.downloads.tracks.insert(
                        "vid-1".to_owned(),
                        sample_downloaded_track("vid-1"),
                    );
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

use crate::commands::matching_commands;
use crate::menus::menu_layer;
use crate::overlays::{devices, lyric_card, sound_panel};
use crate::shaders::{
    BackdropImage, CornerMask, GlowShader, color_to_f32, corner_mask, glow_widget,
};
use crate::shell::{player_dock, side_panel, sidebar, top_bar};
use crate::state::{UiMessage, UiState};
use crate::theme::{self, FONT_SEMIBOLD, Palette, hidden_scrollable_style};
use crate::views::{
    artist, collection, downloads, home_browse, library, listening, problem, search, settings,
    stage,
};
use crate::widgets::clip_text::clip_text;
use crate::widgets::crossing::crossing_layer;
use crate::widgets::drag::{Drag, DropTarget, drag_layer, drop_target};
use crate::widgets::overlays::{
    ModalCallbacks, ModalKind, command_palette_overlay, modal_dialog_overlay,
    shortcut_sheet_overlay,
};
use crate::widgets::page_light::page_light;
use crate::widgets::page_scroll::page_scroll;
use crate::widgets::pane_edges::{Edges, pane_edges};
use crate::widgets::smooth_scroll::smooth;
use crate::widgets::toasts::toasts;
use iced::alignment::Vertical;
use iced::widget::{
    button, column, container, image, mouse_area, opaque, row, scrollable, space, stack, text,
};
use iced::{Background, Color, ContentFit, Element, Length, Padding, border, mouse, window};
use ytmusic_core::{ItemKind, Route, best_thumbnail, kind_of_browse};

pub const MAIN_SCROLLABLE_ID: &str = "ytmusic-main-content-scroll";

const ROOM_AMBIENT_OPACITY_DARK: f32 = 0.60_f32;
const ROOM_AMBIENT_OPACITY_LIGHT: f32 = 0.40_f32;
const PAGE_WASH_OPACITY_DARK: f32 = 0.85_f32;
const PAGE_WASH_OPACITY_LIGHT: f32 = 0.24_f32;
const SIDE_PANE_OPACITY: f32 = 0.72_f32;
const CENTER_PANE_OPACITY: f32 = 0.84_f32;
/// The player floats 20 px above the window's edge, and the panes end 10 px above it.
const DOCK_COVERS: f32 = player_dock::PLAYER_DOCK_HEIGHT + 10.0;

/// The blurred cover behind everything, once it is there.
fn room_light(state: &UiState) -> Option<image::Handle> {
    if !state.config.appearance.colour_from_artwork {
        return None;
    }
    let url = state.current_ambient_url.as_deref().or_else(|| {
        state.player.track.as_ref().and_then(|t| {
            t.local_cover_path
                .as_deref()
                .filter(|s| !s.is_empty())
                .or_else(|| best_thumbnail(&t.thumbnails, 600))
                .or_else(|| best_thumbnail(&t.thumbnails, 320))
        })
    })?;
    state.images.ambient_room(url, state.shell_palette.dark)
}

/// What is at the pointer while a song is dragged.
fn drag_ghost<'a>(drag: &'a Drag, p: Palette) -> Element<'a, UiMessage> {
    container(
        clip_text(drag.title())
            .font(FONT_SEMIBOLD)
            .line_height(1.45)
            .color(p.on_accent),
    )
    .max_width(260.0)
    .padding([7.0, 12.0])
    .style(move |_| container::Style {
        background: Some(Background::Color(p.accent)),
        border: border::rounded(6.0),
        ..container::Style::default()
    })
    .into()
}

/// The panel in a narrow window, which floats at the edge of the page.
fn panel_above(panel: Element<'_, UiMessage>, p: Palette) -> Element<'_, UiMessage> {
    let floating = container(opaque(panel)).style(move |_| container::Style {
        border: border::rounded(theme::PANE_RADIUS),
        shadow: iced::Shadow {
            color: Color::BLACK.scale_alpha(if p.dark { 0.5 } else { 0.2 }),
            offset: iced::Vector::new(0.0, 18.0),
            blur_radius: 50.0,
        },
        ..container::Style::default()
    });
    container(floating)
        .align_right(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 60.0,
            right: 10.0,
            bottom: player_dock::PLAYER_DOCK_HEIGHT + 30.0,
            left: 0.0,
        })
        .into()
}

/// Above the page while there is no connection.
fn cut_off_bar(state: &UiState) -> Element<'_, UiMessage> {
    let p = state.palette;
    let words = text("YouTube Music could not be reached.")
        .size(14.0)
        .color(p.ink);
    let label = |words| text(words).size(14.0).font(FONT_SEMIBOLD);
    let is_elsewhere = !matches!(state.route, Route::Downloads { .. });
    let downloads = (is_elsewhere && !state.downloads.tracks.is_empty()).then(|| {
        let open = Route::Downloads {
            collection_id: None,
        };
        button(label("Play downloads"))
            .padding([8.0, 16.0])
            .style(theme::primary_button_style(p))
            .on_press(UiMessage::Navigate(open))
    });
    let again = button(label("Try again"))
        .padding([8.0, 16.0])
        .style(theme::secondary_button_style(p))
        .on_press(UiMessage::LookForYouTube);
    let parts = row![words, space::horizontal(), downloads, again]
        .spacing(8.0)
        .align_y(iced::Alignment::Center);
    container(parts)
        .width(Length::Fill)
        .padding([10.0, 14.0])
        .style(move |_| container::Style {
            background: Some(Background::Color(p.raise2)),
            ..container::Style::default()
        })
        .into()
}

/// Renders the complete Main Window UI tree (adaptive backdrop, shell chrome,
/// active route view, optional Stage fullscreen showcase, and floating overlays).
pub fn main_window_view<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    // Of the window. The page has colours of its own.
    let p = state.shell_palette;

    // Base layer: Stage fullscreen OR floating 3-pane glass shell + detached PlayerDock
    let base: Element<'a, UiMessage> = if state.stage.is_shown() {
        stage::stage_view(state)
    } else {
        // Layer 0: Real blurred-artwork room ambient backdrop (Electron App.vue `.room`),
        // falling back to GlowShader before artwork finishes decoding.
        let room_ambient_handle = room_light(state);

        let glow = GlowShader {
            well: color_to_f32(p.well),
            colors: [
                color_to_f32(p.glow[0]),
                color_to_f32(p.glow[1]),
                color_to_f32(p.glow[2]),
            ],
            intensity: 0.0,
            dark: p.dark,
            time: state.anim_time,
        };
        let strength = if p.dark {
            ROOM_AMBIENT_OPACITY_DARK
        } else {
            ROOM_AMBIENT_OPACITY_LIGHT
        };
        let blend = state.room_ambient_blend.clamp(0.0, 1.0);
        let shown = 1.0 - (1.0 - blend).powi(3);
        let before = state
            .prev_room_ambient_url
            .as_deref()
            .filter(|_| blend < 1.0 && state.config.appearance.colour_from_artwork)
            .and_then(|url| state.images.ambient_room(url, p.dark));
        let mut room = Vec::new();
        let is_first = before.is_none();
        if let Some(handle) = before {
            let opacity = if room_ambient_handle.is_some() {
                strength
            } else {
                strength * (1.0 - shown)
            };
            room.push(BackdropImage { handle, opacity });
        }
        if let Some(handle) = room_ambient_handle {
            let opacity = if is_first { strength } else { strength * shown };
            room.push(BackdropImage { handle, opacity });
        }

        let backdrop_layer: Element<'a, UiMessage> = if room.is_empty() {
            glow_widget(glow.clone())
        } else {
            iced::widget::Stack::with_children(room.iter().map(|picture| {
                image(picture.handle.clone())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .content_fit(ContentFit::Cover)
                    .opacity(picture.opacity)
                    .into()
            }))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        };

        let backdrop = container(backdrop_layer)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(p.well)),
                ..container::Style::default()
            });

        // Layer 1: Unified 60px TopBar over 3 floating 16px-rounded glass panes
        // Top-of-page blurred artwork wash lives INSIDE the scrollable content (matching
        // Electron PageFrame.vue `.light`) so it sits behind the page header and scrolls
        // naturally up off-screen as you browse long tracklists.
        let show_page_wash = state.config.appearance.colour_from_artwork
            && matches!(
                state.route,
                Route::Home
                    | Route::Explore
                    | Route::NewReleases
                    | Route::Charts
                    | Route::Moods
                    | Route::History
                    | Route::Browse { .. }
                    | Route::Listening
                    | Route::Downloads {
                        collection_id: Some(_)
                    }
            );
        let light = state
            .page_ambient_url
            .as_deref()
            .or_else(|| {
                let of_window = state.current_ambient_url.as_deref();
                of_window.filter(|_| state.page_awaits_light || state.page_loading)
            })
            .filter(|_| show_page_wash)
            .and_then(|url| state.images.ambient_page_fade(url, p.dark));
        let opacity = if p.dark {
            PAGE_WASH_OPACITY_DARK
        } else {
            PAGE_WASH_OPACITY_LIGHT
        };
        let route_body = container(active_route_view(state)).width(Length::Fill);
        let scrollable_body = iced::widget::Stack::new()
            .push(route_body)
            .push_under(page_light(state.places.page, light, opacity))
            .width(Length::Fill);

        let main_scrollable = smooth(
            scrollable(scrollable_body)
                .id(MAIN_SCROLLABLE_ID)
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::hidden(),
                ))
                .style(hidden_scrollable_style(p))
                .width(Length::Fill)
                .height(Length::Fill),
        );

        let left_pane = container(sidebar::sidebar(state))
            .height(Length::Fill)
            .style(move |_| theme::pane_style(p, SIDE_PANE_OPACITY))
            .clip(true);

        let page = page_scroll(
            main_scrollable,
            DOCK_COVERS,
            &state.places,
            UiMessage::NearTheEnd,
            UiMessage::CollectionAway,
            state.palette,
        );
        let cut_off = state.is_cut_off.then(|| cut_off_bar(state));
        let center_pane = container(column![cut_off, page])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| theme::pane_style(p, CENTER_PANE_OPACITY))
            .clip(true);
        let bar = state.collection.is_away.then(|| collection::bar(state));
        let center_pane = stack![
            center_pane,
            bar.flatten(),
            corner_mask(CornerMask {
                radius: theme::PANE_RADIUS,
                glow,
                images: room,
            })
        ];

        let mut middle = row![left_pane, center_pane]
            .spacing(10.0)
            .width(Length::Fill)
            .height(Length::Fill);

        let mut above = None;
        if state.config.appearance.panel_open {
            let is_above = state.is_narrow();
            let panel = container(side_panel::side_panel(state))
                .height(Length::Fill)
                .style(move |_| {
                    let strength = if is_above { 1.0 } else { SIDE_PANE_OPACITY };
                    theme::pane_style(p, strength)
                })
                .clip(true);
            if is_above {
                above = Some(panel_above(panel.into(), p));
            } else {
                middle = middle.push(panel);
            }
        }

        let look = &state.config.appearance;
        let wide = sidebar::can_be_wide(state);
        let middle = pane_edges(
            middle,
            Edges {
                sidebar: wide.then(|| sidebar::current_width(state)),
                panel: (wide && look.panel_open).then(|| side_panel::current_width(state)),
                on_sidebar: UiMessage::ResizeSidebar,
                on_panel: UiMessage::ResizePanel,
                on_done: UiMessage::PanesResized,
                on_key: UiMessage::NudgeSidebar,
                is_open: !state.is_covered(),
                line: p.ink.scale_alpha(0.40),
            },
        );

        let shell = column![top_bar::top_bar(state), middle]
            .spacing(0.0)
            .padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: 10.0,
                left: 10.0,
            })
            .width(Length::Fill)
            .height(Length::Fill);

        // Layer 2: Detached floating PlayerDock pill anchored above the 3 glass panes
        let dock = opaque(player_dock::player_dock(state));
        let floating_dock = container(drop_target(dock, state.drag.as_ref(), DropTarget::Cover))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Vertical::Bottom)
            .padding(Padding {
                top: 0.0,
                right: 20.0,
                bottom: 20.0,
                left: 20.0,
            });

        stack![backdrop, shell]
            .push(above)
            .push(floating_dock)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    let base = drag_layer(
        base,
        state.drag.as_ref().map(|drag| (drag, drag_ghost(drag, p))),
        UiMessage::DragOver,
        UiMessage::DragDrop,
    );
    let mut layers: Vec<Element<'a, UiMessage>> = vec![base];

    // Search suggestions dropdown (main shell only)
    if !state.stage.is_shown()
        && let Some(dropdown) = top_bar::search_dropdown(state)
    {
        layers.push(dropdown);
    }

    // Narrow-viewport volume popover
    if let Some(vol) = player_dock::volume_popover(state) {
        layers.push(vol);
    }

    // Floating Sound / EQ / Loop / Sleep panel
    if let Some(sound) = sound_panel::sound_panel_overlay(state) {
        layers.push(sound);
    }

    if let Some(devices) = devices::devices_overlay(state) {
        layers.push(devices);
    }

    // Lyric Card export modal
    if let Some(card_modal) = lyric_card::lyric_card_overlay(state) {
        layers.push(card_modal);
    }

    if let Some(open) = state.menu.as_ref() {
        layers.extend(menu_layer(state, open, p));
    }

    // Modal dialogs (Confirm, Create/Rename/AddToPlaylist, SignIn, CompanionPairing)
    if let Some(modal) = state.modal.as_ref() {
        let pairing_code = match modal {
            ModalKind::CompanionPairing { code, .. } => code.clone(),
            _ => String::new(),
        };
        let callbacks = ModalCallbacks {
            on_close: UiMessage::CloseModal,
            on_confirm: UiMessage::ConfirmModal,
            on_playlist_title_change: UiMessage::ModalPlaylistTitleChanged,
            on_playlist_description_change: UiMessage::ModalPlaylistDescriptionChanged,
            on_playlist_privacy_change: UiMessage::ModalPlaylistPrivacyChanged,
            on_playlist_submit: UiMessage::ModalPlaylistSubmit,
            on_playlist_filter_change: UiMessage::ModalPlaylistFilterChanged,
            on_toggle_playlist: |video_id, playlist_id, should_add| {
                UiMessage::ModalToggleTrackInPlaylist {
                    playlist_id,
                    video_id,
                    currently_contains: !should_add,
                }
            },
            on_new_playlist: Some(UiMessage::OpenCreatePlaylistModal(match modal {
                ModalKind::AddToPlaylist { video_id, .. } => vec![video_id.clone()],
                _ => Vec::new(),
            })),
            on_cookie_input_change: UiMessage::SignInCookieChanged,
            on_cookie_submit: UiMessage::SignInCookieSubmit,
            on_import_browser: UiMessage::SignInImportBrowser,
            on_webview_sign_in: UiMessage::SignInLaunchWebview,
            on_toggle_advanced: UiMessage::SignInToggleAdvanced,
            on_pairing_allow: UiMessage::CompanionRespondPairing {
                code: pairing_code.clone(),
                allow: true,
            },
            on_pairing_deny: UiMessage::CompanionRespondPairing {
                code: pairing_code,
                allow: false,
            },
        };
        layers.push(modal_dialog_overlay(modal, &state.images, p, callbacks));
    }

    // Command Palette (Ctrl+K / Ctrl+P)
    if state.command_palette_open {
        let (commands, total_matches) = matching_commands(state);
        layers.push(command_palette_overlay(
            &state.command_palette_query,
            commands,
            state.command_palette_selected_id.as_deref(),
            total_matches,
            p,
            UiMessage::CommandPaletteQueryChanged,
            UiMessage::CommandPaletteHover,
            UiMessage::CommandPaletteRun,
            UiMessage::CloseCommandPalette,
        ));
    }

    // Keyboard Shortcuts Sheet
    if state.shortcut_sheet_open {
        layers.push(shortcut_sheet_overlay(p, UiMessage::ToggleShortcutSheet));
    }

    // Floating Toasts (always topmost)
    if !state.toasts.is_empty() {
        layers.push(toasts(
            &state.toasts,
            state.stage.is_shown(),
            p,
            UiMessage::ToastAction,
        ));
    }

    layers.extend(crossing_layer(
        &state.stage.crossing,
        state.stage.open,
        UiMessage::StageLeft,
        UiMessage::StageArrived,
    ));

    // Ultra-thin 5px frameless perimeter resize handles (active when not maximized)
    if !state.window_maximized {
        layers.push(frameless_resize_handles(UiMessage::WindowDragResize));
    }

    iced::widget::Stack::with_children(layers)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Renders invisible 5px perimeter edge and 12px corner resize strips for frameless windows,
/// delegating native resize gestures to the compositor via `window::drag_resize`.
pub fn frameless_resize_handles<'a>(
    on_resize: impl Fn(window::Direction) -> UiMessage + Copy + 'a,
) -> Element<'a, UiMessage> {
    const EDGE: f32 = 5.0;
    const CORNER: f32 = 12.0;

    let zone = |w: Length,
                h: Length,
                dir: window::Direction,
                cursor: mouse::Interaction|
     -> Element<'a, UiMessage> {
        mouse_area(space().width(w).height(h))
            .on_press(on_resize(dir))
            .interaction(cursor)
            .into()
    };

    let top = row![
        zone(
            Length::Fixed(CORNER),
            Length::Fixed(EDGE),
            window::Direction::NorthWest,
            mouse::Interaction::ResizingDiagonallyDown,
        ),
        zone(
            Length::Fill,
            Length::Fixed(EDGE),
            window::Direction::North,
            mouse::Interaction::ResizingVertically,
        ),
        zone(
            Length::Fixed(CORNER),
            Length::Fixed(EDGE),
            window::Direction::NorthEast,
            mouse::Interaction::ResizingDiagonallyUp,
        ),
    ]
    .width(Length::Fill)
    .height(Length::Fixed(EDGE));

    let middle = row![
        zone(
            Length::Fixed(EDGE),
            Length::Fill,
            window::Direction::West,
            mouse::Interaction::ResizingHorizontally,
        ),
        space().width(Length::Fill).height(Length::Fill),
        zone(
            Length::Fixed(EDGE),
            Length::Fill,
            window::Direction::East,
            mouse::Interaction::ResizingHorizontally,
        ),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let bottom = row![
        zone(
            Length::Fixed(CORNER),
            Length::Fixed(EDGE),
            window::Direction::SouthWest,
            mouse::Interaction::ResizingDiagonallyUp,
        ),
        zone(
            Length::Fill,
            Length::Fixed(EDGE),
            window::Direction::South,
            mouse::Interaction::ResizingVertically,
        ),
        zone(
            Length::Fixed(CORNER),
            Length::Fixed(EDGE),
            window::Direction::SouthEast,
            mouse::Interaction::ResizingDiagonallyDown,
        ),
    ]
    .width(Length::Fill)
    .height(Length::Fixed(EDGE));

    column![top, middle, bottom]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn active_route_view<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let shows_a_page = match &state.route {
        Route::Listening | Route::Downloads { .. } | Route::Settings { .. } => false,
        // They ask to sign in
        Route::Library { .. } | Route::History => state.account.signed_in,
        Route::Search { query, .. } => !query.trim().is_empty(),
        _ => true,
    };
    if shows_a_page && state.current_page.is_none() && !state.page_loading {
        return problem::problem(state);
    }
    match &state.route {
        Route::Home
        | Route::Explore
        | Route::NewReleases
        | Route::Charts
        | Route::Moods
        | Route::History => home_browse::home_browse_view(state),
        Route::Library { tab } => library::library_view(state, *tab),
        Route::Search { query, .. } => search::search_view(state, query),
        Route::Browse { target } => {
            let kind = target.kind.unwrap_or_else(|| kind_of_browse(&target.id));
            match kind {
                ItemKind::Artist => artist::artist_view(state, &target.id),
                ItemKind::Album | ItemKind::Playlist | ItemKind::Podcast => {
                    collection::collection_view(state, &target.id)
                }
                _ => home_browse::home_browse_view(state),
            }
        }
        Route::Listening => listening::listening_view(state),
        Route::Downloads { collection_id } => {
            downloads::downloads_view(state, collection_id.as_deref())
        }
        Route::Settings { tab } => settings::settings_view(state, *tab),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Palette, Seed};
    use iced::advanced::widget::Tree;

    /// In a page that scrolls by itself, lists would take all of their rows for visible and build them.
    #[test]
    fn pages_leave_the_scrolling_to_the_window() {
        let browse = |id: &str| Route::Browse {
            target: ytmusic_core::BrowseTarget {
                id: id.to_owned(),
                params: None,
                kind: None,
            },
        };
        let downloads = |id: Option<&str>| Route::Downloads {
            collection_id: id.map(str::to_owned),
        };
        let routes = [
            Route::Home,
            Route::Listening,
            Route::Library {
                tab: ytmusic_core::LibraryTab::default(),
            },
            Route::Settings {
                tab: ytmusic_core::SettingsTab::General,
            },
            downloads(None),
            downloads(Some("PL1")),
            browse("VLPL1"),
            browse("UC1"),
        ];
        let scrolls = Tree::new(Element::<UiMessage>::from(scrollable(space()))).tag;
        let page = ytmusic_core::Page {
            header: None,
            chips: Vec::new(),
            sections: Vec::new(),
            continuation: None,
        };
        for route in routes {
            for page_loading in [false, true] {
                let state = UiState {
                    route: route.clone(),
                    page_loading,
                    current_page: Some(page.clone()),
                    ..UiState::default()
                };
                let mut part = Tree::new(active_route_view(&state));
                while part.children.len() == 1 {
                    assert_ne!(part.tag, scrolls, "{route:?}");
                    part = part.children.remove(0);
                }
            }
        }
    }

    #[test]
    fn main_window_view_builds_floating_glass_shell_in_dark_and_light() {
        assert_eq!(MAIN_SCROLLABLE_ID, "ytmusic-main-content-scroll");
        assert_eq!(ROOM_AMBIENT_OPACITY_DARK, 0.60_f32);
        assert_eq!(ROOM_AMBIENT_OPACITY_LIGHT, 0.40_f32);
        assert_eq!(PAGE_WASH_OPACITY_DARK, 0.85_f32);
        assert_eq!(PAGE_WASH_OPACITY_LIGHT, 0.24_f32);
        assert_eq!(SIDE_PANE_OPACITY, 0.72_f32);
        assert_eq!(CENTER_PANE_OPACITY, 0.84_f32);

        for dark in [true, false] {
            let mut state = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                viewport_w: 1380.0,
                viewport_h: 880.0,
                ..UiState::default()
            };

            // 2-pane shell (side panel closed) + detached dock
            state.config.appearance.panel_open = false;
            let _ = main_window_view(&state);

            // 3-pane shell (side panel open at wide viewport) + detached dock
            state.config.appearance.panel_open = true;
            let _ = main_window_view(&state);

            // Narrow viewport hides right pane cleanly
            state.viewport_w = 800.0;
            let _ = main_window_view(&state);

            // Fullscreen Stage view
            state.stage.open = true;
            let _ = main_window_view(&state);
        }
    }
}

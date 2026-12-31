use crate::overlays::{lyric_card, sound_panel};
use crate::shaders::{
    BackdropImage, CornerMask, GlowShader, color_to_f32, corner_mask, glow_widget,
};
use crate::shell::{player_dock, side_panel, sidebar, top_bar};
use crate::state::{UiMessage, UiState};
use crate::theme::{self, hidden_scrollable_style};
use crate::views::{
    artist, collection, downloads, home_browse, library, listening, search, settings, stage,
};
use crate::widgets::media::toast_stack;
use crate::widgets::overlays::{
    MenuEntry, ModalCallbacks, PaletteCommand, command_palette_overlay, context_menu_overlay,
    modal_dialog_overlay, shortcut_sheet_overlay,
};
use crate::widgets::page_scroll::page_scroll;
use crate::widgets::smooth_scroll::smooth;
use iced::alignment::Vertical;
use iced::widget::{column, container, image, mouse_area, opaque, row, scrollable, space, stack};
use iced::{Background, ContentFit, Element, Length, Padding, mouse, window};
use ytmusic_core::{
    AppearanceScheme, ItemKind, LibraryTab, LikeStatus, PanelTab, Route, SettingsTab,
    best_thumbnail, kind_of_browse,
};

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

/// Whether the drifting glow that stands in for the cover is on screen.
pub fn glow_moves(state: &UiState) -> bool {
    state.config.appearance.colour_from_artwork && room_light(state).is_none()
}

/// Renders the complete Main Window UI tree (adaptive backdrop, shell chrome,
/// active route view, optional Stage fullscreen showcase, and floating overlays).
pub fn main_window_view<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    // Of the window. The page has colours of its own.
    let p = state.shell_palette;
    let glow_intensity = if state.config.appearance.colour_from_artwork {
        1.0
    } else {
        0.0
    };

    // Base layer: Stage fullscreen OR floating 3-pane glass shell + detached PlayerDock
    let base: Element<'a, UiMessage> = if state.stage.open {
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
            intensity: glow_intensity,
            dark: p.dark,
            time: state.anim_time,
        };
        let mut room = Vec::new();
        if let Some(handle) = room_ambient_handle {
            let base_op = if p.dark {
                ROOM_AMBIENT_OPACITY_DARK
            } else {
                ROOM_AMBIENT_OPACITY_LIGHT
            };
            let blend = state.room_ambient_blend.clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - blend).powi(3);
            let before = state
                .prev_room_ambient_url
                .as_deref()
                .filter(|_| blend < 1.0)
                .and_then(|url| state.images.ambient_room(url, p.dark));
            let opacity = if before.is_some() {
                base_op * ease
            } else {
                base_op
            };
            room.extend(before.map(|handle| BackdropImage {
                handle,
                opacity: base_op,
            }));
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
        let page_ambient_handle = if show_page_wash {
            state
                .page_ambient_url
                .as_deref()
                .or(state.current_ambient_url.as_deref())
                .and_then(|url| state.images.ambient_page_fade(url, p.dark))
        } else {
            None
        };

        let route_body: Element<'a, UiMessage> = container(active_route_view(state))
            .width(Length::Fill)
            .into();

        let scrollable_body: Element<'a, UiMessage> = if let Some(handle) = page_ambient_handle {
            let base_op = if p.dark {
                PAGE_WASH_OPACITY_DARK
            } else {
                PAGE_WASH_OPACITY_LIGHT
            };
            let blend = state.page_ambient_blend.clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - blend).powi(3);
            let prev_handle = if blend < 1.0 {
                state
                    .prev_page_ambient_url
                    .as_deref()
                    .and_then(|url| state.images.ambient_page_fade(url, p.dark))
            } else {
                None
            };
            let next_wash = image(handle)
                .width(Length::Fill)
                .height(Length::Fixed(640.0))
                .content_fit(ContentFit::Fill)
                .opacity(base_op * ease);
            let wash_layer: Element<'a, UiMessage> = if let Some(prev) = prev_handle {
                let prev_wash = image(prev)
                    .width(Length::Fill)
                    .height(Length::Fixed(640.0))
                    .content_fit(ContentFit::Fill)
                    .opacity(base_op);
                stack![prev_wash, next_wash]
                    .width(Length::Fill)
                    .height(Length::Fixed(640.0))
                    .into()
            } else {
                next_wash.into()
            };
            let top_wash = container(wash_layer)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(Vertical::Top);

            iced::widget::Stack::new()
                .push(route_body)
                .push_under(top_wash)
                .width(Length::Fill)
                .into()
        } else {
            route_body
        };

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

        let center_pane = container(page_scroll(
            main_scrollable,
            DOCK_COVERS,
            &state.places,
            UiMessage::NearTheEnd,
            state.palette,
        ))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| theme::pane_style(p, CENTER_PANE_OPACITY))
        .clip(true);
        let center_pane = stack![
            center_pane,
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

        if state.config.appearance.panel_open && state.viewport_w >= 880.0 {
            let right_pane = container(side_panel::side_panel(state))
                .height(Length::Fill)
                .style(move |_| theme::pane_style(p, SIDE_PANE_OPACITY))
                .clip(true);
            middle = middle.push(right_pane);
        }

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
        let floating_dock = container(opaque(player_dock::player_dock(state)))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Vertical::Bottom)
            .padding(Padding {
                top: 0.0,
                right: 20.0,
                bottom: 20.0,
                left: 20.0,
            });

        stack![backdrop, shell, floating_dock]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    let mut layers: Vec<Element<'a, UiMessage>> = vec![base];

    // Search suggestions dropdown (main shell only)
    if !state.stage.open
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

    // Lyric Card export modal
    if let Some(card_modal) = lyric_card::lyric_card_overlay(state) {
        layers.push(card_modal);
    }

    // Context menu
    if let Some(menu) = state.context_menu.as_ref() {
        let entries = build_context_menu_entries(state, menu);
        if !entries.is_empty() {
            layers.push(context_menu_overlay(
                menu.title.as_deref(),
                entries,
                menu.anchor_x,
                menu.anchor_y,
                state.viewport_w,
                state.viewport_h,
                p,
                UiMessage::CloseContextMenu,
            ));
        }
    }

    // Modal dialogs (Confirm, Create/Rename/AddToPlaylist, SignIn, CompanionPairing)
    if let Some(modal) = state.modal.as_ref() {
        let pairing_code = match modal {
            crate::widgets::overlays::ModalKind::CompanionPairing { code, .. } => code.clone(),
            _ => String::new(),
        };
        let callbacks = ModalCallbacks {
            on_close: UiMessage::CloseModal,
            on_confirm: UiMessage::ConfirmModal,
            on_playlist_title_change: UiMessage::ModalPlaylistTitleChanged,
            on_playlist_description_change: UiMessage::ModalPlaylistDescriptionChanged,
            on_playlist_submit: UiMessage::ModalPlaylistSubmit,
            on_playlist_filter_change: UiMessage::ModalPlaylistFilterChanged,
            on_toggle_playlist: |video_id, playlist_id, should_add| {
                UiMessage::ModalToggleTrackInPlaylist {
                    playlist_id,
                    video_id,
                    currently_contains: !should_add,
                }
            },
            on_new_playlist: Some(UiMessage::OpenCreatePlaylistModal),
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
        let (commands, total_matches) = filtered_palette_commands(state);
        layers.push(command_palette_overlay(
            &state.command_palette_query,
            commands,
            state.command_palette_selected_id.as_deref(),
            total_matches,
            p,
            UiMessage::CommandPaletteQueryChanged,
            UiMessage::CommandPaletteSelect,
            UiMessage::CloseCommandPalette,
        ));
    }

    // Keyboard Shortcuts Sheet
    if state.shortcut_sheet_open {
        layers.push(shortcut_sheet_overlay(p, UiMessage::ToggleShortcutSheet));
    }

    // Floating Toasts (always topmost)
    if !state.toasts.is_empty() {
        layers.push(toast_stack(
            &state.toasts,
            p,
            UiMessage::DismissToast,
            UiMessage::ToastAction,
        ));
    }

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

fn build_context_menu_entries(
    state: &UiState,
    menu: &crate::state::ContextMenuState,
) -> Vec<MenuEntry<UiMessage>> {
    let mut entries = Vec::new();

    if let Some(q_idx) = menu.queue_index
        && let Some(qitem) = state.player.queue.get(q_idx)
    {
        entries.push(MenuEntry::Action {
            label: "Play now".into(),
            subtitle: None,
            danger: false,
            checked: false,
            on_press: UiMessage::PlayQueueIndex(q_idx),
        });
        if q_idx > 0 {
            entries.push(MenuEntry::Action {
                label: "Move up".into(),
                subtitle: None,
                danger: false,
                checked: false,
                on_press: UiMessage::QueueMoveItem {
                    from: q_idx,
                    to: q_idx - 1,
                },
            });
        }
        if q_idx + 1 < state.player.queue.len() {
            entries.push(MenuEntry::Action {
                label: "Move down".into(),
                subtitle: None,
                danger: false,
                checked: false,
                on_press: UiMessage::QueueMoveItem {
                    from: q_idx,
                    to: q_idx + 1,
                },
            });
        }
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Action {
            label: "Add to playlist…".into(),
            subtitle: None,
            danger: false,
            checked: false,
            on_press: UiMessage::OpenAddToPlaylistModal {
                video_id: qitem.track.id.clone(),
                title: qitem.track.title.clone(),
            },
        });
        entries.push(MenuEntry::Action {
            label: "Remove from queue".into(),
            subtitle: None,
            danger: true,
            checked: false,
            on_press: UiMessage::QueueRemoveIndex(q_idx),
        });
        return entries;
    }

    let Some(item) = menu.item.as_ref() else {
        return entries;
    };

    if item.kind.is_playable_track() && !item.unavailable {
        entries.push(MenuEntry::Action {
            label: "Play next".into(),
            subtitle: None,
            danger: false,
            checked: false,
            on_press: UiMessage::PlayNextItem(item.clone()),
        });
        entries.push(MenuEntry::Action {
            label: "Add to queue".into(),
            subtitle: None,
            danger: false,
            checked: false,
            on_press: UiMessage::AddToQueueItem(item.clone()),
        });
        if let Some(radio) = item.radio.clone().or_else(|| {
            item.video_id
                .clone()
                .map(|vid| ytmusic_core::WatchEndpoint {
                    video_id: Some(vid.clone()),
                    playlist_id: Some(format!("RDAMVM{vid}")),
                    params: Some("wAEB".into()),
                    index: None,
                })
        }) {
            entries.push(MenuEntry::Action {
                label: "Start radio".into(),
                subtitle: None,
                danger: false,
                checked: false,
                on_press: UiMessage::StartRadio(radio),
            });
        }

        if let Some(vid) = item.video_id.as_ref() {
            entries.push(MenuEntry::Separator);
            let liked =
                state.effective_like(vid, item.like_status.unwrap_or_default()) == LikeStatus::Like;
            entries.push(MenuEntry::Action {
                label: if liked {
                    "Remove from Liked songs".into()
                } else {
                    "Like song".into()
                },
                subtitle: None,
                danger: false,
                checked: liked,
                on_press: UiMessage::ToggleLikeVideo(
                    vid.clone(),
                    if liked {
                        LikeStatus::Indifferent
                    } else {
                        LikeStatus::Like
                    },
                ),
            });
            if state.account.signed_in {
                entries.push(MenuEntry::Action {
                    label: "Add to playlist…".into(),
                    subtitle: None,
                    danger: false,
                    checked: false,
                    on_press: UiMessage::OpenAddToPlaylistModal {
                        video_id: vid.clone(),
                        title: item.title.clone(),
                    },
                });
            }
            if state.is_track_downloaded(vid) {
                entries.push(MenuEntry::Action {
                    label: "Remove download".into(),
                    subtitle: None,
                    danger: true,
                    checked: false,
                    on_press: UiMessage::RemoveDownloadedTrack(vid.clone()),
                });
            } else {
                entries.push(MenuEntry::Action {
                    label: "Download for offline".into(),
                    subtitle: None,
                    danger: false,
                    checked: false,
                    on_press: UiMessage::DownloadTrack(item.clone()),
                });
            }
            if let Some(set_id) = item.set_video_id.as_ref()
                && state
                    .current_page
                    .as_ref()
                    .and_then(|pg| pg.header.as_ref())
                    .is_some_and(|h| h.editable)
            {
                entries.push(MenuEntry::Action {
                    label: "Remove from this playlist".into(),
                    subtitle: None,
                    danger: true,
                    checked: false,
                    on_press: UiMessage::RemoveFromCurrentPlaylist {
                        video_id: vid.clone(),
                        set_video_id: set_id.clone(),
                    },
                });
            }
        }
    }

    if let Some(artist) = item.artists.iter().find_map(|a| a.browse.clone()) {
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Action {
            label: "Go to artist".into(),
            subtitle: item.artists.first().map(|a| a.text.clone()),
            danger: false,
            checked: false,
            on_press: UiMessage::OpenBrowse(artist),
        });
    }
    if let Some(album) = item.album.as_ref().and_then(|a| a.browse.clone()) {
        entries.push(MenuEntry::Action {
            label: "Go to album".into(),
            subtitle: item.album.as_ref().map(|a| a.text.clone()),
            danger: false,
            checked: false,
            on_press: UiMessage::OpenBrowse(album),
        });
    }
    if let Some(browse) = item.browse.as_ref() {
        let pinned = state.is_pinned(&browse.id);
        entries.push(MenuEntry::Action {
            label: if pinned {
                "Unpin from sidebar".into()
            } else {
                "Pin to sidebar".into()
            },
            subtitle: None,
            danger: false,
            checked: pinned,
            on_press: UiMessage::TogglePinItem(item.clone()),
        });
    }

    if let Some(url) = share_url_for_item(item) {
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Action {
            label: "Copy link".into(),
            subtitle: None,
            danger: false,
            checked: false,
            on_press: UiMessage::CopyText(url),
        });
    }

    // For the playlist that is open, if it is one's own
    if let Route::Browse { target } = &state.route
        && item
            .browse
            .as_ref()
            .is_some_and(|browse| browse.id == target.id)
        && let Some(header) = state
            .current_page
            .as_ref()
            .and_then(|page| page.header.as_ref())
        && header.editable
        && header.kind == ItemKind::Playlist
    {
        let playlist_id = header
            .playlist_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| ytmusic_core::normalize_playlist_id(&target.id))
            .to_owned();
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Action {
            label: "Edit details".into(),
            subtitle: None,
            danger: false,
            checked: false,
            on_press: UiMessage::OpenRenamePlaylistModal {
                playlist_id: playlist_id.clone(),
                title: header.title.clone(),
                description: header.description.clone().unwrap_or_default(),
            },
        });
        entries.push(MenuEntry::Action {
            label: "Delete playlist".into(),
            subtitle: None,
            danger: true,
            checked: false,
            on_press: UiMessage::RequestDeletePlaylist {
                playlist_id,
                title: header.title.clone(),
            },
        });
    }

    entries
}

fn share_url_for_item(item: &ytmusic_core::Item) -> Option<String> {
    if let Some(vid) = item.video_id.as_deref() {
        return Some(format!("https://music.youtube.com/watch?v={vid}"));
    }
    if let Some(pid) = item.playlist_id.as_deref() {
        return Some(format!("https://music.youtube.com/playlist?list={pid}"));
    }
    if let Some(browse) = item.browse.as_ref() {
        if browse.id.starts_with("UC") {
            return Some(format!("https://music.youtube.com/channel/{}", browse.id));
        }
        return Some(format!("https://music.youtube.com/browse/{}", browse.id));
    }
    None
}

/// Builds and filters Command Palette entries using stable command IDs so live
/// state ticks (e.g. active downloads) never reset the user's selected row.
pub fn filtered_palette_commands(state: &UiState) -> (Vec<PaletteCommand<UiMessage>>, usize) {
    let mut all = vec![
        cmd(
            "playback.toggle",
            "Playback",
            if state.is_playing() { "Pause" } else { "Play" },
            None,
            Some("Space"),
            UiMessage::TogglePlayPause,
        ),
        cmd(
            "playback.next",
            "Playback",
            "Next track",
            None,
            Some("Shift+N"),
            UiMessage::NextTrack,
        ),
        cmd(
            "playback.prev",
            "Playback",
            "Previous track",
            None,
            Some("Shift+P"),
            UiMessage::PreviousTrack,
        ),
        cmd(
            "playback.shuffle",
            "Playback",
            if state.player.shuffle {
                "Turn shuffle off"
            } else {
                "Turn shuffle on"
            },
            None,
            Some("S"),
            UiMessage::ToggleShuffle,
        ),
        cmd(
            "playback.repeat",
            "Playback",
            "Cycle repeat mode",
            Some(state.player.repeat.label().into()),
            Some("R"),
            UiMessage::CycleRepeat,
        ),
        cmd(
            "playback.mute",
            "Playback",
            if state.player.muted { "Unmute" } else { "Mute" },
            None,
            Some("M"),
            UiMessage::ToggleMute,
        ),
        cmd(
            "playback.like",
            "Playback",
            "Toggle like on current track",
            None,
            Some("L"),
            UiMessage::ToggleLikeCurrent,
        ),
        cmd(
            "view.stage",
            "View",
            if state.stage.open {
                "Exit fullscreen Stage"
            } else {
                "Open fullscreen Stage"
            },
            None,
            Some("F"),
            UiMessage::OpenStage(!state.stage.open),
        ),
        cmd(
            "view.miniplayer",
            "View",
            if state.miniplayer_open {
                "Close Miniplayer"
            } else {
                "Open Miniplayer"
            },
            None,
            None,
            UiMessage::ToggleMiniplayer,
        ),
        cmd(
            "view.sound",
            "Sound",
            "Toggle Sound & EQ panel",
            None,
            Some("E"),
            UiMessage::ToggleSoundPanel,
        ),
        cmd(
            "view.lyrics",
            "View",
            "Show Lyrics panel",
            None,
            None,
            UiMessage::SelectPanelTab(PanelTab::Lyrics),
        ),
        cmd(
            "view.queue",
            "View",
            "Show Queue panel",
            None,
            Some("Q"),
            UiMessage::SelectPanelTab(PanelTab::Queue),
        ),
        cmd(
            "view.shortcuts",
            "Help",
            "Show keyboard shortcuts",
            None,
            Some("?"),
            UiMessage::ToggleShortcutSheet,
        ),
    ];

    let nav_items: [(&str, &str, Route); 10] = [
        ("nav.home", "Go to Home", Route::Home),
        ("nav.explore", "Go to Explore", Route::Explore),
        ("nav.new_releases", "Go to New releases", Route::NewReleases),
        ("nav.charts", "Go to Charts", Route::Charts),
        ("nav.moods", "Go to Moods & genres", Route::Moods),
        (
            "nav.library",
            "Go to Library",
            Route::Library {
                tab: LibraryTab::Playlists,
            },
        ),
        ("nav.listening", "Go to Listening stats", Route::Listening),
        (
            "nav.downloads",
            "Go to Downloads",
            Route::Downloads {
                collection_id: None,
            },
        ),
        ("nav.history", "Go to History", Route::History),
        (
            "nav.settings",
            "Open Settings",
            Route::Settings {
                tab: SettingsTab::General,
            },
        ),
    ];
    for (id, label, route) in nav_items {
        all.push(cmd(
            id,
            "Navigate",
            label,
            None,
            None,
            UiMessage::Navigate(route),
        ));
    }

    let schemes = [
        ("theme.dark", "Switch to Dark theme", AppearanceScheme::Dark),
        (
            "theme.light",
            "Switch to Light theme",
            AppearanceScheme::Light,
        ),
        (
            "theme.system",
            "Follow System theme",
            AppearanceScheme::System,
        ),
    ];
    for (id, label, scheme) in schemes {
        all.push(cmd(
            id,
            "Appearance",
            label,
            None,
            None,
            UiMessage::SetAppearanceScheme(scheme),
        ));
    }

    all.push(cmd(
        "downloads.offline",
        "Downloads",
        if state.config.downloads.offline_mode {
            "Turn Offline mode off"
        } else {
            "Turn Offline mode on"
        },
        None,
        None,
        UiMessage::ToggleOfflineMode(!state.config.downloads.offline_mode),
    ));

    if state.account.signed_in {
        all.push(cmd(
            "playlist.create",
            "Library",
            "Create new playlist",
            None,
            None,
            UiMessage::OpenCreatePlaylistModal,
        ));
    } else {
        all.push(cmd(
            "account.signin",
            "Account",
            "Sign in to YouTube Music",
            None,
            None,
            UiMessage::OpenSignInModal,
        ));
    }

    // Add pinned items to palette for instant jump
    for pin in &state.pins {
        all.push(cmd(
            &format!("pin.{}", pin.id),
            "Pinned",
            &pin.title,
            if pin.subtitle.is_empty() {
                None
            } else {
                Some(pin.subtitle.clone())
            },
            None,
            UiMessage::OpenBrowse(pin.browse.clone()),
        ));
    }

    let q = ytmusic_core::fold_search(&state.command_palette_query);
    let matched: Vec<PaletteCommand<UiMessage>> = if q.is_empty() {
        all
    } else {
        all.into_iter()
            .filter(|c| {
                ytmusic_core::fold_search(&c.label).contains(&q)
                    || ytmusic_core::fold_search(&c.group).contains(&q)
                    || c.detail
                        .as_deref()
                        .is_some_and(|d| ytmusic_core::fold_search(d).contains(&q))
            })
            .collect()
    };

    let total = matched.len();
    let capped = matched.into_iter().take(24).collect();
    (capped, total)
}

fn cmd(
    id: &str,
    group: &str,
    label: &str,
    detail: Option<String>,
    shortcut: Option<&str>,
    action: UiMessage,
) -> PaletteCommand<UiMessage> {
    PaletteCommand {
        id: id.to_string(),
        group: group.to_string(),
        label: label.to_string(),
        detail,
        shortcut: shortcut.map(ToString::to_string),
        action,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Palette, Seed};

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

    #[test]
    fn filtered_palette_commands_filters_and_caps_results() {
        let mut state = UiState::default();
        let (all, total_all) = filtered_palette_commands(&state);
        assert!(!all.is_empty());
        assert!(all.len() <= 24);
        assert!(total_all >= all.len());

        state.command_palette_query = "settings".to_owned();
        let (matched, total_matched) = filtered_palette_commands(&state);
        assert_eq!(matched.len(), total_matched);
        assert!(matched.iter().any(|c| c.id == "nav.settings"));
    }
}

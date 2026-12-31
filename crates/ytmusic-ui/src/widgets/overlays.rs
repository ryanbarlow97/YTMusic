//! Clean-room overlay and modal widgets for `ytmusic-ui`:
//!
//! - [`context_menu_overlay`]: Viewport-clamped floating frosted context menu
//!   with borderless hover rows, subtle dividers, danger styling, optional
//!   subtitles, and checkmarks.
//! - [`modal_dialog_overlay`]: Centered opaque elevated modal dialogs over a
//!   dimmed scrim (`Confirm`, `CreatePlaylist`, `RenamePlaylist`,
//!   `AddToPlaylist`, `SignIn`, and `CompanionPairing`).
//! - [`command_palette_overlay`]: Keyboard-driven frosted command palette with
//!   accent focus hairline, stable ID selection preservation across live
//!   updates, borderless keycaps, and result-cap summary footer.
//! - [`shortcut_sheet_overlay`]: Two-column opaque keyboard shortcut
//!   cheat-sheet modal using unified borderless [`key_cap`] badges.

use crate::icons;
use crate::image_cache::ImageCache;
use crate::theme::{
    FONT_BOLD, FONT_MEDIUM, FONT_SEMIBOLD, Palette, contrast_ratio, oklch_to_color,
};
use crate::widgets::controls::segmented_buttons;
use crate::widgets::frost::{Frost, frosted};
use crate::widgets::pointer_moves::pointer_moves;
use crate::widgets::scroll_bar;
use crate::widgets::smooth_scroll::smooth;
use iced::advanced::widget::Id;
use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, scroll_to};
use iced::advanced::widget::operation::{Operation, Outcome, Scrollable};
use iced::widget::{
    button, center, column, container, image, mouse_area, opaque, pin, row, rule, scrollable,
    space, stack, text, text_input,
};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Font, Length, Padding, Rectangle,
    Shadow, Theme, Vector, mouse,
};
use ytmusic_core::{PlaylistOption, best_thumbnail, fold_search};

/// Stable widget ID for focusing the command palette query input on open.
pub const COMMAND_PALETTE_INPUT_ID: &str = "ytmusic-command-palette-input";
const COMMAND_PALETTE_LIST_ID: &str = "ytmusic-command-palette-list";
const COMMAND_PALETTE_ROW_ID: &str = "ytmusic-command-palette-row";
/// Stable widget ID for focusing the playlist title input in playlist modals.
pub const MODAL_PLAYLIST_TITLE_INPUT_ID: &str = "ytmusic-modal-playlist-title-input";
/// Stable widget ID for focusing the filter input in the Add-to-Playlist modal.
pub const MODAL_PLAYLIST_FILTER_INPUT_ID: &str = "ytmusic-modal-playlist-filter-input";
/// Stable widget ID for focusing the cookie/cURL paste field in the Sign-In modal.
pub const MODAL_SIGN_IN_COOKIE_INPUT_ID: &str = "ytmusic-modal-sign-in-cookie-input";

const MODAL_SCRIM: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.50);
const COMMAND_PALETTE_SCRIM: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.48);
const MENU_WIDTH: f32 = 244.0;
const MENU_PADDING: f32 = 6.0;
const MENU_RADIUS: f32 = 14.0;
const MENU_VIEWPORT_MARGIN: f32 = 8.0;
const ADD_TO_PLAYLIST_MAX_HEIGHT: f32 = 340.0;
const COMMAND_PALETTE_MAX_HEIGHT: f32 = 428.0;

const FONT_MONO_BOLD: Font = FONT_BOLD;

// ---------------------------------------------------------------------------
// 1. Context Menu
// ---------------------------------------------------------------------------

/// A single row or visual divider inside [`context_menu_overlay`].
#[derive(Clone)]
pub enum MenuEntry<M> {
    Action {
        label: String,
        subtitle: Option<String>,
        danger: bool,
        checked: bool,
        on_press: M,
    },
    Separator,
}

/// Renders a floating frosted-glass context menu over a full-window transparent
/// dismiss backdrop, clamped inside `(viewport_w, viewport_h)` so it never
/// overflows off-screen.
#[allow(clippy::too_many_arguments)]
pub fn context_menu_overlay<'a, M: Clone + 'a>(
    title: Option<&'a str>,
    entries: Vec<MenuEntry<M>>,
    anchor_x: f32,
    anchor_y: f32,
    viewport_w: f32,
    viewport_h: f32,
    palette: Palette,
    on_close: M,
) -> Element<'a, M> {
    let clean_title = title.map(str::trim).filter(|s| !s.is_empty());
    let any_checked = entries
        .iter()
        .any(|entry| matches!(entry, MenuEntry::Action { checked: true, .. }));

    let vw = sanitize_positive(viewport_w);
    let vh = sanitize_positive(viewport_h);

    let effective_width = if vw > MENU_VIEWPORT_MARGIN * 2.0 + 40.0 {
        MENU_WIDTH.min(vw - MENU_VIEWPORT_MARGIN * 2.0)
    } else {
        MENU_WIDTH
    };

    let estimated_height = estimate_menu_height(clean_title.is_some(), &entries);
    let max_menu_height = if vh > MENU_VIEWPORT_MARGIN * 2.0 + 40.0 {
        (vh - MENU_VIEWPORT_MARGIN * 2.0).max(120.0)
    } else {
        480.0
    };
    let clamped_height = estimated_height.min(max_menu_height);

    let (origin_x, origin_y) = clamp_menu_origin(
        anchor_x,
        anchor_y,
        effective_width,
        clamped_height,
        vw,
        vh,
        MENU_VIEWPORT_MARGIN,
    );

    let mut header_items: Vec<Element<'a, M>> = Vec::new();
    if let Some(heading) = clean_title {
        header_items.push(
            container(
                text(heading)
                    .size(11.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.ink3)
                    .wrapping(text::Wrapping::WordOrGlyph),
            )
            .padding(Padding {
                top: 6.0,
                right: 10.0,
                bottom: 6.0,
                left: 10.0,
            })
            .width(Length::Fill)
            .into(),
        );
        header_items.push(
            container(divider_alpha(palette, 0.14))
                .padding(Padding {
                    top: 2.0,
                    right: 4.0,
                    bottom: 6.0,
                    left: 4.0,
                })
                .into(),
        );
    }

    let mut rows: Vec<Element<'a, M>> = Vec::with_capacity(entries.len());
    let mut has_action = false;
    let mut pending_separator = false;

    for entry in entries {
        match entry {
            MenuEntry::Separator => {
                if has_action {
                    pending_separator = true;
                }
            }
            MenuEntry::Action {
                label,
                subtitle,
                danger,
                checked,
                on_press,
            } => {
                if pending_separator {
                    rows.push(
                        container(divider_alpha(palette, 0.14))
                            .padding(Padding {
                                top: 6.0,
                                right: 4.0,
                                bottom: 6.0,
                                left: 4.0,
                            })
                            .into(),
                    );
                    pending_separator = false;
                }
                has_action = true;

                let label_color = if danger { palette.danger } else { palette.ink };
                let subtitle_color = if danger {
                    palette.danger.scale_alpha(0.78)
                } else {
                    palette.ink3
                };
                let check_color = if danger { palette.danger } else { palette.ink2 };

                let clean_subtitle = subtitle.filter(|s| !s.trim().is_empty());
                let has_subtitle = clean_subtitle.is_some();

                let mut text_col = column![
                    text(label)
                        .size(14.0)
                        .font(FONT_MEDIUM)
                        .color(label_color)
                        .wrapping(text::Wrapping::WordOrGlyph),
                ]
                .spacing(2.0)
                .width(Length::Fill);

                if let Some(sub) = clean_subtitle {
                    text_col = text_col.push(
                        text(sub)
                            .size(12.0)
                            .color(subtitle_color)
                            .wrapping(text::Wrapping::WordOrGlyph),
                    );
                }

                let mut item_row = row![].spacing(11.0).align_y(Alignment::Center);
                if any_checked {
                    let check_slot: Element<'a, M> = if checked {
                        container(icons::CHECK.bold().at(16.0, check_color))
                            .width(Length::Fixed(16.0))
                            .align_x(Alignment::Center)
                            .into()
                    } else {
                        space().width(Length::Fixed(16.0)).into()
                    };
                    item_row = item_row.push(check_slot);
                }
                item_row = item_row.push(text_col);

                let row_btn = if has_subtitle {
                    button(item_row)
                        .width(Length::Fill)
                        .padding([7.0, 10.0])
                        .style(menu_item_button_style(palette, danger))
                        .on_press(on_press)
                } else {
                    button(
                        container(item_row)
                            .width(Length::Fill)
                            .height(Length::Fill)
                            .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .height(Length::Fixed(34.0))
                    .padding([0.0, 10.0])
                    .style(menu_item_button_style(palette, danger))
                    .on_press(on_press)
                };

                rows.push(row_btn.into());
            }
        }
    }

    if !has_action {
        rows.push(
            container(text("No actions available").size(13.0).color(palette.ink3))
                .padding([8.0, 10.0])
                .width(Length::Fill)
                .into(),
        );
    }

    // The scroll bar is at the very edge of the menu
    let entries_list = column(rows)
        .spacing(0.0)
        .padding(Padding::ZERO.right(MENU_PADDING))
        .width(Length::Fill);
    let entries_body: Element<'a, M> = if estimated_height > max_menu_height {
        let header_h = if clean_title.is_some() { 34.0 } else { 0.0 };
        let list_max = (max_menu_height - header_h - 14.0).max(80.0);
        container(smooth(
            scrollable(entries_list)
                .width(Length::Fill)
                .height(Length::Shrink)
                .direction(scroll_bar::beside())
                .style(scroll_bar::style(palette)),
        ))
        .max_height(list_max)
        .width(Length::Fill)
        .into()
    } else {
        entries_list.into()
    };

    let header = column(header_items)
        .padding(Padding::ZERO.right(MENU_PADDING))
        .width(Length::Fill);
    let mut card_col = column![header].width(Length::Fill);
    card_col = card_col.push(entries_body);

    let menu_card = container(card_col)
        .width(Length::Fixed(effective_width))
        .padding(Padding::new(MENU_PADDING).right(0.0));
    let glass = Frost::new(palette, MENU_RADIUS)
        .tint(palette.raise, 0.82)
        .blur(40.0, 1.6);
    let menu_card = frosted(glass, menu_card);

    let backdrop = transparent_backdrop(on_close);
    let positioned = pin(opaque(menu_card)).x(origin_x).y(origin_y);

    stack![backdrop, positioned]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// 2. Modal Dialogs
// ---------------------------------------------------------------------------

/// Who can see a new playlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Privacy {
    Private,
    Unlisted,
    Public,
}

/// The one that is chosen, and what another choice does.
type PrivacyChoice<M> = (Privacy, fn(Privacy) -> M);

impl Privacy {
    const ALL: [Self; 3] = [Self::Private, Self::Unlisted, Self::Public];

    fn label(self) -> &'static str {
        match self {
            Self::Private => "Only you",
            Self::Unlisted => "Anyone with the link",
            Self::Public => "Everyone",
        }
    }

    /// What YouTube calls it.
    pub fn status(self) -> &'static str {
        match self {
            Self::Private => "PRIVATE",
            Self::Unlisted => "UNLISTED",
            Self::Public => "PUBLIC",
        }
    }
}

/// Active modal dialog state rendered by [`modal_dialog_overlay`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModalKind {
    Confirm {
        title: String,
        body: String,
        confirm_label: String,
        danger: bool,
    },
    CreatePlaylist {
        title: String,
        description: String,
        privacy: Privacy,
        /// The songs to put in it.
        video_ids: Vec<String>,
        busy: bool,
        error: Option<String>,
    },
    RenamePlaylist {
        playlist_id: String,
        title: String,
        description: String,
        busy: bool,
        error: Option<String>,
    },
    AddToPlaylist {
        track_title: String,
        video_id: String,
        filter: String,
        options: Vec<PlaylistOption>,
        loading: bool,
        error: Option<String>,
    },
    SignIn {
        cookie_input: String,
        detected_browsers: Vec<(usize, String)>,
        webview_supported: bool,
        show_advanced: bool,
        busy: bool,
        error: Option<String>,
    },
    CompanionPairing {
        app_id: String,
        app_name: String,
        app_version: String,
        code: String,
    },
}

/// Action wiring for every interactive control in [`modal_dialog_overlay`].
///
/// Uses function pointers for parameterized events so callers can pass `Message`
/// enum variant constructors or non-capturing closures directly without boxing.
#[derive(Clone)]
pub struct ModalCallbacks<M> {
    /// Dismiss the active modal (backdrop click, close `X`, Cancel / Done buttons).
    pub on_close: M,
    /// Primary confirmation action for [`ModalKind::Confirm`].
    pub on_confirm: M,
    /// Playlist title text changed in `CreatePlaylist` or `RenamePlaylist`.
    pub on_playlist_title_change: fn(String) -> M,
    /// Playlist description text changed in `CreatePlaylist` or `RenamePlaylist`.
    pub on_playlist_description_change: fn(String) -> M,
    /// Another choice of who can see it in `CreatePlaylist`.
    pub on_playlist_privacy_change: fn(Privacy) -> M,
    /// Submit action for `CreatePlaylist` or `RenamePlaylist`.
    pub on_playlist_submit: M,
    /// Filter query text changed in `AddToPlaylist`.
    pub on_playlist_filter_change: fn(String) -> M,
    /// Toggle track membership in `AddToPlaylist`:
    /// `(video_id, playlist_id, should_add)` where `should_add == !currently_contains`.
    pub on_toggle_playlist: fn(String, String, bool) -> M,
    /// Optional `"New playlist"` shortcut inside `AddToPlaylist`.
    pub on_new_playlist: Option<M>,
    /// Cookie / cURL text changed in `SignIn`.
    pub on_cookie_input_change: fn(String) -> M,
    /// Submit manual Cookie / cURL header in `SignIn`.
    pub on_cookie_submit: M,
    /// One-click browser cookie import by browser index from `detected_browsers`.
    pub on_import_browser: fn(usize) -> M,
    /// Launch embedded WebView Google Sign-In flow.
    pub on_webview_sign_in: M,
    /// Toggle visibility of advanced / fallback sign-in options in `SignIn`.
    pub on_toggle_advanced: M,
    /// Approve remote pairing request in `CompanionPairing`.
    pub on_pairing_allow: M,
    /// Deny remote pairing request in `CompanionPairing` (also used for backdrop / `X`).
    pub on_pairing_deny: M,
}

/// Renders a centered frosted-glass modal dialog over a dimmed scrim.
pub fn modal_dialog_overlay<'a, M: Clone + 'a>(
    modal: &'a ModalKind,
    images: &'a ImageCache,
    palette: Palette,
    callbacks: ModalCallbacks<M>,
) -> Element<'a, M> {
    let backdrop_dismiss = match modal {
        ModalKind::CompanionPairing { .. } => callbacks.on_pairing_deny.clone(),
        _ => callbacks.on_close.clone(),
    };

    let dialog_card: Element<'a, M> = match modal {
        ModalKind::Confirm {
            title,
            body,
            confirm_label,
            danger,
        } => confirm_modal(
            title,
            body,
            confirm_label,
            *danger,
            palette,
            callbacks.on_close,
            callbacks.on_confirm,
        ),
        ModalKind::CreatePlaylist {
            title,
            description,
            privacy,
            video_ids: _,
            busy,
            error,
        } => playlist_form_modal(
            "New playlist",
            "Create playlist",
            "Creating…",
            title,
            description,
            Some((*privacy, callbacks.on_playlist_privacy_change)),
            *busy,
            error.as_deref(),
            palette,
            callbacks.on_close,
            callbacks.on_playlist_title_change,
            callbacks.on_playlist_description_change,
            callbacks.on_playlist_submit,
        ),
        ModalKind::RenamePlaylist {
            playlist_id: _,
            title,
            description,
            busy,
            error,
        } => playlist_form_modal(
            "Edit playlist",
            "Save changes",
            "Saving…",
            title,
            description,
            None,
            *busy,
            error.as_deref(),
            palette,
            callbacks.on_close,
            callbacks.on_playlist_title_change,
            callbacks.on_playlist_description_change,
            callbacks.on_playlist_submit,
        ),
        ModalKind::AddToPlaylist {
            track_title,
            video_id,
            filter,
            options,
            loading,
            error,
        } => add_to_playlist_modal(
            track_title,
            video_id,
            filter,
            options,
            *loading,
            error.as_deref(),
            images,
            palette,
            callbacks.on_close,
            callbacks.on_playlist_filter_change,
            callbacks.on_toggle_playlist,
            callbacks.on_new_playlist,
        ),
        ModalKind::SignIn {
            cookie_input,
            detected_browsers,
            webview_supported,
            show_advanced,
            busy,
            error,
        } => sign_in_modal(
            cookie_input,
            detected_browsers,
            *webview_supported,
            *show_advanced,
            *busy,
            error.as_deref(),
            palette,
            callbacks.on_close,
            callbacks.on_import_browser,
            callbacks.on_webview_sign_in,
            callbacks.on_toggle_advanced,
            callbacks.on_cookie_input_change,
            callbacks.on_cookie_submit,
        ),
        ModalKind::CompanionPairing {
            app_id,
            app_name,
            app_version,
            code,
        } => companion_pairing_modal(
            app_id,
            app_name,
            app_version,
            code,
            palette,
            callbacks.on_pairing_allow,
            callbacks.on_pairing_deny,
        ),
    };

    let backdrop = dimmed_backdrop(backdrop_dismiss);
    let centered = center(opaque(dialog_card)).padding(24.0);

    stack![backdrop, centered]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn confirm_modal<'a, M: Clone + 'a>(
    title: &'a str,
    body: &'a str,
    confirm_label: &'a str,
    danger: bool,
    palette: Palette,
    on_close: M,
    on_confirm: M,
) -> Element<'a, M> {
    let header_icon = if danger {
        Some(icons::WARNING_CIRCLE.fill().at(18.0, palette.danger).into())
    } else {
        None
    };

    let header = modal_header(title, None, header_icon, palette, on_close.clone());

    let body_text = text(body)
        .size(14.0)
        .line_height(1.45)
        .color(palette.ink2)
        .wrapping(text::Wrapping::WordOrGlyph);

    let cancel_btn = button(pill_label("Cancel"))
        .height(Length::Fixed(38.0))
        .padding([0.0, 18.0])
        .style(quiet_button_style(palette))
        .on_press(on_close);

    let confirm_btn: Element<'a, M> = if danger {
        button(pill_label(confirm_label))
            .height(Length::Fixed(38.0))
            .padding([0.0, 18.0])
            .style(danger_pill_button_style(palette))
            .on_press(on_confirm)
            .into()
    } else {
        button(pill_label(confirm_label))
            .height(Length::Fixed(38.0))
            .padding([0.0, 18.0])
            .style(primary_button_style(palette))
            .on_press(on_confirm)
            .into()
    };

    let footer = row![space::horizontal(), cancel_btn, confirm_btn]
        .spacing(8.0)
        .align_y(Alignment::Center);

    let content = column![header, body_text, footer]
        .spacing(16.0)
        .width(Length::Fill);

    container(content)
        .width(Length::Fixed(440.0))
        .padding(24.0)
        .style(move |_| opaque_modal_card_style(palette))
        .into()
}

#[allow(clippy::too_many_arguments)]
fn playlist_form_modal<'a, M: Clone + 'a>(
    heading: &'a str,
    submit_label: &'a str,
    busy_label: &'a str,
    title: &'a str,
    description: &'a str,
    privacy: Option<PrivacyChoice<M>>,
    busy: bool,
    error: Option<&'a str>,
    palette: Palette,
    on_close: M,
    on_title_change: fn(String) -> M,
    on_description_change: fn(String) -> M,
    on_submit: M,
) -> Element<'a, M> {
    let can_submit = !busy && !title.trim().is_empty();

    let header = modal_header(heading, None, None, palette, on_close.clone());

    let title_field = column![
        text("Name")
            .size(13.5)
            .font(FONT_MEDIUM)
            .color(palette.ink2),
        text_input("Playlist name", title)
            .id(MODAL_PLAYLIST_TITLE_INPUT_ID)
            .padding([10.0, 14.0])
            .size(14.0)
            .style(modal_text_input_style(palette))
            .on_input_maybe((!busy).then_some(on_title_change))
            .on_submit_maybe(can_submit.then(|| on_submit.clone())),
    ]
    .spacing(6.0)
    .width(Length::Fill);

    let desc_field = column![
        text("Description")
            .size(13.5)
            .font(FONT_MEDIUM)
            .color(palette.ink2),
        text_input("Add a short note about this playlist…", description)
            .padding([10.0, 14.0])
            .size(14.0)
            .style(modal_text_input_style(palette))
            .on_input_maybe((!busy).then_some(on_description_change))
            .on_submit_maybe(can_submit.then(|| on_submit.clone())),
    ]
    .spacing(6.0)
    .width(Length::Fill);

    let mut form = column![header, title_field, desc_field]
        .spacing(16.0)
        .width(Length::Fill);

    if let Some((chosen, on_change)) = privacy {
        let choices = Privacy::ALL.map(|privacy| {
            let is_on = privacy == chosen;
            let label = text(privacy.label())
                .size(13.0)
                .font(if is_on { FONT_SEMIBOLD } else { FONT_MEDIUM })
                .wrapping(text::Wrapping::None);
            (label.into(), is_on, on_change(privacy))
        });
        form = form.push(
            column![
                text("Who can see it")
                    .size(13.5)
                    .font(FONT_MEDIUM)
                    .color(palette.ink2),
                segmented_buttons(choices.into(), palette),
            ]
            .spacing(6.0),
        );
    }

    if let Some(err) = error.filter(|s| !s.trim().is_empty()) {
        form = form.push(error_banner(err, palette));
    }

    let cancel_btn = button(pill_label("Cancel"))
        .height(Length::Fixed(38.0))
        .padding([0.0, 18.0])
        .style(quiet_button_style(palette))
        .on_press(on_close);

    let primary_label = if busy { busy_label } else { submit_label };
    let submit_btn = button(pill_label(primary_label))
        .height(Length::Fixed(38.0))
        .padding([0.0, 18.0])
        .style(primary_button_style(palette))
        .on_press_maybe(can_submit.then_some(on_submit));

    let footer = row![space::horizontal(), cancel_btn, submit_btn]
        .spacing(8.0)
        .align_y(Alignment::Center);

    form = form.push(footer);

    container(form)
        .width(Length::Fixed(440.0))
        .padding(24.0)
        .style(move |_| opaque_modal_card_style(palette))
        .into()
}

#[allow(clippy::too_many_arguments)]
fn add_to_playlist_modal<'a, M: Clone + 'a>(
    track_title: &'a str,
    video_id: &'a str,
    filter: &'a str,
    options: &'a [PlaylistOption],
    loading: bool,
    error: Option<&'a str>,
    images: &'a ImageCache,
    palette: Palette,
    on_close: M,
    on_filter_change: fn(String) -> M,
    on_toggle_playlist: fn(String, String, bool) -> M,
    on_new_playlist: Option<M>,
) -> Element<'a, M> {
    let subtitle = (!track_title.trim().is_empty()).then_some(track_title);
    let header = modal_header(
        "Add to a playlist",
        subtitle,
        None,
        palette,
        on_close.clone(),
    );

    let filter_box = container(
        row![
            icons::MAGNIFYING_GLASS.at(15.0, palette.ink3),
            text_input("Find a playlist", filter)
                .id(MODAL_PLAYLIST_FILTER_INPUT_ID)
                .padding([8.0, 4.0])
                .size(14.0)
                .style(palette_search_input_style(palette))
                .on_input(on_filter_change),
        ]
        .spacing(8.0)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(38.0))
    .align_y(Alignment::Center)
    .padding(Padding {
        top: 0.0,
        right: 14.0,
        bottom: 0.0,
        left: 14.0,
    })
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    });

    let filtered = filter_playlist_options(options, filter);

    let mut rows: Vec<Element<'a, M>> = Vec::with_capacity(filtered.len() + 2);
    if let Some(new_msg) = on_new_playlist {
        let new_tile = container(icons::PLUS.at(18.0, palette.ink))
            .width(Length::Fixed(40.0))
            .height(Length::Fixed(40.0))
            .center(Length::Fixed(40.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.raise2)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 8.0.into(),
                },
                ..container::Style::default()
            });

        let new_row = button(
            row![
                new_tile,
                text("New playlist")
                    .size(14.0)
                    .font(FONT_MEDIUM)
                    .color(palette.ink)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(12.0)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([6.0, 8.0])
        .style(playlist_row_button_style(palette, false))
        .on_press(new_msg);

        rows.push(new_row.into());
    }

    if loading && options.is_empty() {
        rows.push(
            container(
                text("Loading your playlists")
                    .size(13.5)
                    .color(palette.ink2),
            )
            .padding([12.0, 8.0])
            .width(Length::Fill)
            .into(),
        );
    } else if filtered.is_empty() {
        rows.push(
            container(text("No matching playlists").size(13.5).color(palette.ink2))
                .padding([12.0, 8.0])
                .width(Length::Fill)
                .into(),
        );
    } else {
        for opt in filtered {
            let thumb = playlist_thumbnail(opt, images, palette);

            let label = text(opt.title.as_str())
                .size(14.0)
                .font(FONT_MEDIUM)
                .color(palette.ink)
                .width(Length::Fill)
                .wrapping(text::Wrapping::WordOrGlyph);

            let mut row_items = row![thumb, label].spacing(12.0).align_y(Alignment::Center);

            if opt.contains {
                row_items = row_items.push(
                    container(icons::CHECK.bold().at(16.0, palette.accent))
                        .width(Length::Fixed(20.0))
                        .align_x(Alignment::Center),
                );
            }

            let toggle_msg = on_toggle_playlist(video_id.to_owned(), opt.id.clone(), !opt.contains);

            let row_btn = button(row_items)
                .width(Length::Fill)
                .padding([6.0, 8.0])
                .style(playlist_row_button_style(palette, opt.contains))
                .on_press(toggle_msg);

            rows.push(row_btn.into());
        }
    }

    let list_body: Element<'a, M> = container(smooth(
        scrollable(column(rows).spacing(0.0).width(Length::Fill))
            .width(Length::Fill)
            .height(Length::Shrink)
            .direction(scroll_bar::beside())
            .style(scroll_bar::style(palette)),
    ))
    .max_height(ADD_TO_PLAYLIST_MAX_HEIGHT)
    .width(Length::Fill)
    .into();

    let mut content = column![header, filter_box]
        .spacing(16.0)
        .width(Length::Fill);

    if let Some(err) = error.filter(|s| !s.trim().is_empty()) {
        content = content.push(error_banner(err, palette));
    }

    content = content.push(list_body);

    let done_btn = button(pill_label("Done"))
        .height(Length::Fixed(38.0))
        .padding([0.0, 18.0])
        .style(primary_button_style(palette))
        .on_press(on_close);

    let footer = row![space::horizontal(), done_btn]
        .spacing(8.0)
        .align_y(Alignment::Center);
    content = content.push(footer);

    container(content)
        .width(Length::Fixed(440.0))
        .padding(24.0)
        .style(move |_| opaque_modal_card_style(palette))
        .into()
}

#[allow(clippy::too_many_arguments)]
fn sign_in_modal<'a, M: Clone + 'a>(
    cookie_input: &'a str,
    detected_browsers: &'a [(usize, String)],
    webview_supported: bool,
    show_advanced: bool,
    busy: bool,
    error: Option<&'a str>,
    palette: Palette,
    on_close: M,
    on_import_browser: fn(usize) -> M,
    on_webview_sign_in: M,
    on_toggle_advanced: M,
    on_cookie_input_change: fn(String) -> M,
    on_cookie_submit: M,
) -> Element<'a, M> {
    let forced_manual = !webview_supported && detected_browsers.is_empty();
    let advanced_visible = show_advanced || forced_manual;
    let modal_width: f32 = if advanced_visible { 480.0 } else { 420.0 };

    let header = modal_header_sized(
        "Sign in to YouTube Music",
        Some("Sync your library, playlists, likes, and recommendations."),
        None,
        20.0,
        palette,
        on_close.clone(),
    );

    let mut content = column![header].spacing(16.0).width(Length::Fill);

    if webview_supported {
        if busy {
            let status_bg_alpha: f32 = if palette.dark { 0.06 } else { 0.05 };
            let badge = container(icons::ARROW_SQUARE_OUT.at(16.0, palette.accent))
                .width(Length::Fixed(36.0))
                .height(Length::Fixed(36.0))
                .center(Length::Fixed(36.0))
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.accent.scale_alpha(0.16))),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: 18.0_f32.into(),
                    },
                    ..container::Style::default()
                });

            let status_copy = column![
                text("Complete sign-in in the Google window…")
                    .size(14.5)
                    .font(FONT_BOLD)
                    .color(palette.ink)
                    .wrapping(text::Wrapping::WordOrGlyph),
                text("This window will update and close automatically once you're signed in.")
                    .size(13.0)
                    .line_height(1.4)
                    .color(palette.ink2)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(4.0)
            .width(Length::Fill);

            let status_card = container(
                row![badge, status_copy]
                    .spacing(14.0)
                    .align_y(Alignment::Center)
                    .width(Length::Fill),
            )
            .width(Length::Fill)
            .padding(18.0)
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(status_bg_alpha))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 14.0_f32.into(),
                },
                ..container::Style::default()
            });

            content = content.push(status_card);
        } else {
            let webview_btn = button(center(
                row![
                    icons::ARROW_SQUARE_OUT.at(16.0, palette.well),
                    text("Sign in with Google")
                        .size(14.5)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(9.0)
                .align_y(Alignment::Center),
            ))
            .width(Length::Fill)
            .height(Length::Fixed(42.0))
            .padding([0.0, 20.0])
            .style(primary_button_style_radius(palette, 21.0))
            .on_press(on_webview_sign_in);

            content = content.push(webview_btn);
        }
    } else if !detected_browsers.is_empty() {
        let browser_hint = if busy {
            "Importing your YouTube Music session…"
        } else {
            "Import your active music.youtube.com session from an installed browser."
        };
        let browser_section = column![
            text("Import from your browser")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .color(palette.ink),
            text(browser_hint)
                .size(12.5)
                .color(palette.ink3)
                .wrapping(text::Wrapping::WordOrGlyph),
            sign_in_browser_chips(detected_browsers, busy, palette, on_import_browser),
        ]
        .spacing(8.0)
        .width(Length::Fill);

        content = content.push(browser_section);
    } else {
        content = content.push(
            text("No browser session was detected on this system. Sign in manually below.")
                .size(13.0)
                .line_height(1.4)
                .color(palette.ink2)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }

    if let Some(err) = error.filter(|s| !s.trim().is_empty()) {
        content = content.push(error_banner(err, palette));
    }

    let can_submit_cookie = !busy && !cookie_input.trim().is_empty();

    let mut advanced_block = column![].spacing(12.0).width(Length::Fill);

    if !forced_manual {
        let toggle_content = if show_advanced {
            row![
                text("Hide other options")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None),
                icons::CARET_UP.at(13.0, palette.ink3),
            ]
            .spacing(5.0)
            .align_y(Alignment::Center)
        } else {
            row![
                text("Other sign-in options")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None),
                icons::CARET_DOWN.at(13.0, palette.ink3),
            ]
            .spacing(5.0)
            .align_y(Alignment::Center)
        };

        let toggle_row = container(
            button(toggle_content)
                .padding([4.0, 8.0])
                .style(subtle_toggle_button_style(palette))
                .on_press(on_toggle_advanced),
        )
        .width(Length::Fill)
        .align_x(Alignment::Center);

        advanced_block = advanced_block.push(toggle_row);
    }

    if advanced_visible {
        advanced_block = advanced_block.push(divider_alpha(palette, 0.08));

        let mut drawer_items = column![].spacing(14.0).width(Length::Fill);

        if webview_supported && !detected_browsers.is_empty() {
            let browser_fallback = column![
                text("Import from browser")
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.ink2),
                sign_in_browser_chips(detected_browsers, busy, palette, on_import_browser),
            ]
            .spacing(8.0)
            .width(Length::Fill);

            drawer_items = drawer_items.push(browser_fallback);
        }

        let cookie_section = column![
            text("Manual cookie / cURL")
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .color(palette.ink2),
            text("Paste a Cookie header or 'Copy as cURL' from music.youtube.com developer tools.")
                .size(12.0)
                .color(palette.ink3)
                .wrapping(text::Wrapping::WordOrGlyph),
            text_input(
                "SAPISID=… or curl 'https://music.youtube.com/…' -H 'cookie: …'",
                cookie_input,
            )
            .id(MODAL_SIGN_IN_COOKIE_INPUT_ID)
            .padding([10.0, 14.0])
            .size(13.0)
            .font(Font::MONOSPACE)
            .style(modal_text_input_style(palette))
            .on_input_maybe((!busy).then_some(on_cookie_input_change))
            .on_submit_maybe(can_submit_cookie.then(|| on_cookie_submit.clone())),
        ]
        .spacing(6.0)
        .width(Length::Fill);

        drawer_items = drawer_items.push(cookie_section);
        advanced_block = advanced_block.push(drawer_items);
    }

    content = content.push(advanced_block);

    let cancel_btn = button(pill_label("Cancel"))
        .height(Length::Fixed(38.0))
        .padding([0.0, 18.0])
        .style(quiet_button_style(palette))
        .on_press(on_close);

    let footer = if advanced_visible {
        let submit_label = if busy { "Signing in…" } else { "Sign in" };
        let submit_btn = button(pill_label(submit_label))
            .height(Length::Fixed(38.0))
            .padding([0.0, 22.0])
            .style(primary_button_style(palette))
            .on_press_maybe(can_submit_cookie.then_some(on_cookie_submit));

        row![space::horizontal(), cancel_btn, submit_btn]
            .spacing(8.0)
            .align_y(Alignment::Center)
    } else {
        row![space::horizontal(), cancel_btn]
            .spacing(8.0)
            .align_y(Alignment::Center)
    };

    content = content.push(footer);

    container(content)
        .width(Length::Fixed(modal_width))
        .padding(24.0)
        .style(move |_| opaque_modal_card_style(palette))
        .into()
}

fn sign_in_browser_chips<'a, M: Clone + 'a>(
    detected_browsers: &'a [(usize, String)],
    busy: bool,
    palette: Palette,
    on_import_browser: fn(usize) -> M,
) -> Element<'a, M> {
    let mut browser_btns: Vec<Element<'a, M>> = Vec::with_capacity(detected_browsers.len());
    for (idx, name) in detected_browsers {
        let btn = button(
            container(
                row![
                    icons::KEY.at(14.0, palette.ink2),
                    text(name.as_str())
                        .size(13.5)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(7.0)
                .align_y(Alignment::Center),
            )
            .height(Length::Fill)
            .align_y(Alignment::Center),
        )
        .height(Length::Fixed(34.0))
        .padding([0.0, 14.0])
        .style(browser_chip_button_style(palette))
        .on_press_maybe((!busy).then(|| on_import_browser(*idx)));

        browser_btns.push(btn.into());
    }

    row(browser_btns)
        .spacing(8.0)
        .width(Length::Fill)
        .wrap()
        .vertical_spacing(8.0)
        .into()
}

fn companion_pairing_modal<'a, M: Clone + 'a>(
    app_id: &'a str,
    app_name: &'a str,
    app_version: &'a str,
    code: &'a str,
    palette: Palette,
    on_allow: M,
    on_deny: M,
) -> Element<'a, M> {
    let header = modal_header(
        "Pair remote device",
        Some("A companion client is requesting remote control access."),
        None,
        palette,
        on_deny.clone(),
    );

    let mut app_title_row = row![
        text(app_name)
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .color(palette.ink)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);

    let clean_ver = app_version.trim();
    if !clean_ver.is_empty() {
        let ver_text = if clean_ver.starts_with('v') || clean_ver.starts_with('V') {
            clean_ver.to_owned()
        } else {
            format!("v{clean_ver}")
        };
        app_title_row = app_title_row.push(
            container(
                text(ver_text)
                    .size(11.5)
                    .font(FONT_MEDIUM)
                    .color(palette.ink2),
            )
            .padding([2.0, 8.0])
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.10))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 999.0.into(),
                },
                ..container::Style::default()
            }),
        );
    }

    let app_card = container(
        column![
            app_title_row,
            text(app_id)
                .size(12.0)
                .font(Font::MONOSPACE)
                .color(palette.ink3)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(4.0)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([12.0, 14.0])
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.ink.scale_alpha(0.06))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 12.0.into(),
        },
        ..container::Style::default()
    });

    let instruction = text(
        "Confirm that this 4-digit pairing code matches the code displayed on the remote device:",
    )
    .size(13.5)
    .line_height(1.4)
    .color(palette.ink2)
    .wrapping(text::Wrapping::WordOrGlyph);

    let display_chars: Vec<char> = if code.trim().is_empty() {
        vec!['-', '-', '-', '-']
    } else {
        code.trim().chars().collect()
    };

    let mut digit_tiles: Vec<Element<'a, M>> = Vec::with_capacity(display_chars.len());
    for ch in display_chars {
        let tile = container(
            text(ch.to_string())
                .size(28.0)
                .font(FONT_MONO_BOLD)
                .color(palette.ink),
        )
        .center_x(Length::Fixed(52.0))
        .center_y(Length::Fixed(58.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.ink.scale_alpha(0.09))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 12.0.into(),
            },
            ..container::Style::default()
        });
        digit_tiles.push(tile.into());
    }

    let code_row = container(row(digit_tiles).spacing(10.0).align_y(Alignment::Center))
        .width(Length::Fill)
        .align_x(Alignment::Center)
        .padding([6.0, 0.0]);

    let deny_btn = button(pill_label("Deny"))
        .height(Length::Fixed(38.0))
        .padding([0.0, 20.0])
        .style(secondary_button_style(palette))
        .on_press(on_deny);

    let allow_btn = button(pill_label("Allow"))
        .height(Length::Fixed(38.0))
        .padding([0.0, 24.0])
        .style(primary_button_style(palette))
        .on_press(on_allow);

    let footer = row![space::horizontal(), deny_btn, allow_btn]
        .spacing(8.0)
        .align_y(Alignment::Center);

    let content = column![header, app_card, instruction, code_row, footer]
        .spacing(16.0)
        .width(Length::Fill);

    container(content)
        .width(Length::Fixed(440.0))
        .padding(24.0)
        .style(move |_| opaque_modal_card_style(palette))
        .into()
}

// ---------------------------------------------------------------------------
// 3. Command Palette
// ---------------------------------------------------------------------------

/// A single executable command entry shown inside [`command_palette_overlay`].
#[derive(Clone)]
pub struct PaletteCommand<M> {
    /// Stable command identifier used to preserve keyboard/pointer selection across live ticks.
    pub id: String,
    pub group: String,
    pub label: String,
    pub detail: Option<String>,
    pub shortcut: Option<String>,
    pub action: M,
}

/// Renders a keyboard-first command palette overlay with stable `selected_id`
/// highlighting, shortcut keycaps, capped result summary footer, and empty state.
#[allow(clippy::too_many_arguments)]
pub fn command_palette_overlay<'a, M: Clone + 'a>(
    query: &'a str,
    commands: Vec<PaletteCommand<M>>,
    selected_id: Option<&'a str>,
    total_matches: usize,
    palette: Palette,
    on_query_change: impl Fn(String) -> M + 'a,
    on_hover: impl Fn(String) -> M + 'a,
    on_run: impl Fn(String) -> M + 'a,
    on_close: M,
) -> Element<'a, M> {
    let shown_count = commands.len();
    let resolved_selected = resolve_selected_command_id(&commands, selected_id).map(str::to_owned);
    let run_selected = resolved_selected.clone().map(&on_run);

    let close_btn = button(center(icons::X.at(16.0, palette.ink2)))
        .width(Length::Fixed(36.0))
        .height(Length::Fixed(36.0))
        .padding(0.0)
        .style(circular_icon_button_style(palette))
        .on_press(on_close.clone());

    let search_bar = container(
        row![
            icons::MAGNIFYING_GLASS.at(18.0, palette.ink2),
            text_input("Jump to a page, preset, playlist or action…", query)
                .id(COMMAND_PALETTE_INPUT_ID)
                .padding([12.0, 4.0])
                .size(16.0)
                .font(FONT_MEDIUM)
                .style(palette_search_input_style(palette))
                .on_input(on_query_change)
                .on_submit_maybe(run_selected),
            close_btn,
        ]
        .spacing(12.0)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(56.0))
    .align_y(Alignment::Center)
    .padding(Padding {
        top: 0.0,
        right: 10.0,
        bottom: 0.0,
        left: 18.0,
    })
    .width(Length::Fill);

    let results_body: Element<'a, M> = if commands.is_empty() {
        let empty_msg = if query.trim().is_empty() {
            "No matching commands.".to_owned()
        } else {
            format!("Nothing matches “{}”.", query.trim())
        };
        container(
            text(empty_msg)
                .size(14.0)
                .color(palette.ink2)
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .width(Length::Fill)
        .padding([24.0, 12.0])
        .align_x(Alignment::Center)
        .into()
    } else {
        let mut items: Vec<Element<'a, M>> = Vec::with_capacity(commands.len());

        for cmd in commands {
            let is_selected = resolved_selected.as_deref() == Some(cmd.id.as_str());
            let icon_color = if is_selected {
                palette.accent
            } else {
                palette.ink2
            };

            let icon_el = container(command_palette_icon(&cmd.id, &cmd.group, icon_color))
                .width(Length::Fixed(18.0))
                .align_x(Alignment::Center);

            let clean_detail = cmd.detail.filter(|d| !d.trim().is_empty());
            let has_detail = clean_detail.is_some();

            let mut text_col = column![
                text(cmd.label)
                    .size(14.5)
                    .font(FONT_SEMIBOLD)
                    .color(palette.ink)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(2.0)
            .width(Length::Fill);

            if let Some(detail) = clean_detail {
                text_col = text_col.push(
                    text(detail)
                        .size(12.5)
                        .color(palette.ink2)
                        .wrapping(text::Wrapping::WordOrGlyph),
                );
            }

            let mut row_content = row![icon_el, text_col]
                .spacing(12.0)
                .align_y(Alignment::Center);

            let group_clean = cmd.group.trim();
            if !group_clean.is_empty() {
                row_content = row_content.push(
                    text(group_clean.to_owned())
                        .size(12.0)
                        .font(FONT_MEDIUM)
                        .color(palette.ink3)
                        .wrapping(text::Wrapping::None),
                );
            }

            if let Some(shortcut) = cmd.shortcut.filter(|s| !s.trim().is_empty()) {
                row_content = row_content.push(palette_shortcut_badges_owned(&shortcut, palette));
            }

            let row_btn = if has_detail {
                button(row_content)
                    .width(Length::Fill)
                    .padding([6.0, 12.0])
                    .style(palette_row_button_style(palette, is_selected))
                    .on_press(on_run(cmd.id.clone()))
            } else {
                button(
                    container(row_content)
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .height(Length::Fixed(44.0))
                .padding([0.0, 12.0])
                .style(palette_row_button_style(palette, is_selected))
                .on_press(on_run(cmd.id.clone()))
            };

            let interactive_row: Element<'a, M> = if is_selected {
                container(row_btn).id(COMMAND_PALETTE_ROW_ID).into()
            } else {
                pointer_moves(row_btn, on_hover(cmd.id))
            };

            items.push(interactive_row);
        }

        container(smooth(
            scrollable(
                column(items)
                    .spacing(0.0)
                    .padding(Padding::from(8.0))
                    .width(Length::Fill),
            )
            .id(COMMAND_PALETTE_LIST_ID)
            .width(Length::Fill)
            .height(Length::Shrink)
            .direction(scroll_bar::beside())
            .style(scroll_bar::style(palette)),
        ))
        .max_height(COMMAND_PALETTE_MAX_HEIGHT)
        .width(Length::Fill)
        .into()
    };

    let effective_total = total_matches.max(shown_count);
    let summary_text = if shown_count < effective_total {
        format!("Showing {shown_count} of {effective_total} actions — type to search")
    } else if effective_total == 1 {
        "1 action".to_owned()
    } else {
        format!("{effective_total} actions")
    };

    let footer = container(
        row![
            text(summary_text).size(12.0).color(palette.ink3),
            space::horizontal(),
            row![
                palette_key_cap("↑↓", palette),
                text("Navigate").size(12.0).color(palette.ink3),
                palette_key_cap("↵", palette),
                text("Run").size(12.0).color(palette.ink3),
                palette_key_cap("Esc", palette),
                text("Close").size(12.0).color(palette.ink3),
            ]
            .spacing(6.0)
            .align_y(Alignment::Center),
        ]
        .spacing(12.0)
        .align_y(Alignment::Center),
    )
    .padding([8.0, 16.0])
    .width(Length::Fill);

    let card = container(
        column![
            search_bar,
            accent_hairline(palette),
            results_body,
            divider_alpha(palette, 0.10),
            footer,
        ]
        .spacing(0.0)
        .width(Length::Fill),
    )
    .width(Length::Fixed(620.0))
    .clip(true);
    let glass = Frost::new(palette, 20.0)
        .tint(palette.raise, 0.9)
        .blur(36.0, 1.6);
    let card = frosted(glass, card);

    let backdrop = dimmed_backdrop_color(COMMAND_PALETTE_SCRIM, on_close);
    let positioned = container(opaque(card))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Start)
        .padding(Padding {
            top: 108.0,
            right: 24.0,
            bottom: 24.0,
            left: 24.0,
        });

    stack![backdrop, positioned]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn command_palette_icon<'a>(id: &str, group: &str, color: Color) -> iced::widget::Text<'a, Theme> {
    match id {
        "playback.toggle" => icons::PLAY.at(18.0, color),
        "playback.next" => icons::SKIP_FORWARD.at(18.0, color),
        "playback.prev" => icons::SKIP_BACK.at(18.0, color),
        "playback.shuffle" => icons::SHUFFLE.at(18.0, color),
        "playback.repeat" => icons::REPEAT.at(18.0, color),
        "playback.mute" => icons::SPEAKER_X.at(18.0, color),
        "playback.like" => icons::HEART.at(18.0, color),
        "view.stage" => icons::ARROWS_OUT_SIMPLE.at(18.0, color),
        "view.miniplayer" => icons::PICTURE_IN_PICTURE.at(18.0, color),
        "view.sound" => icons::FADERS_HORIZONTAL.at(18.0, color),
        "view.lyrics" => icons::MICROPHONE_STAGE.at(18.0, color),
        "view.queue" => icons::QUEUE.at(18.0, color),
        "view.shortcuts" => icons::KEYBOARD.at(18.0, color),
        "nav.home" => icons::HOUSE.at(18.0, color),
        "nav.explore" => icons::COMPASS.at(18.0, color),
        "nav.moods" => icons::MASK_HAPPY.at(18.0, color),
        "nav.new_releases" => icons::SPARKLE.at(18.0, color),
        "nav.charts" => icons::TREND_UP.at(18.0, color),
        "nav.library" => icons::BOOKS.at(18.0, color),
        "nav.listening" => icons::CHART_BAR.at(18.0, color),
        "nav.downloads" => icons::DOWNLOAD_SIMPLE.at(18.0, color),
        "nav.history" => icons::CLOCK_COUNTER_CLOCKWISE.at(18.0, color),
        "nav.settings" => icons::GEAR_SIX.at(18.0, color),
        "theme.dark" => icons::MOON.at(18.0, color),
        "theme.light" => icons::SUN.at(18.0, color),
        "theme.system" => icons::MONITOR.at(18.0, color),
        "downloads.offline" => icons::CLOUD_SLASH.at(18.0, color),
        "playlist.create" => icons::PLUS.at(18.0, color),
        "account.signin" => icons::SIGN_IN.at(18.0, color),
        _ if id.starts_with("pin.") => icons::PUSH_PIN.at(18.0, color),
        _ if id.starts_with("dl.") || id.starts_with("downloads.") => {
            icons::DOWNLOAD_SIMPLE.at(18.0, color)
        }
        _ if id.starts_with("eq.") || id.starts_with("sound.") => {
            icons::FADERS_HORIZONTAL.at(18.0, color)
        }
        _ if id.starts_with("sleep.") => icons::MOON.at(18.0, color),
        _ if id.starts_with("lib.") => icons::BOOKS.at(18.0, color),
        _ => match group.trim() {
            "Playback" => icons::PLAY.at(18.0, color),
            "Downloads" => icons::DOWNLOAD_SIMPLE.at(18.0, color),
            "Sound" => icons::FADERS_HORIZONTAL.at(18.0, color),
            "Pinned" => icons::PUSH_PIN.at(18.0, color),
            "Library" => icons::BOOKS.at(18.0, color),
            "Navigate" | "Go to" => icons::COMPASS.at(18.0, color),
            "Appearance" => icons::SPARKLE.at(18.0, color),
            "Help" => icons::KEYBOARD.at(18.0, color),
            _ => icons::CARET_RIGHT.at(18.0, color),
        },
    }
}

// ---------------------------------------------------------------------------
// 4. Keyboard Shortcut Sheet
// ---------------------------------------------------------------------------

struct ShortcutItem {
    keys: &'static [&'static str],
    description: &'static str,
}

const PLAYBACK_SHORTCUTS: &[ShortcutItem] = &[
    ShortcutItem {
        keys: &["Space"],
        description: "Play or pause",
    },
    ShortcutItem {
        keys: &["Ctrl", "←"],
        description: "Previous track",
    },
    ShortcutItem {
        keys: &["Ctrl", "→"],
        description: "Next track",
    },
    ShortcutItem {
        keys: &["Shift", "←"],
        description: "Back 10 seconds",
    },
    ShortcutItem {
        keys: &["Shift", "→"],
        description: "Forward 10 seconds",
    },
    ShortcutItem {
        keys: &["Ctrl", "↑"],
        description: "Volume up",
    },
    ShortcutItem {
        keys: &["Ctrl", "↓"],
        description: "Volume down",
    },
    ShortcutItem {
        keys: &["M"],
        description: "Mute",
    },
    ShortcutItem {
        keys: &["S"],
        description: "Shuffle",
    },
    ShortcutItem {
        keys: &["R"],
        description: "Repeat",
    },
    ShortcutItem {
        keys: &["Alt", "L"],
        description: "Like this track",
    },
    ShortcutItem {
        keys: &["["],
        description: "Loop start",
    },
    ShortcutItem {
        keys: &["]"],
        description: "Loop end",
    },
    ShortcutItem {
        keys: &["\\"],
        description: "Clear loop",
    },
];

const NAVIGATION_SHORTCUTS: &[ShortcutItem] = &[
    ShortcutItem {
        keys: &["Ctrl", "K"],
        description: "Search",
    },
    ShortcutItem {
        keys: &["Ctrl", "P"],
        description: "Command palette",
    },
    ShortcutItem {
        keys: &["Ctrl", "F"],
        description: "Filter this page",
    },
    ShortcutItem {
        keys: &["Alt", "←"],
        description: "Back",
    },
    ShortcutItem {
        keys: &["Alt", "→"],
        description: "Forward",
    },
    ShortcutItem {
        keys: &["Alt", "Home"],
        description: "Home",
    },
    ShortcutItem {
        keys: &["P"],
        description: "Now playing",
    },
    ShortcutItem {
        keys: &["Q"],
        description: "Up next",
    },
    ShortcutItem {
        keys: &["L"],
        description: "Lyrics",
    },
    ShortcutItem {
        keys: &["F"],
        description: "Full screen player",
    },
    ShortcutItem {
        keys: &["Shift", "F"],
        description: "Fill the screen",
    },
    ShortcutItem {
        keys: &["E"],
        description: "Sound and sleep timer",
    },
    ShortcutItem {
        keys: &["Ctrl", ","],
        description: "Settings",
    },
    ShortcutItem {
        keys: &["?"],
        description: "This list",
    },
];

/// Renders a two-column opaque elevated keyboard shortcut cheat-sheet modal with
/// unified borderless [`key_cap`] styling.
pub fn shortcut_sheet_overlay<'a, M: Clone + 'a>(palette: Palette, on_close: M) -> Element<'a, M> {
    let header = container(modal_header_sized(
        "Keyboard shortcuts",
        None,
        None,
        24.0,
        palette,
        on_close.clone(),
    ))
    .padding(Padding {
        top: 24.0,
        right: 28.0,
        bottom: 16.0,
        left: 28.0,
    })
    .width(Length::Fill);

    let columns = row![
        shortcut_section("Playback", PLAYBACK_SHORTCUTS, palette),
        shortcut_section("Getting around", NAVIGATION_SHORTCUTS, palette),
    ];
    let grid = container(columns.spacing(36.0).width(Length::Fill))
        .padding(Padding {
            top: 20.0,
            right: 28.0,
            bottom: 28.0,
            left: 28.0,
        })
        .width(Length::Fill);

    let scrollable_grid = container(smooth(
        scrollable(grid)
            .width(Length::Fill)
            .height(Length::Shrink)
            .direction(scroll_bar::beside())
            .style(scroll_bar::style(palette)),
    ))
    .max_height(560.0)
    .width(Length::Fill);

    let card = container(
        column![header, divider_alpha(palette, 0.08), scrollable_grid]
            .spacing(0.0)
            .width(Length::Fill),
    )
    .width(Length::Fixed(820.0))
    .clip(true)
    .style(move |_| opaque_modal_card_style(palette));

    let backdrop = dimmed_backdrop(on_close);
    let centered = center(opaque(card)).padding(24.0);

    stack![backdrop, centered]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn shortcut_section<'a, M: 'a>(
    title: &'static str,
    items: &'static [ShortcutItem],
    palette: Palette,
) -> Element<'a, M> {
    let mut rows: Vec<Element<'a, M>> = Vec::with_capacity(items.len());

    for item in items {
        let mut caps: Vec<Element<'a, M>> = Vec::with_capacity(item.keys.len());
        for &key in item.keys {
            caps.push(sheet_key_cap(key, palette));
        }

        let line = container(
            row![
                text(item.description)
                    .size(14.0)
                    .color(palette.ink2)
                    .width(Length::Fill)
                    .wrapping(text::Wrapping::WordOrGlyph),
                row(caps).spacing(4.0).align_y(Alignment::Center),
            ]
            .spacing(12.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .height(Length::Fixed(32.0))
        .align_y(Alignment::Center)
        .width(Length::Fill);

        rows.push(line.into());
    }

    column![
        text(title)
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .color(palette.ink),
        column(rows).spacing(0.0).width(Length::Fill),
    ]
    .spacing(8.0)
    .width(Length::Fill)
    .into()
}

// ---------------------------------------------------------------------------
// 5. Shared Keycap & Overlay Helpers
// ---------------------------------------------------------------------------

/// Renders a unified borderless keyboard keycap badge (`palette.ink @ 0.10`).
pub fn key_cap<'a, M: 'a>(label: impl text::IntoFragment<'a>, palette: Palette) -> Element<'a, M> {
    container(
        text(label)
            .size(11.5)
            .font(FONT_SEMIBOLD)
            .color(palette.ink2)
            .wrapping(text::Wrapping::None),
    )
    .align_x(Alignment::Center)
    .padding([2.0, 7.0])
    .style(move |_| key_cap_style(palette))
    .into()
}

fn palette_key_cap<'a, M: 'a>(
    label: impl text::IntoFragment<'a>,
    palette: Palette,
) -> Element<'a, M> {
    container(
        text(label)
            .size(11.5)
            .font(FONT_SEMIBOLD)
            .color(palette.ink2)
            .wrapping(text::Wrapping::None),
    )
    .align_x(Alignment::Center)
    .padding([1.5, 6.0])
    .style(move |_| container::Style {
        text_color: Some(palette.ink2),
        background: Some(Background::Color(palette.ink.scale_alpha(0.15))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 5.0.into(),
        },
        shadow: Shadow::default(),
        ..container::Style::default()
    })
    .into()
}

fn sheet_key_cap<'a, M: 'a>(
    label: impl text::IntoFragment<'a>,
    palette: Palette,
) -> Element<'a, M> {
    container(
        text(label)
            .size(12.0)
            .font(FONT_SEMIBOLD)
            .color(palette.ink)
            .wrapping(text::Wrapping::None),
    )
    .align_x(Alignment::Center)
    .padding([2.0, 7.0])
    .style(move |_| container::Style {
        text_color: Some(palette.ink),
        background: Some(Background::Color(palette.raise2)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 4.0.into(),
        },
        shadow: Shadow::default(),
        ..container::Style::default()
    })
    .into()
}

/// Renders a shortcut chord string such as `"Ctrl+K"` or `"Shift+N"` as a
/// horizontal strip of unified [`key_cap`] badges.
pub fn shortcut_badges<'a, M: 'a>(shortcut: &'a str, palette: Palette) -> Element<'a, M> {
    let parts = split_shortcut_keys(shortcut);
    let mut caps: Vec<Element<'a, M>> = Vec::with_capacity(parts.len());
    for part in parts {
        caps.push(key_cap(part, palette));
    }
    row(caps).spacing(4.0).align_y(Alignment::Center).into()
}

fn palette_shortcut_badges_owned<'a, M: 'a>(shortcut: &str, palette: Palette) -> Element<'a, M> {
    let parts = split_shortcut_keys(shortcut);
    let mut caps: Vec<Element<'a, M>> = Vec::with_capacity(parts.len());
    for part in parts {
        caps.push(palette_key_cap(part.to_owned(), palette));
    }
    row(caps).spacing(4.0).align_y(Alignment::Center).into()
}

fn pill_label<'a, M: 'a>(label: impl text::IntoFragment<'a>) -> Element<'a, M> {
    container(
        text(label)
            .size(14.0)
            .font(FONT_SEMIBOLD)
            .wrapping(text::Wrapping::None),
    )
    .height(Length::Fill)
    .align_y(Alignment::Center)
    .into()
}

fn modal_header<'a, M: Clone + 'a>(
    title: &'a str,
    subtitle: Option<&'a str>,
    leading_icon: Option<Element<'a, M>>,
    palette: Palette,
    on_close: M,
) -> Element<'a, M> {
    modal_header_sized(title, subtitle, leading_icon, 22.0, palette, on_close)
}

fn modal_header_sized<'a, M: Clone + 'a>(
    title: &'a str,
    subtitle: Option<&'a str>,
    leading_icon: Option<Element<'a, M>>,
    title_size: f32,
    palette: Palette,
    on_close: M,
) -> Element<'a, M> {
    let mut title_row = row![].spacing(10.0).align_y(Alignment::Center);
    if let Some(icon) = leading_icon {
        title_row = title_row.push(icon);
    }
    title_row = title_row.push(
        text(title)
            .size(title_size)
            .font(FONT_BOLD)
            .color(palette.ink)
            .wrapping(text::Wrapping::WordOrGlyph),
    );

    let mut left_col = column![title_row].spacing(2.0).width(Length::Fill);
    if let Some(sub) = subtitle.filter(|s| !s.trim().is_empty()) {
        left_col = left_col.push(
            text(sub)
                .size(13.5)
                .color(palette.ink2)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }

    let close_btn = button(center(icons::X.at(18.0, palette.ink2)))
        .width(Length::Fixed(36.0))
        .height(Length::Fixed(36.0))
        .padding(0.0)
        .style(circular_icon_button_style(palette))
        .on_press(on_close);

    row![left_col, close_btn]
        .spacing(12.0)
        .align_y(Alignment::Start)
        .width(Length::Fill)
        .into()
}

fn error_banner<'a, M: 'a>(message: &'a str, palette: Palette) -> Element<'a, M> {
    let bg_alpha = if palette.dark { 0.14 } else { 0.10 };
    container(
        row![
            icons::WARNING_CIRCLE.fill().at(15.0, palette.danger),
            text(message)
                .size(13.0)
                .color(palette.danger)
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill),
        ]
        .spacing(8.0)
        .align_y(Alignment::Center),
    )
    .padding([10.0, 12.0])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.danger.scale_alpha(bg_alpha))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn playlist_thumbnail<'a, M: 'a>(
    option: &PlaylistOption,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, M> {
    let cached_handle = best_thumbnail(&option.thumbs, 80)
        .and_then(|url| images.get(url))
        .or_else(|| option.thumbs.iter().find_map(|t| images.get(&t.url)));

    if let Some(handle) = cached_handle {
        image::Image::new(handle.clone())
            .width(Length::Fixed(40.0))
            .height(Length::Fixed(40.0))
            .content_fit(ContentFit::Cover)
            .border_radius(8.0)
            .into()
    } else {
        container(icons::QUEUE.at(18.0, palette.ink3))
            .width(Length::Fixed(40.0))
            .height(Length::Fixed(40.0))
            .center(Length::Fixed(40.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(palette.raise2)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 8.0.into(),
                },
                ..container::Style::default()
            })
            .into()
    }
}

fn divider_alpha<'a, M: 'a>(palette: Palette, alpha: f32) -> Element<'a, M> {
    rule::horizontal(1.0)
        .style(move |_| rule::Style {
            color: palette.ink.scale_alpha(alpha),
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        })
        .into()
}

fn accent_hairline<'a, M: 'a>(palette: Palette) -> Element<'a, M> {
    rule::horizontal(2.0)
        .style(move |_| rule::Style {
            color: palette.accent,
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        })
        .into()
}

fn dimmed_backdrop<'a, M: Clone + 'a>(on_close: M) -> Element<'a, M> {
    dimmed_backdrop_color(MODAL_SCRIM, on_close)
}

fn dimmed_backdrop_color<'a, M: Clone + 'a>(color: Color, on_close: M) -> Element<'a, M> {
    let scrim = container(space())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            ..container::Style::default()
        });

    mouse_area(scrim)
        .on_press(on_close)
        .interaction(mouse::Interaction::Idle)
        .into()
}

fn transparent_backdrop<'a, M: Clone + 'a>(on_close: M) -> Element<'a, M> {
    let layer = container(space()).width(Length::Fill).height(Length::Fill);

    mouse_area(layer)
        .on_press(on_close.clone())
        .on_right_press(on_close)
        .interaction(mouse::Interaction::Idle)
        .into()
}

// ---------------------------------------------------------------------------
// 6. Pure Layout, Filtering & Selection Helpers
// ---------------------------------------------------------------------------

#[inline]
fn sanitize_positive(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

#[inline]
fn sanitize_coord(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

/// Estimates the floating context menu height so vertical clamping keeps the
/// full menu inside the viewport.
fn estimate_menu_height<M>(has_title: bool, entries: &[MenuEntry<M>]) -> f32 {
    let mut h = 12.0_f32; // top + bottom outer padding
    if has_title {
        h += 34.0;
    }

    let mut has_action = false;
    let mut pending_separator = false;

    for entry in entries {
        match entry {
            MenuEntry::Separator => {
                if has_action {
                    pending_separator = true;
                }
            }
            MenuEntry::Action { subtitle, .. } => {
                if pending_separator {
                    h += 13.0;
                    pending_separator = false;
                }
                has_action = true;
                h += if subtitle
                    .as_deref()
                    .is_some_and(|sub| !sub.trim().is_empty())
                {
                    50.0
                } else {
                    34.0
                };
            }
        }
    }

    if !has_action {
        h += 34.0;
    }

    h
}

/// Computes the clamped `(x, y)` origin for a floating context menu, flipping
/// cleanly when near the right or bottom viewport edge and never overflowing.
fn clamp_menu_origin(
    anchor_x: f32,
    anchor_y: f32,
    menu_w: f32,
    menu_h: f32,
    viewport_w: f32,
    viewport_h: f32,
    margin: f32,
) -> (f32, f32) {
    let ax = sanitize_coord(anchor_x);
    let ay = sanitize_coord(anchor_y);
    let mw = sanitize_positive(menu_w);
    let mh = sanitize_positive(menu_h);
    let vw = sanitize_positive(viewport_w);
    let vh = sanitize_positive(viewport_h);
    let pad = sanitize_positive(margin);

    let x = if vw <= 1.0 {
        ax.max(pad)
    } else {
        let min_x = if vw >= mw + pad * 2.0 { pad } else { 0.0 };
        let max_x = (vw - mw - min_x).max(0.0);
        let preferred = if ax + mw + pad > vw && ax - mw >= min_x {
            ax - mw
        } else {
            ax
        };
        preferred.clamp(min_x, max_x)
    };

    let y = if vh <= 1.0 {
        ay.max(pad)
    } else {
        let min_y = if vh >= mh + pad * 2.0 { pad } else { 0.0 };
        let max_y = (vh - mh - min_y).max(0.0);
        let preferred = if ay + mh + pad > vh && ay - mh >= min_y {
            ay - mh
        } else {
            ay
        };
        preferred.clamp(min_y, max_y)
    };

    (x, y)
}

/// Filters `AddToPlaylist` options using case- and diacritic-insensitive search.
fn filter_playlist_options<'a>(
    options: &'a [PlaylistOption],
    filter: &str,
) -> Vec<&'a PlaylistOption> {
    let needle = fold_search(filter);
    options
        .iter()
        .filter(|opt| needle.is_empty() || fold_search(&opt.title).contains(&needle))
        .collect()
}

/// The command `by` places after the selected one, going round at the ends.
pub fn next_command_id<M>(
    commands: &[PaletteCommand<M>],
    selected_id: Option<&str>,
    by: isize,
) -> Option<String> {
    let count = commands.len();
    let selected = resolve_selected_command_id(commands, selected_id)?;
    let at = commands.iter().position(|cmd| cmd.id == selected)?;
    let to = (at as isize + by).rem_euclid(count as isize) as usize;
    Some(commands[to].id.clone())
}

/// Scrolls the command palette just as far as the selected command needs.
#[derive(Default)]
pub struct RevealSelectedCommand {
    /// Where the list is, and how far it is scrolled.
    list: Option<(Rectangle, f32)>,
    row: Option<Rectangle>,
}

impl RevealSelectedCommand {
    fn offset(&self) -> Option<f32> {
        /// As much as there is around the rows.
        const MARGIN: f32 = 8.0;
        let ((list, scrolled), row) = self.list.zip(self.row)?;
        let top = row.y - list.y - MARGIN;
        let bottom = row.y + row.height - list.y + MARGIN;
        if top < scrolled {
            Some(top.max(0.0))
        } else if bottom > scrolled + list.height {
            Some(bottom - list.height)
        } else {
            None
        }
    }
}

impl<T: 'static> Operation<T> for RevealSelectedCommand {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&Id::new(COMMAND_PALETTE_ROW_ID)) {
            self.row = Some(bounds);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _content: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        if id == Some(&Id::new(COMMAND_PALETTE_LIST_ID)) {
            self.list = Some((bounds, translation.y));
        }
    }

    fn finish(&self) -> Outcome<T> {
        self.offset().map_or(Outcome::None, |y| {
            Outcome::Chain(Box::new(scroll_to(
                Id::new(COMMAND_PALETTE_LIST_ID),
                AbsoluteOffset {
                    x: None,
                    y: Some(y),
                },
            )))
        })
    }
}

/// Resolves the highlighted command ID, keeping `selected_id` pinned across
/// live list reorders/insertions and falling back to the first item only if
/// the previously selected ID is absent.
fn resolve_selected_command_id<'a, M>(
    commands: &'a [PaletteCommand<M>],
    selected_id: Option<&'a str>,
) -> Option<&'a str> {
    selected_id
        .filter(|id| commands.iter().any(|cmd| cmd.id == *id))
        .or_else(|| commands.first().map(|cmd| cmd.id.as_str()))
}

/// Splits a shortcut chord string (e.g. `"Ctrl+Shift+P"`, `"Ctrl++"`, `"Space"`)
/// into individual keycap labels without splitting a literal `"+"` key.
fn split_shortcut_keys(raw: &str) -> Vec<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed == "+" {
        return vec!["+"];
    }

    let mut keys = Vec::new();
    let bytes = trimmed.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'+' {
            let part = trimmed[start..i].trim();
            if !part.is_empty() {
                keys.push(part);
            }
            let rest = trimmed[i + 1..].trim();
            if rest == "+" {
                keys.push("+");
                return keys;
            }
            start = i + 1;
        }
        i += 1;
    }

    let tail = trimmed[start..].trim();
    if !tail.is_empty() {
        keys.push(tail);
    }

    keys
}

// ---------------------------------------------------------------------------
// 7. Widget Styling Helpers
// ---------------------------------------------------------------------------

fn floating_shadow(p: Palette) -> Shadow {
    if p.dark {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.54),
            offset: Vector::new(0.0, 18.0),
            blur_radius: 50.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.22),
            offset: Vector::new(0.0, 16.0),
            blur_radius: 44.0,
        }
    }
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

fn opaque_modal_card_style(p: Palette) -> container::Style {
    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(p.raise)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 20.0.into(),
        },
        shadow: floating_shadow(p),
        ..container::Style::default()
    }
}

fn circular_icon_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 18.0.into(),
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

fn menu_item_button_style(
    p: Palette,
    danger: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(0.13);
    let press_bg = p.ink.scale_alpha(0.19);
    let fg = if danger { p.danger } else { p.ink };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 9.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: fg,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(hover_bg)),
                text_color: fg,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(press_bg)),
                text_color: fg,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: if danger { fg.scale_alpha(0.45) } else { p.ink3 },
                border,
                ..button::Style::default()
            },
        }
    }
}

fn palette_row_button_style(
    p: Palette,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let wash = match status {
            button::Status::Pressed => 0.19,
            _ => 0.13,
        };
        // The pointer selects what it moves over, so only one row is ever marked
        button::Style {
            background: selected.then(|| Background::Color(p.ink.scale_alpha(wash))),
            text_color: p.ink,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 11.0.into(),
            },
            ..button::Style::default()
        }
    }
}

fn playlist_row_button_style(
    p: Palette,
    _contains: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(0.09);
    let press_bg = p.ink.scale_alpha(0.15);

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(hover_bg)),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(press_bg)),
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

fn primary_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    primary_button_style_radius(p, 19.0)
}

fn primary_button_style_radius(
    p: Palette,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = mix_color(p.ink, p.well, 0.14);
    let press_bg = mix_color(p.ink, p.well, 0.24);

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: radius.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.ink)),
                text_color: p.well,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(hover_bg)),
                text_color: p.well,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(press_bg)),
                text_color: p.well,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.45))),
                text_color: p.well.scale_alpha(0.65),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn subtle_toggle_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0_f32.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink3,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.06))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.11))),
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

fn quiet_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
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

fn secondary_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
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
                text_color: p.ink3,
                border,
                ..button::Style::default()
            },
        }
    }
}

fn danger_pill_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let on_danger = if contrast_ratio(p.danger, Color::WHITE) >= contrast_ratio(p.danger, p.well) {
        Color::WHITE
    } else {
        p.well
    };
    let danger_hover = if p.dark {
        oklch_to_color(0.74, 0.20, 24.0, 1.0)
    } else {
        oklch_to_color(0.44, 0.20, 26.0, 1.0)
    };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 19.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.danger)),
                text_color: on_danger,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(danger_hover)),
                text_color: on_danger,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.danger.scale_alpha(0.86))),
                text_color: on_danger,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.danger.scale_alpha(0.40))),
                text_color: on_danger.scale_alpha(0.55),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn browser_chip_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 17.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.10))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.18))),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(0.24))),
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

fn modal_text_input_style(p: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    let selection = p.accent.scale_alpha(0.32);

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        };
        let active = text_input::Style {
            background: Background::Color(p.ink.scale_alpha(0.09)),
            border,
            icon: p.ink3,
            placeholder: p.ink3,
            value: p.ink,
            selection,
        };

        match status {
            text_input::Status::Active => active,
            text_input::Status::Hovered => text_input::Style {
                background: Background::Color(p.ink.scale_alpha(0.13)),
                ..active
            },
            text_input::Status::Focused { .. } => text_input::Style {
                background: Background::Color(p.ink.scale_alpha(0.15)),
                ..active
            },
            text_input::Status::Disabled => text_input::Style {
                background: Background::Color(p.ink.scale_alpha(0.05)),
                value: p.ink3,
                placeholder: p.ink3.scale_alpha(0.70),
                ..active
            },
        }
    }
}

fn palette_search_input_style(
    p: Palette,
) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    let selection = p.accent.scale_alpha(0.32);

    move |_theme, status| text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        icon: p.ink3,
        placeholder: p.ink3,
        value: match status {
            text_input::Status::Disabled => p.ink3,
            _ => p.ink,
        },
        selection,
    }
}

fn key_cap_style(p: Palette) -> container::Style {
    container::Style {
        text_color: Some(p.ink2),
        background: Some(Background::Color(p.ink.scale_alpha(0.10))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 5.0.into(),
        },
        shadow: Shadow::default(),
        ..container::Style::default()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum TestMsg {
        Close,
        Confirm,
        Action(&'static str),
        Query(String),
        Select(String),
        Title(String),
        Desc(String),
        Privacy(Privacy),
        SubmitPlaylist,
        Filter(String),
        TogglePlaylist(String, String, bool),
        NewPlaylist,
        Cookie(String),
        SubmitCookie,
        ImportBrowser(usize),
        Webview,
        ToggleAdvanced,
        PairAllow,
        PairDeny,
    }

    fn test_callbacks() -> ModalCallbacks<TestMsg> {
        ModalCallbacks {
            on_close: TestMsg::Close,
            on_confirm: TestMsg::Confirm,
            on_playlist_title_change: TestMsg::Title,
            on_playlist_description_change: TestMsg::Desc,
            on_playlist_privacy_change: TestMsg::Privacy,
            on_playlist_submit: TestMsg::SubmitPlaylist,
            on_playlist_filter_change: TestMsg::Filter,
            on_toggle_playlist: TestMsg::TogglePlaylist,
            on_new_playlist: Some(TestMsg::NewPlaylist),
            on_cookie_input_change: TestMsg::Cookie,
            on_cookie_submit: TestMsg::SubmitCookie,
            on_import_browser: TestMsg::ImportBrowser,
            on_webview_sign_in: TestMsg::Webview,
            on_toggle_advanced: TestMsg::ToggleAdvanced,
            on_pairing_allow: TestMsg::PairAllow,
            on_pairing_deny: TestMsg::PairDeny,
        }
    }

    #[test]
    fn context_menu_clamping_stays_inside_viewport_bounds() {
        // Interior click stays at anchor.
        let (x, y) = clamp_menu_origin(400.0, 260.0, 256.0, 220.0, 1280.0, 800.0, 12.0);
        assert_eq!((x, y), (400.0, 260.0));

        // Near right & bottom edges flips left/up inside margins.
        let (x, y) = clamp_menu_origin(1240.0, 760.0, 256.0, 220.0, 1280.0, 800.0, 12.0);
        assert!(x >= 12.0 && x + 256.0 <= 1280.0 - 12.0);
        assert!(y >= 12.0 && y + 220.0 <= 800.0 - 12.0);

        // Negative or non-finite anchors clamp safely.
        let (x, y) = clamp_menu_origin(-40.0, f32::NAN, 256.0, 220.0, 1280.0, 800.0, 12.0);
        assert_eq!((x, y), (12.0, 12.0));

        // Tiny viewport smaller than menu clamps cleanly to origin without negative overflow.
        let (x, y) = clamp_menu_origin(150.0, 120.0, 256.0, 220.0, 180.0, 140.0, 12.0);
        assert_eq!((x, y), (0.0, 0.0));
    }

    #[test]
    fn menu_height_estimation_accounts_for_title_subtitles_and_separators() {
        let entries = vec![
            MenuEntry::Separator, // Leading separator ignored
            MenuEntry::Action {
                label: "Play next".into(),
                subtitle: Some("Queue immediately".into()),
                danger: false,
                checked: false,
                on_press: TestMsg::Action("next"),
            },
            MenuEntry::Separator,
            MenuEntry::Separator, // Duplicate separator collapsed
            MenuEntry::Action {
                label: "Remove".into(),
                subtitle: None,
                danger: true,
                checked: false,
                on_press: TestMsg::Action("remove"),
            },
            MenuEntry::Separator, // Trailing separator ignored
        ];
        // 12 (outer) + 34 (title) + 50 (subtitle action) + 13 (one separator) + 34 (plain action)
        assert_eq!(estimate_menu_height(true, &entries), 143.0);
        assert_eq!(estimate_menu_height(false, &entries), 109.0);
    }

    #[test]
    fn split_shortcut_keys_handles_compound_and_literal_plus() {
        assert_eq!(split_shortcut_keys("Space"), vec!["Space"]);
        assert_eq!(split_shortcut_keys("Ctrl+K"), vec!["Ctrl", "K"]);
        assert_eq!(
            split_shortcut_keys("Ctrl + Shift + P"),
            vec!["Ctrl", "Shift", "P"]
        );
        assert_eq!(split_shortcut_keys("+"), vec!["+"]);
        assert_eq!(split_shortcut_keys("Ctrl++"), vec!["Ctrl", "+"]);
        assert_eq!(split_shortcut_keys("Alt+←"), vec!["Alt", "←"]);
        assert_eq!(split_shortcut_keys("Ctrl+,"), vec!["Ctrl", ","]);
        assert!(split_shortcut_keys("   ").is_empty());
    }

    #[test]
    fn playlist_filter_matches_case_and_diacritic_insensitively() {
        let options = vec![
            PlaylistOption {
                id: "PL1".into(),
                title: "Café Chill".into(),
                thumbs: Vec::new(),
                contains: true,
            },
            PlaylistOption {
                id: "PL2".into(),
                title: "Workout Mix".into(),
                thumbs: Vec::new(),
                contains: false,
            },
        ];

        assert_eq!(filter_playlist_options(&options, "").len(), 2);
        let matches = filter_playlist_options(&options, "cafe");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].id, "PL1");
        assert!(filter_playlist_options(&options, "nonexistent").is_empty());
    }

    #[test]
    fn command_palette_selected_id_persists_across_live_insertions() {
        let commands = vec![
            PaletteCommand {
                id: "dl.pause".into(),
                group: "Downloads".into(),
                label: "Pause downloads".into(),
                detail: None,
                shortcut: None,
                action: TestMsg::Action("pause_dl"),
            },
            PaletteCommand {
                id: "playback.shuffle".into(),
                group: "Playback".into(),
                label: "Toggle shuffle".into(),
                detail: None,
                shortcut: Some("S".into()),
                action: TestMsg::Action("shuffle"),
            },
        ];

        // Previously selected ID shifted from index 0 to index 1 and stays pinned.
        assert_eq!(
            resolve_selected_command_id(&commands, Some("playback.shuffle")),
            Some("playback.shuffle")
        );

        // Disappeared ID falls back cleanly to first visible item.
        assert_eq!(
            resolve_selected_command_id(&commands, Some("stale.id")),
            Some("dl.pause")
        );

        // The arrow keys go round
        let shuffle = Some("playback.shuffle".to_owned());
        assert_eq!(next_command_id(&commands, None, 1), shuffle);
        assert_eq!(next_command_id(&commands, None, -1), shuffle);
        let first = next_command_id(&commands, Some("playback.shuffle"), 1);
        assert_eq!(first.as_deref(), Some("dl.pause"));

        // Empty list resolves to None.
        let empty: Vec<PaletteCommand<TestMsg>> = Vec::new();
        assert_eq!(resolve_selected_command_id(&empty, Some("stale.id")), None);
        assert_eq!(next_command_id(&empty, None, 1), None);
    }

    #[test]
    fn the_command_palette_scrolls_only_as_far_as_the_selected_row_needs() {
        let offset = |scrolled: f32, row: f32| {
            let list = Rectangle {
                x: 0.0,
                y: 100.0,
                width: 600.0,
                height: 300.0,
            };
            let row = Rectangle {
                y: 100.0 + row,
                height: 44.0,
                ..list
            };
            RevealSelectedCommand {
                list: Some((list, scrolled)),
                row: Some(row),
            }
            .offset()
        };
        assert_eq!(offset(0.0, 8.0), None);
        assert_eq!(offset(0.0, 248.0), None);
        assert_eq!(offset(0.0, 272.0), Some(24.0));
        assert_eq!(offset(500.0, 140.0), Some(132.0));
        assert_eq!(offset(500.0, 8.0), Some(0.0));
    }

    #[test]
    fn overlays_build_cleanly_across_all_variants_in_dark_and_light_modes() {
        let images = ImageCache::new();
        for dark in [true, false] {
            let palette = Palette::build(Seed::DEFAULT, dark);

            let _menu = context_menu_overlay(
                Some("Track actions"),
                vec![
                    MenuEntry::Action {
                        label: "Play next".into(),
                        subtitle: Some("Add to front of queue".into()),
                        danger: false,
                        checked: true,
                        on_press: TestMsg::Action("next"),
                    },
                    MenuEntry::Separator,
                    MenuEntry::Action {
                        label: "Delete playlist".into(),
                        subtitle: None,
                        danger: true,
                        checked: true,
                        on_press: TestMsg::Action("delete"),
                    },
                ],
                320.0,
                240.0,
                1280.0,
                800.0,
                palette,
                TestMsg::Close,
            );

            let modals = [
                ModalKind::Confirm {
                    title: "Delete playlist?".into(),
                    body: "This action cannot be undone.".into(),
                    confirm_label: "Delete".into(),
                    danger: true,
                },
                ModalKind::CreatePlaylist {
                    title: "Late Night".into(),
                    description: String::new(),
                    privacy: Privacy::Private,
                    video_ids: Vec::new(),
                    busy: true,
                    error: Some("Network offline".into()),
                },
                ModalKind::RenamePlaylist {
                    playlist_id: "PL123".into(),
                    title: "Renamed".into(),
                    description: "Updated note".into(),
                    busy: false,
                    error: None,
                },
                ModalKind::AddToPlaylist {
                    track_title: "Midnight City".into(),
                    video_id: "dX3k_QDnzHE".into(),
                    filter: "chill".into(),
                    options: vec![PlaylistOption {
                        id: "PL1".into(),
                        title: "Chill Vibes".into(),
                        thumbs: Vec::new(),
                        contains: true,
                    }],
                    loading: false,
                    error: None,
                },
                ModalKind::SignIn {
                    cookie_input: String::new(),
                    detected_browsers: vec![(0, "Firefox".into()), (1, "Chrome".into())],
                    webview_supported: true,
                    show_advanced: false,
                    busy: false,
                    error: None,
                },
                ModalKind::SignIn {
                    cookie_input: String::new(),
                    detected_browsers: vec![(0, "Firefox".into()), (1, "Chrome".into())],
                    webview_supported: true,
                    show_advanced: false,
                    busy: true,
                    error: None,
                },
                ModalKind::SignIn {
                    cookie_input: "SAPISID=test".into(),
                    detected_browsers: vec![(0, "Firefox".into()), (1, "Chrome".into())],
                    webview_supported: true,
                    show_advanced: true,
                    busy: false,
                    error: Some("Invalid cookie header".into()),
                },
                ModalKind::SignIn {
                    cookie_input: String::new(),
                    detected_browsers: vec![(0, "Firefox".into())],
                    webview_supported: false,
                    show_advanced: false,
                    busy: false,
                    error: None,
                },
                ModalKind::SignIn {
                    cookie_input: String::new(),
                    detected_browsers: vec![(0, "Firefox".into())],
                    webview_supported: false,
                    show_advanced: true,
                    busy: true,
                    error: None,
                },
                ModalKind::SignIn {
                    cookie_input: String::new(),
                    detected_browsers: Vec::new(),
                    webview_supported: false,
                    show_advanced: false,
                    busy: false,
                    error: None,
                },
                ModalKind::CompanionPairing {
                    app_id: "remote-ios-01".into(),
                    app_name: "Living Room Remote".into(),
                    app_version: "1.2.0".into(),
                    code: "4829".into(),
                },
            ];

            for modal in &modals {
                let _el = modal_dialog_overlay(modal, &images, palette, test_callbacks());
            }

            let _palette_view = command_palette_overlay(
                "shuf",
                vec![PaletteCommand {
                    id: "playback.shuffle".into(),
                    group: "Playback".into(),
                    label: "Toggle shuffle".into(),
                    detail: Some("Randomize upcoming queue".into()),
                    shortcut: Some("S".into()),
                    action: TestMsg::Action("shuffle"),
                }],
                Some("playback.shuffle"),
                14,
                palette,
                TestMsg::Query,
                TestMsg::Select,
                TestMsg::Select,
                TestMsg::Close,
            );

            let _empty_palette = command_palette_overlay(
                "zzz",
                Vec::new(),
                None,
                0,
                palette,
                TestMsg::Query,
                TestMsg::Select,
                TestMsg::Select,
                TestMsg::Close,
            );

            let _sheet = shortcut_sheet_overlay(palette, TestMsg::Close);
        }
    }

    #[test]
    fn overlay_surfaces_and_controls_match_design_tokens() {
        for dark in [true, false] {
            let p = Palette::build(Seed::DEFAULT, dark);
            let iced_theme = p.iced_theme();

            let menu_row = menu_item_button_style(p, false);
            let hovered_row = menu_row(&iced_theme, button::Status::Hovered);
            assert_eq!(hovered_row.border.width, 0.0);
            assert_eq!(hovered_row.border.radius.top_left, 9.0);
            assert_eq!(
                hovered_row.background,
                Some(Background::Color(p.ink.scale_alpha(0.13)))
            );

            let modal_card = opaque_modal_card_style(p);
            assert_eq!(modal_card.background, Some(Background::Color(p.raise)));
            assert_eq!(modal_card.border.width, 1.0);
            assert_eq!(modal_card.border.color, p.border);
            assert_eq!(modal_card.border.radius.top_left, 20.0);

            let field = modal_text_input_style(p)(&iced_theme, text_input::Status::Active);
            assert_eq!(field.border.width, 0.0);
            assert_eq!(field.border.radius.top_left, 10.0);
            assert_eq!(field.background, Background::Color(p.ink.scale_alpha(0.09)));

            let primary = primary_button_style(p)(&iced_theme, button::Status::Active);
            assert_eq!(primary.border.width, 0.0);
            assert_eq!(primary.border.radius.top_left, 19.0);
            assert_eq!(primary.background, Some(Background::Color(p.ink)));
            assert_eq!(primary.text_color, p.well);

            let primary_tall =
                primary_button_style_radius(p, 21.0)(&iced_theme, button::Status::Active);
            assert_eq!(primary_tall.border.width, 0.0);
            assert_eq!(primary_tall.border.radius.top_left, 21.0);
            assert_eq!(primary_tall.background, Some(Background::Color(p.ink)));
            assert_eq!(primary_tall.text_color, p.well);

            let toggle_active = subtle_toggle_button_style(p)(&iced_theme, button::Status::Active);
            assert_eq!(toggle_active.border.width, 0.0);
            assert_eq!(toggle_active.background, None);
            assert_eq!(toggle_active.text_color, p.ink3);

            let toggle_hover = subtle_toggle_button_style(p)(&iced_theme, button::Status::Hovered);
            assert_eq!(toggle_hover.text_color, p.ink);

            let secondary = secondary_button_style(p)(&iced_theme, button::Status::Active);
            assert_eq!(secondary.border.width, 0.0);
            assert_eq!(
                secondary.background,
                Some(Background::Color(p.ink.scale_alpha(0.12)))
            );
            assert_eq!(secondary.text_color, p.ink);

            let kbd = key_cap_style(p);
            assert_eq!(kbd.border.width, 0.0);
            assert_eq!(
                kbd.background,
                Some(Background::Color(p.ink.scale_alpha(0.10)))
            );
        }
    }
}

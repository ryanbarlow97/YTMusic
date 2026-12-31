//! Settings view (`views/settings.rs`) for `ytmusic-ui`.
//!
//! Renders an airy, single-column left-aligned open canvas (`max_width: 780px`)
//! matching Electron's `SettingsView.vue` + `SettingRow.vue`: `34px` ExtraBold
//! `"Settings"`, 7 horizontal underline tabs (`General`, `Look`, `Playback`,
//! `Downloads`, `Connections`, `Global shortcuts`, `About`) with a `2px` accent
//! bar riding flush on a `1px` `ink @ 0.14` full-width rule, completely open
//! borderless `SettingRow` rows with generous vertical breathing room and zero
//! horizontal lines between rows, sleek pill-in-pill segmented controls, and
//! `132px` bottom clearance above `PlayerDock`.

use iced::alignment::Vertical;
use iced::widget::{
    Column, Row, button, column, container, image, row, rule, scrollable, space, stack, text,
    text_input,
};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Font, Length, Padding, Theme, border,
};
use ytmusic_core::{
    AppearanceScheme, AudioQuality, DownloadQuality, EngineStatus, HotkeysSettings, SettingsTab,
    TrayIconStyle, UpdateInfo, VideoQuality,
};

use crate::icons;
use crate::state::{HotkeySlot, UiMessage, UiState};
use crate::theme::{self, FONT_BOLD, FONT_MEDIUM, FONT_SEMIBOLD, Palette};
use crate::views::home_browse::page_title;
use crate::widgets::controls::{keybind_chip, toggle_switch};

const REPO_URL: &str = "https://github.com/ryanbarlow97/YTMusic";
const FALLBACK_RELEASE_URL: &str = "https://github.com/ryanbarlow97/YTMusic/releases/latest";

const PAGE_PADDING: Padding = Padding {
    top: 28.0,
    right: 32.0,
    bottom: 132.0,
    left: 32.0,
};

const SETTINGS_TABS: [(SettingsTab, &str); 7] = [
    (SettingsTab::General, "General"),
    (SettingsTab::Look, "Look"),
    (SettingsTab::Playback, "Playback"),
    (SettingsTab::Downloads, "Downloads"),
    (SettingsTab::Integrations, "Connections"),
    (SettingsTab::Shortcuts, "Global shortcuts"),
    (SettingsTab::About, "About"),
];

const VIDEO_QUALITIES: [VideoQuality; 12] = [
    VideoQuality::Auto,
    VideoQuality::P4320,
    VideoQuality::P2880,
    VideoQuality::P2160,
    VideoQuality::P1440,
    VideoQuality::P1080,
    VideoQuality::P720,
    VideoQuality::P480,
    VideoQuality::P360,
    VideoQuality::P240,
    VideoQuality::P144,
    VideoQuality::Fitting,
];

/// Renders the Settings view for the selected `active_tab`.
pub fn settings_view<'a>(state: &'a UiState, active_tab: SettingsTab) -> Element<'a, UiMessage> {
    let p = state.palette;

    let heading = page_title(state, "Settings");

    let tabs = settings_tab_bar(active_tab, state.viewport_w, p);

    let tab_body: Element<'a, UiMessage> = match active_tab {
        SettingsTab::General => general_tab(state, p),
        SettingsTab::Look => look_tab(state, p),
        SettingsTab::Playback => playback_tab(state, p),
        SettingsTab::Downloads => downloads_tab(state, p),
        SettingsTab::Integrations => integrations_tab(state, p),
        SettingsTab::Shortcuts => shortcuts_tab(state, p),
        SettingsTab::About => about_tab(state, p),
    };

    let page = Column::new()
        .spacing(20.0)
        .width(Length::Fill)
        .max_width(780.0)
        .push(heading)
        .push(tabs)
        .push(tab_body);

    let padded = container(page).width(Length::Fill).padding(PAGE_PADDING);

    scrollable(padded)
        .width(Length::Fill)
        .height(Length::Fill)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(6.0)
                .margin(2.0)
                .scroller_width(6.0),
        ))
        .style(theme::subtle_scrollable_style(p))
        .into()
}

// ---------------------------------------------------------------------------
// Underline Tab Bar (15px SemiBold + 2px Accent Bar Flush on 1px ink@0.14 Rule)
// ---------------------------------------------------------------------------

fn settings_tab_bar<'a>(
    active_tab: SettingsTab,
    viewport_w: f32,
    p: Palette,
) -> Element<'a, UiMessage> {
    const TAB_BAR_HEIGHT: f32 = 40.0;

    let tab_spacing = if viewport_w >= 760.0 { 20.0 } else { 14.0 };
    let mut tabs_row = Row::new()
        .spacing(tab_spacing)
        .align_y(Vertical::Bottom)
        .width(Length::Fill)
        .height(Length::Fixed(TAB_BAR_HEIGHT));

    for (tab, label_text) in SETTINGS_TABS {
        let active = tab == active_tab;
        let label = container(
            text(label_text)
                .size(15.0)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        )
        .height(Length::Fixed(TAB_BAR_HEIGHT))
        .align_y(Vertical::Center)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 3.0,
            left: 0.0,
        });

        let tab_content: Element<'a, UiMessage> = if active {
            let accent_bar = container(space())
                .width(Length::Fill)
                .height(Length::Fixed(2.0))
                .style(move |_theme: &Theme| container::Style {
                    background: Some(Background::Color(p.accent)),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: 1.0.into(),
                    },
                    ..container::Style::default()
                });

            let bottom_indicator = container(accent_bar)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_y(Vertical::Bottom);

            stack![label, bottom_indicator].into()
        } else {
            label.into()
        };

        let tab_btn = button(tab_content)
            .height(Length::Fixed(TAB_BAR_HEIGHT))
            .padding(0.0)
            .style(underline_tab_style(p, active))
            .on_press(UiMessage::SelectSettingsTab(tab));

        tabs_row = tabs_row.push(tab_btn);
    }

    let bottom_rule = container(
        rule::horizontal(1.0).style(move |_theme: &Theme| rule::Style {
            color: p.ink.scale_alpha(0.14),
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        }),
    )
    .width(Length::Fill)
    .height(Length::Fixed(TAB_BAR_HEIGHT))
    .align_y(Vertical::Bottom);

    stack![bottom_rule, tabs_row]
        .width(Length::Fill)
        .height(Length::Fixed(TAB_BAR_HEIGHT))
        .into()
}

// ---------------------------------------------------------------------------
// 1. General Tab (Clean Open List Matching `elec_04_settings.png`)
// ---------------------------------------------------------------------------

fn general_tab<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let rows = Column::new()
        .spacing(2.0)
        .width(Length::Fill)
        .push(setting_row(
            "Keep playing in the tray when closed",
            "",
            toggle_switch(
                state.config.playback.hide_to_tray_on_close,
                false,
                p,
                UiMessage::ToggleHideToTray,
            ),
            false,
            p,
        ))
        .push(setting_row(
            "Show a notification when the track changes",
            "",
            toggle_switch(
                state.config.playback.notify_on_track_change,
                false,
                p,
                UiMessage::ToggleNotifyOnTrackChange,
            ),
            false,
            p,
        ))
        .push(setting_row(
            "Start when you log in",
            "",
            toggle_switch(
                state.config.playback.start_on_boot,
                false,
                p,
                UiMessage::ToggleStartOnBoot,
            ),
            false,
            p,
        ));

    column![rows, account_section(state, p)]
        .spacing(0.0)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// 2. Look Tab
// ---------------------------------------------------------------------------

fn look_tab<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let scheme = state.config.appearance.scheme;
    let scheme_control = segmented_buttons(
        vec![
            (
                row![
                    icons::MOON.at(
                        13.0,
                        if scheme == AppearanceScheme::Dark {
                            p.well
                        } else {
                            p.ink2
                        },
                    ),
                    text("Dark")
                        .size(13.0)
                        .font(if scheme == AppearanceScheme::Dark {
                            FONT_SEMIBOLD
                        } else {
                            FONT_MEDIUM
                        })
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(6.0)
                .align_y(Alignment::Center)
                .into(),
                scheme == AppearanceScheme::Dark,
                UiMessage::SetAppearanceScheme(AppearanceScheme::Dark),
            ),
            (
                row![
                    icons::SUN.at(
                        13.0,
                        if scheme == AppearanceScheme::Light {
                            p.well
                        } else {
                            p.ink2
                        },
                    ),
                    text("Light")
                        .size(13.0)
                        .font(if scheme == AppearanceScheme::Light {
                            FONT_SEMIBOLD
                        } else {
                            FONT_MEDIUM
                        })
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(6.0)
                .align_y(Alignment::Center)
                .into(),
                scheme == AppearanceScheme::Light,
                UiMessage::SetAppearanceScheme(AppearanceScheme::Light),
            ),
            (
                row![
                    icons::MONITOR.at(
                        13.0,
                        if scheme == AppearanceScheme::System {
                            p.well
                        } else {
                            p.ink2
                        },
                    ),
                    text("System")
                        .size(13.0)
                        .font(if scheme == AppearanceScheme::System {
                            FONT_SEMIBOLD
                        } else {
                            FONT_MEDIUM
                        })
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(6.0)
                .align_y(Alignment::Center)
                .into(),
                scheme == AppearanceScheme::System,
                UiMessage::SetAppearanceScheme(AppearanceScheme::System),
            ),
        ],
        p,
    );

    let tray_style = state.config.appearance.tray_icon_style;
    let tray_control = segmented_buttons(
        vec![
            (
                text("Auto")
                    .size(13.0)
                    .font(if tray_style == TrayIconStyle::Auto {
                        FONT_SEMIBOLD
                    } else {
                        FONT_MEDIUM
                    })
                    .wrapping(text::Wrapping::None)
                    .into(),
                tray_style == TrayIconStyle::Auto,
                UiMessage::SetTrayIconStyle(TrayIconStyle::Auto),
            ),
            (
                text("White")
                    .size(13.0)
                    .font(if tray_style == TrayIconStyle::White {
                        FONT_SEMIBOLD
                    } else {
                        FONT_MEDIUM
                    })
                    .wrapping(text::Wrapping::None)
                    .into(),
                tray_style == TrayIconStyle::White,
                UiMessage::SetTrayIconStyle(TrayIconStyle::White),
            ),
            (
                text("Black")
                    .size(13.0)
                    .font(if tray_style == TrayIconStyle::Black {
                        FONT_SEMIBOLD
                    } else {
                        FONT_MEDIUM
                    })
                    .wrapping(text::Wrapping::None)
                    .into(),
                tray_style == TrayIconStyle::Black,
                UiMessage::SetTrayIconStyle(TrayIconStyle::Black),
            ),
        ],
        p,
    );

    let tray_note = state
        .integrations
        .tray_err
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|err| inline_note(err, false, p));

    Column::new()
        .spacing(2.0)
        .width(Length::Fill)
        .push(setting_row(
            "Appearance",
            "Choose a dark, light, or system-matched theme.",
            scheme_control,
            false,
            p,
        ))
        .push(setting_row(
            "Colour from artwork",
            "Subtly tint the interface using colours from the current album cover.",
            toggle_switch(
                state.config.appearance.colour_from_artwork,
                false,
                p,
                UiMessage::ToggleColourFromArtwork,
            ),
            false,
            p,
        ))
        .push(setting_row_with_notes(
            "Tray icon style",
            "Pick an icon colour that stands out against your taskbar or menu bar.",
            tray_note,
            tray_control,
            false,
            p,
        ))
        .push(setting_row(
            "Compact sidebar",
            "Keep the sidebar collapsed to navigation icons for extra room.",
            toggle_switch(state.config.appearance.sidebar_slim, false, p, |_| {
                UiMessage::ToggleSidebarSlim
            }),
            false,
            p,
        ))
        .into()
}

/// Clean borderless Account row rendered directly on the open canvas (zero grey box).
fn account_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let avatar_bg = p.ink.scale_alpha(0.08);
    let avatar: Element<'a, UiMessage> = if let Some(handle) = state
        .account
        .avatar
        .as_deref()
        .filter(|u| !u.is_empty())
        .and_then(|u| state.images.get(u))
        .cloned()
    {
        let img = image(handle)
            .width(Length::Fixed(44.0))
            .height(Length::Fixed(44.0))
            .content_fit(ContentFit::Cover)
            .border_radius(border::radius(22.0));

        container(img)
            .width(Length::Fixed(44.0))
            .height(Length::Fixed(44.0))
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(avatar_bg)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 22.0.into(),
                },
                ..container::Style::default()
            })
            .into()
    } else {
        container(icons::USER.at(
            20.0,
            if state.account.signed_in {
                p.accent
            } else {
                p.ink3
            },
        ))
        .width(Length::Fixed(44.0))
        .height(Length::Fixed(44.0))
        .center(Length::Fixed(44.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(avatar_bg)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 22.0.into(),
            },
            ..container::Style::default()
        })
        .into()
    };

    let content: Element<'a, UiMessage> = if state.account.signed_in {
        let display_name = state
            .account
            .name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("YouTube Music Account");

        let mut name_row = Row::new().spacing(8.0).align_y(Alignment::Center).push(
            text(display_name)
                .size(15.0)
                .font(FONT_SEMIBOLD)
                .color(p.ink)
                .shaping(text::Shaping::Auto),
        );

        if state.account.premium {
            name_row = name_row.push(
                container(
                    text("Premium")
                        .size(11.0)
                        .font(FONT_BOLD)
                        .color(p.accent)
                        .wrapping(text::Wrapping::None),
                )
                .padding([2.0, 8.0])
                .style(move |_theme: &Theme| container::Style {
                    background: Some(Background::Color(p.accent.scale_alpha(0.14))),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: 999.0.into(),
                    },
                    ..container::Style::default()
                }),
            );
        }

        let subtitle = state
            .account
            .handle
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Signed in to YouTube Music");

        let info_col = column![
            name_row,
            text(subtitle)
                .size(13.0)
                .color(p.ink2)
                .shaping(text::Shaping::Auto),
        ]
        .spacing(3.0)
        .width(Length::Fill);

        let sign_out_btn = button(
            container(
                row![
                    icons::SIGN_OUT.at(14.0, p.ink),
                    text("Sign out")
                        .size(13.5)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(7.0)
                .align_y(Alignment::Center),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(36.0))
        .padding([0.0, 16.0])
        .style(theme::secondary_button_style(p))
        .on_press(UiMessage::SignOut);

        row![avatar, info_col, sign_out_btn]
            .spacing(14.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into()
    } else {
        let info_col = column![
            text("Sign in to YouTube Music")
                .size(15.0)
                .font(FONT_SEMIBOLD)
                .color(p.ink),
            text("Sync your library, playlists, likes, and personalized recommendations.")
                .size(13.0)
                .color(p.ink2)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(3.0)
        .width(Length::Fill);

        let sign_in_btn = button(
            container(
                row![
                    icons::SIGN_IN.at(14.0, p.well),
                    text("Sign in")
                        .size(13.5)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(7.0)
                .align_y(Alignment::Center),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(36.0))
        .padding([0.0, 18.0])
        .style(theme::primary_button_style(p))
        .on_press(UiMessage::OpenSignInModal);

        row![avatar, info_col, sign_in_btn]
            .spacing(14.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into()
    };

    column![
        container(section_divider(p)).padding(Padding {
            top: 14.0,
            right: 0.0,
            bottom: 10.0,
            left: 0.0,
        }),
        container(content).width(Length::Fill).padding(Padding {
            top: 12.0,
            right: 0.0,
            bottom: 12.0,
            left: 0.0,
        }),
    ]
    .spacing(0.0)
    .width(Length::Fill)
    .into()
}

// ---------------------------------------------------------------------------
// 2. Playback Tab
// ---------------------------------------------------------------------------

fn playback_tab<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let audio_q = state.config.quality.audio;
    let audio_control = segmented_buttons(
        vec![
            (
                text("Low")
                    .size(13.0)
                    .font(if audio_q == AudioQuality::Low {
                        FONT_SEMIBOLD
                    } else {
                        FONT_MEDIUM
                    })
                    .wrapping(text::Wrapping::None)
                    .into(),
                audio_q == AudioQuality::Low,
                UiMessage::SetAudioQuality(AudioQuality::Low),
            ),
            (
                text("Normal")
                    .size(13.0)
                    .font(if audio_q == AudioQuality::Normal {
                        FONT_SEMIBOLD
                    } else {
                        FONT_MEDIUM
                    })
                    .wrapping(text::Wrapping::None)
                    .into(),
                audio_q == AudioQuality::Normal,
                UiMessage::SetAudioQuality(AudioQuality::Normal),
            ),
            (
                text("High")
                    .size(13.0)
                    .font(if audio_q == AudioQuality::High {
                        FONT_SEMIBOLD
                    } else {
                        FONT_MEDIUM
                    })
                    .wrapping(text::Wrapping::None)
                    .into(),
                audio_q == AudioQuality::High,
                UiMessage::SetAudioQuality(AudioQuality::High),
            ),
        ],
        p,
    );

    let mut video_pills = Row::new().spacing(6.0).align_y(Alignment::Center);
    for quality in VIDEO_QUALITIES {
        let active = state.config.quality.video == quality;
        let pill = button(
            container(
                text(quality.label())
                    .size(12.5)
                    .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                    .wrapping(text::Wrapping::None),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(30.0))
        .padding([0.0, 12.0])
        .style(theme::pill_button_style(p, active))
        .on_press(UiMessage::SetVideoQuality(quality));
        video_pills = video_pills.push(pill);
    }

    let video_quality_block = container(
        column![
            text("Video quality")
                .size(14.5)
                .font(FONT_MEDIUM)
                .line_height(1.3)
                .color(p.ink),
            text("Videos that were not made in this size are shown in the best one they have.")
                .size(13.0)
                .line_height(1.42)
                .color(p.ink2)
                .wrapping(text::Wrapping::WordOrGlyph),
            container(video_pills.width(Length::Fill).wrap().vertical_spacing(6.0)).padding(
                Padding {
                    top: 6.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                },
            ),
        ]
        .spacing(4.0)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([14.0, 0.0]);

    let quality_section = settings_section(
        "Audio & video",
        vec![
            setting_row(
                "Audio quality",
                "Higher quality sounds richer and uses slightly more bandwidth.",
                audio_control,
                false,
                p,
            ),
            video_quality_block.into(),
            setting_row(
                "Show music videos by default",
                "Display video automatically when playing tracks that have a music video.",
                toggle_switch(
                    state.config.playback.show_video_by_default,
                    false,
                    p,
                    UiMessage::ToggleShowVideoByDefault,
                ),
                false,
                p,
            ),
        ],
        4.0,
        p,
    );

    let resume_enabled = state.config.playback.continue_where_left_off;
    let resume_section = settings_section(
        "Session & startup",
        vec![
            setting_row(
                "Continue where you left off",
                "Restore your last track and queue the next time you open YTMusic.",
                toggle_switch(
                    resume_enabled,
                    false,
                    p,
                    UiMessage::ToggleContinueWhereLeftOff,
                ),
                false,
                p,
            ),
            setting_row(
                "Start paused on launch",
                "Load your previous track ready to play instead of starting audio right away.",
                toggle_switch(
                    state.config.playback.continue_paused,
                    !resume_enabled,
                    p,
                    UiMessage::ToggleContinuePaused,
                ),
                !resume_enabled,
                p,
            ),
        ],
        28.0,
        p,
    );

    column![quality_section, resume_section]
        .spacing(0.0)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// 3. Downloads Tab
// ---------------------------------------------------------------------------

fn downloads_tab<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let dl_q = state.config.downloads.quality;
    let quality_control = segmented_buttons(
        vec![
            (
                text("Best")
                    .size(13.0)
                    .font(if dl_q == DownloadQuality::Best {
                        FONT_SEMIBOLD
                    } else {
                        FONT_MEDIUM
                    })
                    .wrapping(text::Wrapping::None)
                    .into(),
                dl_q == DownloadQuality::Best,
                UiMessage::SetDownloadQuality(DownloadQuality::Best),
            ),
            (
                text("High")
                    .size(13.0)
                    .font(if dl_q == DownloadQuality::High {
                        FONT_SEMIBOLD
                    } else {
                        FONT_MEDIUM
                    })
                    .wrapping(text::Wrapping::None)
                    .into(),
                dl_q == DownloadQuality::High,
                UiMessage::SetDownloadQuality(DownloadQuality::High),
            ),
            (
                text("Normal")
                    .size(13.0)
                    .font(if dl_q == DownloadQuality::Normal {
                        FONT_SEMIBOLD
                    } else {
                        FONT_MEDIUM
                    })
                    .wrapping(text::Wrapping::None)
                    .into(),
                dl_q == DownloadQuality::Normal,
                UiMessage::SetDownloadQuality(DownloadQuality::Normal),
            ),
        ],
        p,
    );

    let offline_section = settings_section(
        "Offline listening",
        vec![
            setting_row(
                "Offline mode",
                "Disconnect from streaming and play only tracks saved on this device.",
                toggle_switch(
                    state.config.downloads.offline_mode,
                    false,
                    p,
                    UiMessage::ToggleOfflineMode,
                ),
                false,
                p,
            ),
            setting_row(
                "Prefer downloaded audio",
                "Use your local downloaded file automatically whenever a track is saved.",
                toggle_switch(
                    state.config.downloads.prefer_downloaded,
                    false,
                    p,
                    UiMessage::TogglePreferDownloaded,
                ),
                false,
                p,
            ),
            setting_row(
                "Download quality",
                "Audio quality used when saving tracks for offline playback.",
                quality_control,
                false,
                p,
            ),
        ],
        4.0,
        p,
    );

    let folder_path = state
        .config
        .downloads
        .directory
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            (!state.downloads.directory.trim().is_empty())
                .then_some(state.downloads.directory.as_str())
        })
        .unwrap_or("Default downloads folder");

    let path_note = text(folder_path)
        .size(12.5)
        .font(Font::MONOSPACE)
        .color(p.ink3)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::WordOrGlyph)
        .into();

    let change_folder_btn = button(
        container(
            text("Choose folder")
                .size(13.0)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(36.0))
    .padding([0.0, 15.0])
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::ChooseDownloadsFolder);

    let open_folder_btn = button(
        container(
            row![
                icons::FOLDER_OPEN.at(14.0, p.ink2),
                text("Open folder")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(36.0))
    .padding([0.0, 14.0])
    .style(quiet_pill_button_style(p))
    .on_press(UiMessage::OpenDownloadsFolder);

    let folder_row = setting_row_with_notes(
        "Downloads folder",
        "Where offline audio files and album covers are stored.",
        Some(path_note),
        row![change_folder_btn, open_folder_btn]
            .spacing(8.0)
            .align_y(Alignment::Center)
            .into(),
        false,
        p,
    );

    let engine_row = download_engine_block(state, p);

    let storage_section = settings_section(
        "Storage & download engine",
        vec![folder_row, engine_row],
        28.0,
        p,
    );

    column![offline_section, storage_section]
        .spacing(0.0)
        .width(Length::Fill)
        .into()
}

fn download_engine_block<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let (badge_icon, badge_label, badge_color, note): (
        Element<'a, UiMessage>,
        String,
        Color,
        Option<&'static str>,
    ) = match state.downloads.engine_status {
        EngineStatus::Ready => {
            let label = match state
                .downloads
                .engine_version
                .as_deref()
                .filter(|v| !v.trim().is_empty())
            {
                Some(ver) => format!("Ready · {ver}"),
                None => "Ready".to_owned(),
            };
            (
                icons::CHECK_CIRCLE.fill().at(15.0, p.success).into(),
                label,
                p.success,
                None,
            )
        }
        EngineStatus::Updating => (
            icons::ARROW_CLOCKWISE.bold().at(14.0, p.accent).into(),
            "Updating…".to_owned(),
            p.accent,
            Some("Checking for the latest fallback download engine."),
        ),
        EngineStatus::Missing => (
            icons::WARNING_CIRCLE.fill().at(15.0, p.danger).into(),
            "Not installed".to_owned(),
            p.danger,
            Some(
                "Direct streaming and downloads work automatically for most tracks. Installing yt-dlp adds fallback support for restricted streams.",
            ),
        ),
    };

    let status_pill = container(
        row![
            badge_icon,
            text(badge_label)
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .color(badge_color)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center),
    )
    .padding([6.0, 12.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(badge_color.scale_alpha(if p.dark {
            0.14
        } else {
            0.10
        }))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let note_el = note.map(|hint| {
        text(hint)
            .size(12.5)
            .line_height(1.4)
            .color(p.ink3)
            .wrapping(text::Wrapping::WordOrGlyph)
            .into()
    });

    setting_row_with_notes(
        "Download engine",
        "Status of the optional fallback helper for saving tracks.",
        note_el,
        status_pill.into(),
        false,
        p,
    )
}

// ---------------------------------------------------------------------------
// 4. Integrations Tab
// ---------------------------------------------------------------------------

fn integrations_tab<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let media_note = state
        .integrations
        .media_controls_err
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|err| inline_note(err, false, p));

    let media_section = settings_section(
        "Desktop media controls",
        vec![setting_row_with_notes(
            "System media controls",
            "Show the current track and respond to media keys in your desktop environment.",
            media_note,
            toggle_switch(
                state.config.integrations.media_controls,
                false,
                p,
                UiMessage::ToggleMediaControls,
            ),
            false,
            p,
        )],
        4.0,
        p,
    );

    let discord_on = state.config.integrations.discord_presence;
    let discord_note = state
        .integrations
        .discord_err
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|err| inline_note(err, true, p));

    let discord_section = settings_section(
        "Discord",
        vec![
            setting_row_with_notes(
                "Discord Rich Presence",
                "Share what you're listening to on your Discord profile.",
                discord_note,
                toggle_switch(discord_on, false, p, UiMessage::ToggleDiscordPresence),
                false,
                p,
            ),
            setting_row(
                "Show link button",
                "Include a button in your Discord status so friends can open the song.",
                toggle_switch(
                    state.config.integrations.discord_show_buttons,
                    !discord_on,
                    p,
                    UiMessage::ToggleDiscordButtons,
                ),
                !discord_on,
                p,
            ),
        ],
        28.0,
        p,
    );

    let lastfm_sec = lastfm_section(state, p);
    let companion_sec = companion_section(state, p);

    column![media_section, discord_section, lastfm_sec, companion_sec]
        .spacing(0.0)
        .width(Length::Fill)
        .into()
}

fn lastfm_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let username = state
        .config
        .integrations
        .lastfm_username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let connected = state.integrations.lastfm_connected || username.is_some();

    let lastfm_note = state
        .integrations
        .lastfm_err
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|err| inline_note(err, true, p));

    let mut rows: Vec<Element<'a, UiMessage>> = vec![setting_row_with_notes(
        "Scrobble to Last.fm",
        "Send your plays and Now Playing updates to your Last.fm profile.",
        lastfm_note,
        toggle_switch(
            state.config.integrations.lastfm_enabled,
            false,
            p,
            UiMessage::ToggleLastFm,
        ),
        false,
        p,
    )];

    let connection_row: Element<'a, UiMessage> = if connected {
        let connected_label = match username {
            Some(user) => format!("Connected as {user}"),
            None => "Connected to Last.fm".to_owned(),
        };
        let disconnect_btn = button(
            container(
                text("Disconnect")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .color(p.danger)
                    .wrapping(text::Wrapping::None),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(34.0))
        .padding([0.0, 14.0])
        .style(subtle_danger_button_style(p))
        .on_press(UiMessage::LastFmDisconnect);

        container(
            row![
                icons::CHECK_CIRCLE.fill().at(16.0, p.success),
                text(connected_label)
                    .size(14.5)
                    .font(FONT_MEDIUM)
                    .color(p.ink)
                    .shaping(text::Shaping::Auto),
                space::horizontal(),
                disconnect_btn,
            ]
            .spacing(10.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .padding([14.0, 0.0])
        .into()
    } else if state.integrations.lastfm_auth_pending {
        let finish_btn = button(
            container(
                text("Complete connection")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(36.0))
        .padding([0.0, 16.0])
        .style(theme::primary_button_style(p))
        .on_press(UiMessage::LastFmFinishAuth);

        let restart_btn = button(
            container(
                text("Open again")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(36.0))
        .padding([0.0, 14.0])
        .style(quiet_pill_button_style(p))
        .on_press(UiMessage::LastFmStartAuth);

        setting_row(
            "Finish connecting",
            "Approve access in your browser, then select Complete connection.",
            row![finish_btn, restart_btn]
                .spacing(8.0)
                .align_y(Alignment::Center)
                .into(),
            false,
            p,
        )
    } else {
        let connect_btn = button(
            container(
                row![
                    icons::ARROW_SQUARE_OUT.at(14.0, p.well),
                    text("Connect Last.fm")
                        .size(13.5)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(7.0)
                .align_y(Alignment::Center),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(36.0))
        .padding([0.0, 16.0])
        .style(theme::primary_button_style(p))
        .on_press(UiMessage::LastFmStartAuth);

        setting_row(
            "Not connected yet",
            "Link your Last.fm account in your browser to start scrobbling.",
            connect_btn.into(),
            false,
            p,
        )
    };
    rows.push(connection_row);

    let api_key_val = state
        .config
        .integrations
        .lastfm_api_key
        .as_deref()
        .unwrap_or("");
    let api_secret_val = state
        .config
        .integrations
        .lastfm_api_secret
        .as_deref()
        .unwrap_or("");

    let creds_block = container(
        column![
            text("Custom API credentials (optional)")
                .size(14.5)
                .font(FONT_MEDIUM)
                .line_height(1.3)
                .color(p.ink),
            text(
                "Leave blank to use default credentials, or supply your own Last.fm API key and secret."
            )
            .size(13.0)
            .line_height(1.42)
            .color(p.ink2)
            .wrapping(text::Wrapping::WordOrGlyph),
            container(
                row![
                    column![
                        text("API key").size(12.5).font(FONT_MEDIUM).color(p.ink2),
                        text_input("Optional API key", api_key_val)
                            .padding([9.0, 14.0])
                            .size(13.0)
                            .font(Font::MONOSPACE)
                            .style(borderless_field_style(p))
                            .on_input(UiMessage::LastFmApiKeyChanged),
                    ]
                    .spacing(6.0)
                    .width(Length::FillPortion(1)),
                    column![
                        text("API secret").size(12.5).font(FONT_MEDIUM).color(p.ink2),
                        text_input("Optional API secret", api_secret_val)
                            .padding([9.0, 14.0])
                            .size(13.0)
                            .font(Font::MONOSPACE)
                            .secure(true)
                            .style(borderless_field_style(p))
                            .on_input(UiMessage::LastFmApiSecretChanged),
                    ]
                    .spacing(6.0)
                    .width(Length::FillPortion(1)),
                ]
                .spacing(12.0)
                .width(Length::Fill),
            )
            .padding(Padding {
                top: 6.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }),
        ]
        .spacing(4.0)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([14.0, 0.0]);

    rows.push(creds_block.into());

    settings_section("Last.fm", rows, 28.0, p)
}

fn companion_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let companion_on = state.config.integrations.companion_server;
    let port_text = state.config.integrations.companion_port.to_string();

    let port_input = text_input("9863", &port_text)
        .width(Length::Fixed(104.0))
        .padding([8.0, 12.0])
        .size(13.5)
        .font(Font::MONOSPACE)
        .style(borderless_field_style(p))
        .on_input(UiMessage::CompanionPortChanged);

    let companion_note = state
        .integrations
        .companion_err
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|err| inline_note(err, true, p));

    let mut rows: Vec<Element<'a, UiMessage>> = vec![
        setting_row_with_notes(
            "Companion remote API",
            "Let trusted companion apps on your local network control playback.",
            companion_note,
            toggle_switch(companion_on, false, p, UiMessage::ToggleCompanionServer),
            false,
            p,
        ),
        setting_row(
            "Allow new pairings",
            "Ask for your approval when a new remote app requests access.",
            toggle_switch(
                state.config.integrations.companion_allow_pairing,
                !companion_on,
                p,
                UiMessage::ToggleCompanionAllowPairing,
            ),
            !companion_on,
            p,
        ),
        setting_row(
            "Server port",
            "Local port used by the companion server (default 9863).",
            port_input.into(),
            false,
            p,
        ),
    ];

    if !state.integrations.companion_apps.is_empty() {
        for (app_id, app_name, app_version) in &state.integrations.companion_apps {
            let sub = if app_version.trim().is_empty() {
                "Authorized companion app".to_owned()
            } else {
                format!("Version {}", app_version.trim())
            };

            let revoke_btn = button(
                container(
                    text("Revoke")
                        .size(12.5)
                        .font(FONT_SEMIBOLD)
                        .color(p.danger)
                        .wrapping(text::Wrapping::None),
                )
                .height(Length::Fill)
                .align_y(Vertical::Center),
            )
            .height(Length::Fixed(32.0))
            .padding([0.0, 12.0])
            .style(subtle_danger_button_style(p))
            .on_press(UiMessage::CompanionRevokeApp(app_id.clone()));

            let app_row = container(
                row![
                    column![
                        text(app_name.as_str())
                            .size(14.5)
                            .font(FONT_MEDIUM)
                            .color(p.ink)
                            .shaping(text::Shaping::Auto),
                        text(sub)
                            .size(13.0)
                            .color(p.ink2)
                            .shaping(text::Shaping::Auto),
                    ]
                    .spacing(3.0)
                    .width(Length::Fill),
                    revoke_btn,
                ]
                .spacing(20.0)
                .align_y(Alignment::Center)
                .width(Length::Fill),
            )
            .padding([14.0, 0.0])
            .width(Length::Fill);

            rows.push(app_row.into());
        }
    } else if companion_on {
        rows.push(
            container(
                text("No remote apps have been authorized yet.")
                    .size(13.0)
                    .color(p.ink3),
            )
            .width(Length::Fill)
            .padding([12.0, 0.0])
            .into(),
        );
    }

    settings_section("Companion remote", rows, 28.0, p)
}

// ---------------------------------------------------------------------------
// 5. Shortcuts Tab
// ---------------------------------------------------------------------------

fn shortcuts_tab<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let mut header_notes = Column::new().spacing(10.0).width(Length::Fill).push(
        container(
            text("These work while other apps are in front. Click a shortcut to record a new key combination.")
                .size(13.5)
                .line_height(1.45)
                .color(p.ink2)
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .width(Length::Fill)
        .padding(Padding {
            top: 4.0,
            right: 0.0,
            bottom: 4.0,
            left: 0.0,
        }),
    );

    if let Some(err) = state
        .integrations
        .hotkeys_err
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        header_notes = header_notes.push(status_callout(err, false, p));
    } else if is_wayland_session() {
        header_notes = header_notes.push(status_callout(
            "Global shortcuts are not supported directly on Wayland sessions. Use your desktop environment's media key settings, or use the in-app shortcuts below.",
            false,
            p,
        ));
    }

    if state.integrations.recording_hotkey.is_some() {
        header_notes = header_notes.push(
            container(
                row![
                    icons::KEYBOARD.at(15.0, p.accent),
                    text("Recording shortcut — press your desired key combination, or press Esc to cancel.")
                        .size(13.0)
                        .color(p.accent)
                        .wrapping(text::Wrapping::WordOrGlyph),
                ]
                .spacing(10.0)
                .align_y(Alignment::Center),
            )
            .padding([10.0, 14.0])
            .width(Length::Fill)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(p.accent.scale_alpha(if p.dark {
                    0.12
                } else {
                    0.08
                }))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            }),
        );
    }

    let mut shortcut_rows: Vec<Element<'a, UiMessage>> = Vec::with_capacity(HotkeySlot::ALL.len());
    for slot in HotkeySlot::ALL {
        let binding = hotkey_binding(&state.config.hotkeys, slot);
        let recording = state.integrations.recording_hotkey == Some(slot);
        let chip_row = container(keybind_chip(
            slot.label(),
            binding,
            recording,
            p,
            UiMessage::StartRecordHotkey(slot),
            UiMessage::ClearHotkey(slot),
        ))
        .width(Length::Fill)
        .padding([14.0, 0.0]);
        shortcut_rows.push(chip_row.into());
    }

    let global_section = column![
        header_notes,
        settings_section("Global shortcuts", shortcut_rows, 16.0, p),
    ]
    .spacing(0.0)
    .width(Length::Fill);

    let open_sheet_btn = button(
        container(
            row![
                icons::KEYBOARD.at(14.0, p.ink),
                text("Open keyboard shortcuts")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(36.0))
    .padding([0.0, 15.0])
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::ToggleShortcutSheet);

    let in_app_section = settings_section(
        "In-app shortcuts",
        vec![setting_row(
            "Keyboard shortcut reference",
            "Browse all built-in playback, queue, and navigation shortcuts.",
            open_sheet_btn.into(),
            false,
            p,
        )],
        28.0,
        p,
    );

    column![global_section, in_app_section]
        .spacing(0.0)
        .width(Length::Fill)
        .into()
}

fn hotkey_binding(hotkeys: &HotkeysSettings, slot: HotkeySlot) -> Option<&str> {
    match slot {
        HotkeySlot::PlayPause => hotkeys.play_pause.as_deref(),
        HotkeySlot::Next => hotkeys.next.as_deref(),
        HotkeySlot::Previous => hotkeys.previous.as_deref(),
        HotkeySlot::VolumeUp => hotkeys.volume_up.as_deref(),
        HotkeySlot::VolumeDown => hotkeys.volume_down.as_deref(),
        HotkeySlot::Mute => hotkeys.mute.as_deref(),
        HotkeySlot::Like => hotkeys.like.as_deref(),
        HotkeySlot::Dislike => hotkeys.dislike.as_deref(),
    }
}

// ---------------------------------------------------------------------------
// 6. About Tab
// ---------------------------------------------------------------------------

fn about_tab<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let app_badge = container(icons::MUSIC_NOTES.at(22.0, p.on_accent))
        .width(Length::Fixed(46.0))
        .height(Length::Fixed(46.0))
        .center(Length::Fixed(46.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.accent)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 12.0.into(),
            },
            ..container::Style::default()
        });

    let version_pill = container(
        text(format!("v{}", env!("CARGO_PKG_VERSION")))
            .size(12.0)
            .font(Font::MONOSPACE)
            .color(p.ink2)
            .wrapping(text::Wrapping::None),
    )
    .padding([2.0, 9.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(p.ink.scale_alpha(0.08))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let repo_btn = button(
        container(
            row![
                icons::ARROW_SQUARE_OUT.at(14.0, p.ink),
                text("GitHub repository")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(36.0))
    .padding([0.0, 15.0])
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::OpenUrlExternal(REPO_URL.to_owned()));

    let identity_row = column![
        container(
            row![
                app_badge,
                column![
                    row![
                        text("YTMusic").size(20.0).font(FONT_BOLD).color(p.ink),
                        version_pill,
                    ]
                    .spacing(10.0)
                    .align_y(Alignment::Center),
                    text("A fast, native YouTube Music desktop player · MIT License")
                        .size(13.0)
                        .color(p.ink2),
                ]
                .spacing(3.0)
                .width(Length::Fill),
                repo_btn,
            ]
            .spacing(14.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .padding(Padding {
            top: 8.0,
            right: 0.0,
            bottom: 18.0,
            left: 0.0,
        }),
        section_divider(p),
    ]
    .spacing(0.0)
    .width(Length::Fill);

    let checking = state.integrations.update_checking;
    let check_now_btn = button(
        container(
            row![
                icons::ARROW_CLOCKWISE
                    .bold()
                    .at(13.5, if checking { p.ink3 } else { p.ink }),
                text(if checking { "Checking…" } else { "Check now" })
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(36.0))
    .padding([0.0, 15.0])
    .style(theme::secondary_button_style(p))
    .on_press_maybe((!checking).then_some(UiMessage::CheckForUpdatesNow));

    let status_subtitle: String = if checking {
        "Checking GitHub Releases for a newer version…".to_owned()
    } else if let Some(info) = state.integrations.update_info.as_ref() {
        format!("Version {} is available to download.", info.version)
    } else if let Some(status) = state
        .integrations
        .update_status
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        status.to_owned()
    } else {
        "Check GitHub Releases for new versions of YTMusic.".to_owned()
    };

    let check_row = container(
        row![
            column![
                text("Software updates")
                    .size(14.5)
                    .font(FONT_MEDIUM)
                    .line_height(1.3)
                    .color(p.ink),
                text(status_subtitle)
                    .size(13.0)
                    .line_height(1.42)
                    .color(if state.integrations.update_info.is_some() {
                        p.accent
                    } else {
                        p.ink2
                    })
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(4.0)
            .width(Length::Fill),
            check_now_btn,
        ]
        .spacing(28.0)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([14.0, 0.0]);

    let mut update_rows: Vec<Element<'a, UiMessage>> = vec![
        setting_row(
            "Check for updates automatically",
            "Look for new releases in the background when you open YTMusic.",
            toggle_switch(
                state.config.integrations.check_for_updates,
                false,
                p,
                UiMessage::ToggleCheckUpdates,
            ),
            false,
            p,
        ),
        check_row.into(),
    ];

    if let Some(info) = state.integrations.update_info.as_ref() {
        update_rows.push(update_info_panel(info, p));
    }

    let updates_section = settings_section("Updates", update_rows, 24.0, p);

    column![identity_row, updates_section]
        .spacing(0.0)
        .width(Length::Fill)
        .into()
}

fn update_info_panel<'a>(info: &'a UpdateInfo, p: Palette) -> Element<'a, UiMessage> {
    let release_title = if info.name.trim().is_empty() {
        format!("YTMusic {}", info.version)
    } else {
        sanitize_plain_notes(&info.name)
    };
    let clean_notes = sanitize_plain_notes(&info.notes);
    let release_url = safe_release_url(&info.url);

    let version_tag = container(
        text(info.version.as_str())
            .size(11.5)
            .font(Font::MONOSPACE)
            .color(p.accent)
            .wrapping(text::Wrapping::None),
    )
    .padding([3.0, 9.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(p.accent.scale_alpha(0.14))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let open_release_btn = button(
        container(
            row![
                icons::ARROW_SQUARE_OUT.at(14.0, p.well),
                text("Open release page")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(36.0))
    .padding([0.0, 16.0])
    .style(theme::primary_button_style(p))
    .on_press(UiMessage::OpenUrlExternal(release_url));

    let mut body = Column::new().spacing(10.0).width(Length::Fill).push(
        row![
            text(release_title)
                .size(15.0)
                .font(FONT_SEMIBOLD)
                .color(p.ink)
                .shaping(text::Shaping::Auto),
            version_tag,
            space::horizontal(),
            open_release_btn,
        ]
        .spacing(10.0)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    );

    if !clean_notes.is_empty() {
        body = body.push(
            text(clean_notes)
                .size(13.0)
                .line_height(1.45)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }

    container(body)
        .width(Length::Fill)
        .padding([14.0, 16.0])
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(p.ink),
            background: Some(Background::Color(p.ink.scale_alpha(if p.dark {
                0.045
            } else {
                0.04
            }))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 14.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

// ---------------------------------------------------------------------------
// Open Borderless Section, SettingRow & Pill Segmented Primitives
// ---------------------------------------------------------------------------

fn section_divider<'a>(p: Palette) -> Element<'a, UiMessage> {
    rule::horizontal(1.0)
        .style(move |_theme: &Theme| rule::Style {
            color: p.ink.scale_alpha(0.08),
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        })
        .into()
}

fn settings_section<'a>(
    title: &'static str,
    rows: Vec<Element<'a, UiMessage>>,
    top_spacing: f32,
    p: Palette,
) -> Element<'a, UiMessage> {
    let mut col = Column::new().spacing(2.0).width(Length::Fill).push(
        container(text(title).size(16.0).font(FONT_BOLD).color(p.ink)).padding(Padding {
            top: top_spacing,
            right: 0.0,
            bottom: 6.0,
            left: 0.0,
        }),
    );

    for row_el in rows {
        col = col.push(row_el);
    }

    col.into()
}

fn setting_row<'a>(
    title: &'static str,
    description: &'static str,
    control: Element<'a, UiMessage>,
    disabled: bool,
    p: Palette,
) -> Element<'a, UiMessage> {
    setting_row_with_notes(title, description, None, control, disabled, p)
}

fn setting_row_with_notes<'a>(
    title: &'static str,
    description: &'static str,
    notes: Option<Element<'a, UiMessage>>,
    control: Element<'a, UiMessage>,
    disabled: bool,
    p: Palette,
) -> Element<'a, UiMessage> {
    let title_color = if disabled { p.ink3 } else { p.ink };
    let desc_color = if disabled { p.ink3 } else { p.ink2 };
    let has_description = !description.is_empty();
    let has_notes = notes.is_some();

    let mut label_col = Column::new().spacing(4.0).width(Length::Fill).push(
        text(title)
            .size(15.0)
            .font(FONT_MEDIUM)
            .line_height(1.3)
            .color(title_color),
    );

    if has_description {
        label_col = label_col.push(
            text(description)
                .size(13.0)
                .line_height(1.42)
                .color(desc_color)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }

    if let Some(note_el) = notes {
        label_col = label_col.push(container(note_el).padding(Padding {
            top: 2.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));
    }

    let pad_y = if has_description || has_notes {
        15.0
    } else {
        17.0
    };

    container(
        row![label_col, control]
            .spacing(28.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([pad_y, 0.0])
    .into()
}

fn inline_note<'a>(message: &'a str, is_error: bool, p: Palette) -> Element<'a, UiMessage> {
    let tone = if is_error { p.danger } else { p.ink2 };
    let icon = if is_error {
        icons::WARNING_CIRCLE.fill().at(14.0, p.danger)
    } else {
        icons::INFO.at(14.0, p.ink2)
    };

    row![
        icon,
        text(message)
            .size(12.5)
            .line_height(1.4)
            .color(tone)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(6.0)
    .align_y(Vertical::Center)
    .into()
}

/// Sleek borderless pill-in-pill segmented control (`ink @ 0.08` track, `ink`/`well` selected pill).
fn segmented_buttons<'a>(
    options: Vec<(Element<'a, UiMessage>, bool, UiMessage)>,
    p: Palette,
) -> Element<'a, UiMessage> {
    let mut strip = Row::new().spacing(2.0).align_y(Alignment::Center);

    for (label, active, msg) in options {
        let btn = button(
            container(label)
                .height(Length::Fill)
                .align_y(Vertical::Center),
        )
        .height(Length::Fixed(30.0))
        .padding([0.0, 14.0])
        .style(segmented_item_style(p, active))
        .on_press(msg);
        strip = strip.push(btn);
    }

    let track_bg = p.ink.scale_alpha(0.08);
    container(strip)
        .padding(3.0)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(track_bg)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 999.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn status_callout<'a>(message: &'a str, is_error: bool, p: Palette) -> Element<'a, UiMessage> {
    let tone = if is_error { p.danger } else { p.ink2 };
    let bg = if is_error {
        p.danger.scale_alpha(if p.dark { 0.10 } else { 0.07 })
    } else {
        p.ink.scale_alpha(0.05)
    };
    let icon = if is_error {
        icons::WARNING_CIRCLE.fill().at(15.0, p.danger)
    } else {
        icons::INFO.at(15.0, p.ink2)
    };

    container(
        row![
            icon,
            text(message)
                .size(13.0)
                .line_height(1.4)
                .color(tone)
                .width(Length::Fill)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(10.0)
        .align_y(Vertical::Center),
    )
    .padding([10.0, 14.0])
    .width(Length::Fill)
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn is_wayland_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
            return true;
        }
        std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Strips any residual HTML tags and decodes common entities so release notes
/// render cleanly as plain native text without dropping comparison operators
/// such as `"< 2%"`.
fn sanitize_plain_notes(raw: &str) -> String {
    let mut stripped = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(&next) = bytes.get(i + 1)
            && (next.is_ascii_alphabetic() || matches!(next, b'/' | b'!' | b'?'))
            && let Some(rel_end) = raw[i + 1..].find('>')
            && !raw[i + 1..i + 1 + rel_end].contains('\n')
        {
            i += rel_end + 2;
            continue;
        }
        let ch = raw[i..].chars().next().expect("valid utf-8 boundary");
        stripped.push(ch);
        i += ch.len_utf8();
    }

    let decoded = stripped
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");

    let mut lines: Vec<&str> = Vec::new();
    let mut prev_blank = false;
    for line in decoded.lines() {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() {
            if !prev_blank && !lines.is_empty() {
                lines.push("");
                prev_blank = true;
            }
        } else {
            lines.push(trimmed);
            prev_blank = false;
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

fn safe_release_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else {
        FALLBACK_RELEASE_URL.to_owned()
    }
}

// ---------------------------------------------------------------------------
// Component Styles (100% Borderless)
// ---------------------------------------------------------------------------

fn underline_tab_style(
    p: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 0.0.into(),
    };

    move |_theme, status| {
        let text_color = if active {
            p.ink
        } else {
            match status {
                button::Status::Hovered | button::Status::Pressed => p.ink,
                button::Status::Disabled => p.ink3,
                button::Status::Active => p.ink2,
            }
        };

        button::Style {
            background: None,
            text_color,
            border,
            ..button::Style::default()
        }
    }
}

fn segmented_item_style(
    p: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(0.08);
    let press_bg = p.ink.scale_alpha(0.14);
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 999.0.into(),
    };

    move |_theme, status| {
        if active {
            let bg = match status {
                button::Status::Hovered => p.ink.scale_alpha(0.90),
                button::Status::Pressed => p.ink.scale_alpha(0.84),
                _ => p.ink,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: p.well,
                border,
                ..button::Style::default()
            }
        } else {
            match status {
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
                _ => button::Style {
                    background: None,
                    text_color: p.ink2,
                    border,
                    ..button::Style::default()
                },
            }
        }
    }
}

fn quiet_pill_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(0.09);
    let press_bg = p.ink.scale_alpha(0.15);
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 999.0.into(),
    };

    move |_theme, status| match status {
        button::Status::Active => button::Style {
            background: None,
            text_color: p.ink2,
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
            text_color: p.ink3.scale_alpha(0.45),
            border,
            ..button::Style::default()
        },
    }
}

fn subtle_danger_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let rest_bg = p.danger.scale_alpha(if p.dark { 0.12 } else { 0.08 });
    let hover_bg = p.danger.scale_alpha(if p.dark { 0.20 } else { 0.14 });
    let press_bg = p.danger.scale_alpha(if p.dark { 0.28 } else { 0.20 });
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 999.0.into(),
    };

    move |_theme, status| match status {
        button::Status::Active => button::Style {
            background: Some(Background::Color(rest_bg)),
            text_color: p.danger,
            border,
            ..button::Style::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(hover_bg)),
            text_color: p.danger,
            border,
            ..button::Style::default()
        },
        button::Status::Pressed => button::Style {
            background: Some(Background::Color(press_bg)),
            text_color: p.danger,
            border,
            ..button::Style::default()
        },
        button::Status::Disabled => button::Style {
            background: None,
            text_color: p.danger.scale_alpha(0.42),
            border,
            ..button::Style::default()
        },
    }
}

fn borderless_field_style(p: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    let selection = p.accent.scale_alpha(0.32);
    let rest_bg = p.ink.scale_alpha(0.09);
    let hover_bg = p.ink.scale_alpha(0.13);
    let focus_bg = p.ink.scale_alpha(0.14);

    move |_theme, status| {
        let base_border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        };

        let active = text_input::Style {
            background: Background::Color(rest_bg),
            border: base_border,
            icon: p.ink3,
            placeholder: p.ink3,
            value: p.ink,
            selection,
        };

        match status {
            text_input::Status::Active => active,
            text_input::Status::Hovered => text_input::Style {
                background: Background::Color(hover_bg),
                ..active
            },
            text_input::Status::Focused { .. } => text_input::Style {
                background: Background::Color(focus_bg),
                border: Border {
                    color: p.accent,
                    width: 1.5,
                    radius: 10.0.into(),
                },
                ..active
            },
            text_input::Status::Disabled => text_input::Style {
                background: Background::Color(p.ink.scale_alpha(0.05)),
                value: p.ink3,
                placeholder: p.ink3.scale_alpha(0.65),
                ..active
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;

    #[test]
    fn release_notes_and_url_sanitization_work() {
        let notes = sanitize_plain_notes(
            "<b>Release</b>\n\n\n- Fixed &amp; improved (< 2% CPU)<script>x</script>",
        );
        assert!(!notes.contains("<b>"));
        assert!(!notes.contains("<script>"));
        assert!(notes.contains("Release"));
        assert!(notes.contains("Fixed & improved (< 2% CPU)"));

        assert_eq!(
            safe_release_url("https://github.com/ryanbarlow97/YTMusic/releases/tag/v0.2.0"),
            "https://github.com/ryanbarlow97/YTMusic/releases/tag/v0.2.0"
        );
        assert_eq!(
            safe_release_url("javascript:alert(1)"),
            FALLBACK_RELEASE_URL
        );
    }

    #[test]
    fn settings_tabs_match_electron_order_and_labels() {
        assert_eq!(
            SETTINGS_TABS,
            [
                (SettingsTab::General, "General"),
                (SettingsTab::Look, "Look"),
                (SettingsTab::Playback, "Playback"),
                (SettingsTab::Downloads, "Downloads"),
                (SettingsTab::Integrations, "Connections"),
                (SettingsTab::Shortcuts, "Global shortcuts"),
                (SettingsTab::About, "About"),
            ]
        );
    }

    #[test]
    fn settings_view_builds_for_every_tab() {
        for dark in [true, false] {
            let mut state = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                ..UiState::default()
            };
            state.account.signed_in = true;
            state.account.name = Some("Listener".to_owned());
            state.account.premium = true;
            state.config.integrations.companion_server = true;
            state.integrations.companion_apps = vec![(
                "remote-1".to_owned(),
                "Desktop Remote".to_owned(),
                "1.0.0".to_owned(),
            )];
            state.integrations.recording_hotkey = Some(HotkeySlot::PlayPause);
            state.integrations.update_info = Some(UpdateInfo {
                version: "0.2.0".to_owned(),
                name: "YTMusic 0.2.0".to_owned(),
                notes: "- Better performance\n- Bug fixes".to_owned(),
                url: "https://github.com/ryanbarlow97/YTMusic/releases/tag/v0.2.0".to_owned(),
            });

            for (tab, _) in SETTINGS_TABS {
                let _ = settings_view(&state, tab);
            }
            for tab in SettingsTab::ALL {
                let _ = settings_view(&state, tab);
            }
        }
    }
}

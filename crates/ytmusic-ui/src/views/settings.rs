//! Settings view (`views/settings.rs`) for `ytmusic-ui`.
//!
//! Organizes preferences into six clear tabs (`General`, `Playback`,
//! `Downloads`, `Integrations`, `Shortcuts`, `About`) with concise end-user
//! copy and full dark/light palette support.

use iced::alignment::Vertical;
use iced::widget::{
    Column, Row, button, column, container, image, row, rule, scrollable, space, text, text_input,
};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Font, Length, Padding, Theme,
    border, font,
};
use ytmusic_core::{
    AppearanceScheme, AudioQuality, DownloadQuality, EngineStatus, HotkeysSettings, SettingsTab,
    TrayIconStyle, UpdateInfo, VideoQuality,
};

use crate::icons;
use crate::state::{HotkeySlot, UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::widgets::controls::{keybind_chip, toggle_switch};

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

const REPO_URL: &str = "https://github.com/ryanbarlow97/YTMusic";
const FALLBACK_RELEASE_URL: &str = "https://github.com/ryanbarlow97/YTMusic/releases/latest";

const VIDEO_QUALITIES: [VideoQuality; 11] = [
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
];

/// Renders the Settings view for the selected `active_tab`.
pub fn settings_view<'a>(state: &'a UiState, active_tab: SettingsTab) -> Element<'a, UiMessage> {
    let p = state.palette;

    let heading = text("Settings")
        .size(28.0)
        .font(FONT_BOLD)
        .line_height(1.15)
        .color(p.ink)
        .shaping(text::Shaping::Auto);

    let tabs = settings_tab_bar(active_tab, p);

    let tab_body: Element<'a, UiMessage> = match active_tab {
        SettingsTab::General => general_tab(state, p),
        SettingsTab::Playback => playback_tab(state, p),
        SettingsTab::Downloads => downloads_tab(state, p),
        SettingsTab::Integrations => integrations_tab(state, p),
        SettingsTab::Shortcuts => shortcuts_tab(state, p),
        SettingsTab::About => about_tab(state, p),
    };

    let page = Column::new()
        .spacing(20.0)
        .width(Length::Fill)
        .max_width(880.0)
        .push(heading)
        .push(tabs)
        .push(tab_body);

    let padded = container(page).width(Length::Fill).padding(Padding {
        top: 28.0,
        right: 32.0,
        bottom: 48.0,
        left: 32.0,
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
        .style(theme::subtle_scrollable_style(p))
        .into()
}

// ---------------------------------------------------------------------------
// Horizontal Tab Bar
// ---------------------------------------------------------------------------

fn settings_tab_bar<'a>(active_tab: SettingsTab, p: Palette) -> Element<'a, UiMessage> {
    let mut pills = Row::new().spacing(8.0).align_y(Alignment::Center);

    for tab in SettingsTab::ALL {
        let active = tab == active_tab;
        let icon_color = if active { p.on_accent } else { p.ink2 };
        let icon = tab_icon(tab, icon_color);

        let pill = button(
            row![
                icon,
                text(tab.label())
                    .size(13.0)
                    .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Alignment::Center),
        )
        .padding([8.0, 14.0])
        .style(theme::pill_button_style(p, active))
        .on_press(UiMessage::SelectSettingsTab(tab));

        pills = pills.push(pill);
    }

    pills
        .width(Length::Fill)
        .wrap()
        .vertical_spacing(8.0)
        .into()
}

fn tab_icon<'a>(tab: SettingsTab, color: Color) -> Element<'a, UiMessage> {
    match tab {
        SettingsTab::General => icons::settings(14.0, color).into(),
        SettingsTab::Playback => icons::headphones(14.0, color).into(),
        SettingsTab::Downloads => icons::download(14.0, color).into(),
        SettingsTab::Integrations => icons::sparkles(14.0, color).into(),
        SettingsTab::Shortcuts => icons::keyboard(14.0, color).into(),
        SettingsTab::About => icons::info(14.0, color).into(),
    }
}

// ---------------------------------------------------------------------------
// 1. General Tab
// ---------------------------------------------------------------------------

fn general_tab<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let account_card = account_section(state, p);

    // Appearance card
    let scheme_control = segmented_buttons(
        vec![
            (
                row![
                    icons::moon(
                        13.0,
                        if state.config.appearance.scheme == AppearanceScheme::Dark {
                            p.on_accent
                        } else {
                            p.ink2
                        },
                    ),
                    text("Dark")
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(6.0)
                .align_y(Alignment::Center)
                .into(),
                state.config.appearance.scheme == AppearanceScheme::Dark,
                UiMessage::SetAppearanceScheme(AppearanceScheme::Dark),
            ),
            (
                row![
                    icons::sun(
                        13.0,
                        if state.config.appearance.scheme == AppearanceScheme::Light {
                            p.on_accent
                        } else {
                            p.ink2
                        },
                    ),
                    text("Light")
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(6.0)
                .align_y(Alignment::Center)
                .into(),
                state.config.appearance.scheme == AppearanceScheme::Light,
                UiMessage::SetAppearanceScheme(AppearanceScheme::Light),
            ),
            (
                row![
                    icons::monitor(
                        13.0,
                        if state.config.appearance.scheme == AppearanceScheme::System {
                            p.on_accent
                        } else {
                            p.ink2
                        },
                    ),
                    text("System")
                        .size(12.5)
                        .font(FONT_MEDIUM)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(6.0)
                .align_y(Alignment::Center)
                .into(),
                state.config.appearance.scheme == AppearanceScheme::System,
                UiMessage::SetAppearanceScheme(AppearanceScheme::System),
            ),
        ],
        p,
    );

    let tray_control = segmented_buttons(
        vec![
            (
                text("Auto")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None)
                    .into(),
                state.config.appearance.tray_icon_style == TrayIconStyle::Auto,
                UiMessage::SetTrayIconStyle(TrayIconStyle::Auto),
            ),
            (
                text("White")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None)
                    .into(),
                state.config.appearance.tray_icon_style == TrayIconStyle::White,
                UiMessage::SetTrayIconStyle(TrayIconStyle::White),
            ),
            (
                text("Black")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None)
                    .into(),
                state.config.appearance.tray_icon_style == TrayIconStyle::Black,
                UiMessage::SetTrayIconStyle(TrayIconStyle::Black),
            ),
        ],
        p,
    );

    let mut appearance_rows: Vec<Element<'a, UiMessage>> = vec![
        setting_row(
            "Appearance",
            "Choose a dark, light, or system-matched theme.",
            scheme_control,
            p,
        ),
        setting_row(
            "Colour from artwork",
            "Subtly tint the interface using colours from the current album cover.",
            toggle_switch(
                state.config.appearance.colour_from_artwork,
                false,
                p,
                UiMessage::ToggleColourFromArtwork,
            ),
            p,
        ),
        setting_row(
            "Tray icon style",
            "Pick an icon colour that stands out against your taskbar or menu bar.",
            tray_control,
            p,
        ),
    ];

    if let Some(err) = state
        .integrations
        .tray_err
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        appearance_rows.push(status_callout(err, false, p));
    }

    let appearance_card = settings_card("Appearance", appearance_rows, p);

    // Desktop behavior card
    let behavior_card = settings_card(
        "Desktop & notifications",
        vec![
            setting_row(
                "Launch on boot",
                "Open YTMusic automatically when you sign in to your computer.",
                toggle_switch(
                    state.config.playback.start_on_boot,
                    false,
                    p,
                    UiMessage::ToggleStartOnBoot,
                ),
                p,
            ),
            setting_row(
                "Hide to tray on close",
                "Keep music playing in the background when you close the window.",
                toggle_switch(
                    state.config.playback.hide_to_tray_on_close,
                    false,
                    p,
                    UiMessage::ToggleHideToTray,
                ),
                p,
            ),
            setting_row(
                "Track change notifications",
                "Show a desktop notification whenever a new track begins.",
                toggle_switch(
                    state.config.playback.notify_on_track_change,
                    false,
                    p,
                    UiMessage::ToggleNotifyOnTrackChange,
                ),
                p,
            ),
        ],
        p,
    );

    column![account_card, appearance_card, behavior_card]
        .spacing(16.0)
        .width(Length::Fill)
        .into()
}

fn account_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let avatar: Element<'a, UiMessage> = if let Some(handle) = state
        .account
        .avatar
        .as_deref()
        .filter(|u| !u.is_empty())
        .and_then(|u| state.images.get(u))
        .cloned()
    {
        let img = image(handle)
            .width(Length::Fixed(48.0))
            .height(Length::Fixed(48.0))
            .content_fit(ContentFit::Cover)
            .border_radius(border::radius(24.0));

        container(img)
            .width(Length::Fixed(48.0))
            .height(Length::Fixed(48.0))
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(p.raise)),
                border: Border {
                    color: p.border,
                    width: 1.0,
                    radius: 24.0.into(),
                },
                ..container::Style::default()
            })
            .into()
    } else {
        container(icons::user(22.0, if state.account.signed_in { p.accent } else { p.ink3 }))
            .width(Length::Fixed(48.0))
            .height(Length::Fixed(48.0))
            .center(Length::Fixed(48.0))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(p.raise)),
                border: Border {
                    color: p.border,
                    width: 1.0,
                    radius: 24.0.into(),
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

        let mut name_row = Row::new()
            .spacing(8.0)
            .align_y(Alignment::Center)
            .push(
                text(display_name)
                    .size(15.5)
                    .font(FONT_SEMIBOLD)
                    .color(p.ink)
                    .shaping(text::Shaping::Auto),
            );

        if state.account.premium {
            name_row = name_row.push(
                container(
                    text("Premium")
                        .size(10.5)
                        .font(FONT_BOLD)
                        .color(p.accent)
                        .wrapping(text::Wrapping::None),
                )
                .padding([2.0, 8.0])
                .style(move |_theme: &Theme| container::Style {
                    background: Some(Background::Color(p.accent.scale_alpha(0.16))),
                    border: Border {
                        color: p.accent.scale_alpha(0.32),
                        width: 1.0,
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
                .size(12.5)
                .color(p.ink2)
                .shaping(text::Shaping::Auto),
        ]
        .spacing(3.0)
        .width(Length::Fill);

        let sign_out_btn = button(
            row![
                icons::log_out(14.0, p.ink),
                text("Sign out")
                    .size(13.0)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Alignment::Center),
        )
        .padding([8.0, 14.0])
        .style(theme::pill_button_style(p, false))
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
                .size(12.5)
                .color(p.ink2)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(3.0)
        .width(Length::Fill);

        let sign_in_btn = button(
            row![
                icons::log_in(14.0, p.on_accent),
                text("Sign in")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Alignment::Center),
        )
        .padding([9.0, 18.0])
        .style(theme::accent_button_style(p))
        .on_press(UiMessage::OpenSignInModal);

        row![avatar, info_col, sign_in_btn]
            .spacing(14.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into()
    };

    container(content)
        .width(Length::Fill)
        .padding([16.0, 20.0])
        .style(move |_theme: &Theme| theme::glass_card_style(p, 16.0))
        .into()
}

// ---------------------------------------------------------------------------
// 2. Playback Tab
// ---------------------------------------------------------------------------

fn playback_tab<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let audio_control = segmented_buttons(
        vec![
            (
                text("Low")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None)
                    .into(),
                state.config.quality.audio == AudioQuality::Low,
                UiMessage::SetAudioQuality(AudioQuality::Low),
            ),
            (
                text("Normal")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None)
                    .into(),
                state.config.quality.audio == AudioQuality::Normal,
                UiMessage::SetAudioQuality(AudioQuality::Normal),
            ),
            (
                text("High")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None)
                    .into(),
                state.config.quality.audio == AudioQuality::High,
                UiMessage::SetAudioQuality(AudioQuality::High),
            ),
        ],
        p,
    );

    let mut video_pills = Row::new().spacing(6.0).align_y(Alignment::Center);
    for quality in VIDEO_QUALITIES {
        let active = state.config.quality.video == quality;
        let pill = button(
            text(quality.label())
                .size(12.0)
                .font(if active { FONT_SEMIBOLD } else { FONT_MEDIUM })
                .wrapping(text::Wrapping::None),
        )
        .padding([6.0, 11.0])
        .style(theme::pill_button_style(p, active))
        .on_press(UiMessage::SetVideoQuality(quality));
        video_pills = video_pills.push(pill);
    }

    let video_quality_block = column![
        text("Video quality")
            .size(14.0)
            .font(FONT_MEDIUM)
            .color(p.ink),
        text("Maximum resolution used when playing music videos.")
            .size(12.5)
            .color(p.ink2)
            .wrapping(text::Wrapping::WordOrGlyph),
        video_pills
            .width(Length::Fill)
            .wrap()
            .vertical_spacing(6.0),
    ]
    .spacing(8.0)
    .width(Length::Fill);

    let quality_card = settings_card(
        "Streaming quality & video",
        vec![
            setting_row(
                "Audio quality",
                "Higher quality sounds richer and uses slightly more bandwidth.",
                audio_control,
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
                p,
            ),
        ],
        p,
    );

    let resume_enabled = state.config.playback.continue_where_left_off;
    let resume_card = settings_card(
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
                p,
            ),
        ],
        p,
    );

    column![quality_card, resume_card]
        .spacing(16.0)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// 3. Downloads Tab
// ---------------------------------------------------------------------------

fn downloads_tab<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let quality_control = segmented_buttons(
        vec![
            (
                text("Best")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None)
                    .into(),
                state.config.downloads.quality == DownloadQuality::Best,
                UiMessage::SetDownloadQuality(DownloadQuality::Best),
            ),
            (
                text("High")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None)
                    .into(),
                state.config.downloads.quality == DownloadQuality::High,
                UiMessage::SetDownloadQuality(DownloadQuality::High),
            ),
            (
                text("Normal")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None)
                    .into(),
                state.config.downloads.quality == DownloadQuality::Normal,
                UiMessage::SetDownloadQuality(DownloadQuality::Normal),
            ),
        ],
        p,
    );

    let offline_card = settings_card(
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
                p,
            ),
            setting_row(
                "Download quality",
                "Audio quality used when saving tracks for offline playback.",
                quality_control,
                p,
            ),
        ],
        p,
    );

    // Download folder path + Change / Open buttons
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

    let path_box = container(
        text(folder_path)
            .size(12.5)
            .font(Font::MONOSPACE)
            .color(p.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(Length::Fill)
    .padding([9.0, 12.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(p.ground)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    });

    let change_folder_btn = button(
        text("Change folder")
            .size(13.0)
            .font(FONT_MEDIUM)
            .wrapping(text::Wrapping::None),
    )
    .padding([8.0, 14.0])
    .style(theme::pill_button_style(p, false))
    .on_press(UiMessage::ChooseDownloadsFolder);

    let open_folder_btn = button(
        row![
            icons::folder(14.0, p.ink2),
            text("Open folder")
                .size(13.0)
                .font(FONT_MEDIUM)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
    )
    .padding([8.0, 14.0])
    .style(theme::pill_button_style(p, false))
    .on_press(UiMessage::OpenDownloadsFolder);

    let folder_block = column![
        text("Download folder")
            .size(14.0)
            .font(FONT_MEDIUM)
            .color(p.ink),
        text("Where offline audio files and album covers are stored.")
            .size(12.5)
            .color(p.ink2)
            .wrapping(text::Wrapping::WordOrGlyph),
        path_box,
        row![change_folder_btn, open_folder_btn]
            .spacing(10.0)
            .align_y(Alignment::Center),
    ]
    .spacing(8.0)
    .width(Length::Fill);

    // Download engine status row
    let engine_block = download_engine_block(state, p);

    let storage_card = settings_card("Storage & download engine", vec![folder_block.into(), engine_block], p);

    column![offline_card, storage_card]
        .spacing(16.0)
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
                icons::check_circle(15.0, p.success).into(),
                label,
                p.success,
                None,
            )
        }
        EngineStatus::Updating => (
            icons::refresh(14.0, p.accent).into(),
            "Updating…".to_owned(),
            p.accent,
            Some("Checking for the latest fallback download engine."),
        ),
        EngineStatus::Missing => (
            icons::alert(15.0, p.danger).into(),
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
                .size(12.0)
                .font(FONT_SEMIBOLD)
                .color(badge_color)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center),
    )
    .padding([5.0, 11.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(badge_color.scale_alpha(if p.dark {
            0.14
        } else {
            0.10
        }))),
        border: Border {
            color: badge_color.scale_alpha(0.32),
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let mut col = Column::new().spacing(8.0).width(Length::Fill).push(
        row![
            column![
                text("Download engine")
                    .size(14.0)
                    .font(FONT_MEDIUM)
                    .color(p.ink),
                text("Status of the optional fallback helper for saving tracks.")
                    .size(12.5)
                    .color(p.ink2)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(2.0)
            .width(Length::Fill),
            status_pill,
        ]
        .spacing(16.0)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    );

    if let Some(hint) = note {
        col = col.push(
            text(hint)
                .size(12.0)
                .color(p.ink3)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }

    col.into()
}

// ---------------------------------------------------------------------------
// 4. Integrations Tab
// ---------------------------------------------------------------------------

fn integrations_tab<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    // System Media Controls
    let mut media_rows: Vec<Element<'a, UiMessage>> = vec![setting_row(
        "System media controls",
        "Show the current track and respond to media keys in your desktop environment.",
        toggle_switch(
            state.config.integrations.media_controls,
            false,
            p,
            UiMessage::ToggleMediaControls,
        ),
        p,
    )];
    if let Some(err) = state
        .integrations
        .media_controls_err
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        media_rows.push(status_callout(err, false, p));
    }
    let media_card = settings_card("Desktop media controls", media_rows, p);

    // Discord Rich Presence
    let discord_on = state.config.integrations.discord_presence;
    let mut discord_rows: Vec<Element<'a, UiMessage>> = vec![
        setting_row(
            "Discord Rich Presence",
            "Share what you're listening to on your Discord profile.",
            toggle_switch(discord_on, false, p, UiMessage::ToggleDiscordPresence),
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
            p,
        ),
    ];
    if let Some(err) = state
        .integrations
        .discord_err
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        discord_rows.push(status_callout(err, false, p));
    }
    let discord_card = settings_card("Discord", discord_rows, p);

    // Last.fm Scrobbling
    let lastfm_card = lastfm_section(state, p);

    // Companion Remote API
    let companion_card = companion_section(state, p);

    column![media_card, discord_card, lastfm_card, companion_card]
        .spacing(16.0)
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

    let mut rows: Vec<Element<'a, UiMessage>> = vec![setting_row(
        "Scrobble to Last.fm",
        "Send your plays and Now Playing updates to your Last.fm profile.",
        toggle_switch(
            state.config.integrations.lastfm_enabled,
            false,
            p,
            UiMessage::ToggleLastFm,
        ),
        p,
    )];

    // Connection row
    let connection_row: Element<'a, UiMessage> = if connected {
        let connected_label = match username {
            Some(user) => format!("Connected as {user}"),
            None => "Connected to Last.fm".to_owned(),
        };
        let disconnect_btn = button(
            text("Disconnect")
                .size(13.0)
                .font(FONT_MEDIUM)
                .color(p.danger)
                .wrapping(text::Wrapping::None),
        )
        .padding([7.0, 14.0])
        .style(subtle_danger_button_style(p))
        .on_press(UiMessage::LastFmDisconnect);

        row![
            icons::check_circle(16.0, p.success),
            text(connected_label)
                .size(13.5)
                .font(FONT_MEDIUM)
                .color(p.ink)
                .shaping(text::Shaping::Auto),
            space::horizontal(),
            disconnect_btn,
        ]
        .spacing(8.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
    } else if state.integrations.lastfm_auth_pending {
        let finish_btn = button(
            text("Complete connection")
                .size(13.0)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        )
        .padding([8.0, 16.0])
        .style(theme::accent_button_style(p))
        .on_press(UiMessage::LastFmFinishAuth);

        let restart_btn = button(
            text("Open again")
                .size(12.5)
                .font(FONT_MEDIUM)
                .wrapping(text::Wrapping::None),
        )
        .padding([8.0, 12.0])
        .style(theme::ghost_button_style(p))
        .on_press(UiMessage::LastFmStartAuth);

        column![
            text("Approve access in your browser, then select Complete connection.")
                .size(12.5)
                .color(p.ink2)
                .wrapping(text::Wrapping::WordOrGlyph),
            row![finish_btn, restart_btn]
                .spacing(8.0)
                .align_y(Alignment::Center),
        ]
        .spacing(8.0)
        .width(Length::Fill)
        .into()
    } else {
        let connect_btn = button(
            row![
                icons::external(14.0, p.on_accent),
                text("Connect Last.fm")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(7.0)
            .align_y(Alignment::Center),
        )
        .padding([8.0, 16.0])
        .style(theme::accent_button_style(p))
        .on_press(UiMessage::LastFmStartAuth);

        row![
            text("Link your Last.fm account to start scrobbling.")
                .size(13.0)
                .color(p.ink2)
                .width(Length::Fill),
            connect_btn,
        ]
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
    };
    rows.push(connection_row);

    // Optional API Key & Secret inputs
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

    let creds_block = column![
        text("Custom API credentials (optional)")
            .size(13.0)
            .font(FONT_SEMIBOLD)
            .color(p.ink2),
        text("Leave blank to use default credentials, or supply your own Last.fm API key and secret.")
            .size(12.0)
            .color(p.ink3)
            .wrapping(text::Wrapping::WordOrGlyph),
        row![
            column![
                text("API key").size(12.0).color(p.ink2),
                text_input("Optional API key", api_key_val)
                    .padding([8.0, 12.0])
                    .size(13.0)
                    .font(Font::MONOSPACE)
                    .style(settings_text_input_style(p))
                    .on_input(UiMessage::LastFmApiKeyChanged),
            ]
            .spacing(5.0)
            .width(Length::FillPortion(1)),
            column![
                text("API secret").size(12.0).color(p.ink2),
                text_input("Optional API secret", api_secret_val)
                    .padding([8.0, 12.0])
                    .size(13.0)
                    .font(Font::MONOSPACE)
                    .secure(true)
                    .style(settings_text_input_style(p))
                    .on_input(UiMessage::LastFmApiSecretChanged),
            ]
            .spacing(5.0)
            .width(Length::FillPortion(1)),
        ]
        .spacing(12.0)
        .width(Length::Fill),
    ]
    .spacing(8.0)
    .width(Length::Fill);

    rows.push(creds_block.into());

    if let Some(err) = state
        .integrations
        .lastfm_err
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        rows.push(status_callout(err, true, p));
    }

    settings_card("Last.fm", rows, p)
}

fn companion_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let companion_on = state.config.integrations.companion_server;
    let port_text = state.config.integrations.companion_port.to_string();

    let port_input = text_input("9863", &port_text)
        .width(Length::Fixed(96.0))
        .padding([7.0, 11.0])
        .size(13.0)
        .font(Font::MONOSPACE)
        .style(settings_text_input_style(p))
        .on_input(UiMessage::CompanionPortChanged);

    let mut rows: Vec<Element<'a, UiMessage>> = vec![
        setting_row(
            "Companion remote API",
            "Let trusted companion apps on your local network control playback.",
            toggle_switch(companion_on, false, p, UiMessage::ToggleCompanionServer),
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
            p,
        ),
        setting_row(
            "Server port",
            "Local port used by the companion server (default 9863).",
            port_input.into(),
            p,
        ),
    ];

    if !state.integrations.companion_apps.is_empty() {
        let mut apps_col = Column::new().spacing(8.0).width(Length::Fill).push(
            text("Authorized remote apps")
                .size(13.0)
                .font(FONT_SEMIBOLD)
                .color(p.ink2),
        );

        for (app_id, app_name, app_version) in &state.integrations.companion_apps {
            let label = if app_version.trim().is_empty() {
                app_name.clone()
            } else {
                format!("{app_name} · {app_version}")
            };

            let revoke_btn = button(
                text("Revoke")
                    .size(12.5)
                    .font(FONT_MEDIUM)
                    .color(p.danger)
                    .wrapping(text::Wrapping::None),
            )
            .padding([6.0, 12.0])
            .style(subtle_danger_button_style(p))
            .on_press(UiMessage::CompanionRevokeApp(app_id.clone()));

            let app_row = container(
                row![
                    text(label)
                        .size(13.5)
                        .font(FONT_MEDIUM)
                        .color(p.ink)
                        .width(Length::Fill)
                        .shaping(text::Shaping::Auto),
                    revoke_btn,
                ]
                .spacing(12.0)
                .align_y(Alignment::Center)
                .width(Length::Fill),
            )
            .padding([9.0, 12.0])
            .width(Length::Fill)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(p.ground)),
                border: Border {
                    color: p.border,
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            });

            apps_col = apps_col.push(app_row);
        }

        rows.push(apps_col.into());
    } else if companion_on {
        rows.push(
            text("No remote apps have been authorized yet.")
                .size(12.5)
                .color(p.ink3)
                .into(),
        );
    }

    if let Some(err) = state
        .integrations
        .companion_err
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        rows.push(status_callout(err, true, p));
    }

    settings_card("Companion remote", rows, p)
}

// ---------------------------------------------------------------------------
// 5. Shortcuts Tab
// ---------------------------------------------------------------------------

fn shortcuts_tab<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let mut rows: Vec<Element<'a, UiMessage>> = Vec::new();

    rows.push(
        text("Control playback from anywhere on your desktop. Click a shortcut to record a new key combination.")
            .size(12.5)
            .color(p.ink2)
            .wrapping(text::Wrapping::WordOrGlyph)
            .into(),
    );

    if let Some(err) = state
        .integrations
        .hotkeys_err
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        rows.push(status_callout(err, false, p));
    } else if is_wayland_session() {
        rows.push(status_callout(
            "Global shortcuts are not supported directly on Wayland sessions. Use your desktop environment's media key settings, or use the in-app shortcuts below.",
            false,
            p,
        ));
    }

    if state.integrations.recording_hotkey.is_some() {
        rows.push(
            container(
                row![
                    icons::keyboard(15.0, p.accent),
                    text("Recording shortcut — press your desired key combination, or press Esc to cancel.")
                        .size(12.5)
                        .color(p.accent)
                        .wrapping(text::Wrapping::WordOrGlyph),
                ]
                .spacing(8.0)
                .align_y(Alignment::Center),
            )
            .padding([9.0, 12.0])
            .width(Length::Fill)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(p.accent.scale_alpha(if p.dark {
                    0.14
                } else {
                    0.10
                }))),
                border: Border {
                    color: p.accent.scale_alpha(0.38),
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            })
            .into(),
        );
    }

    for slot in HotkeySlot::ALL {
        let binding = hotkey_binding(&state.config.hotkeys, slot);
        let recording = state.integrations.recording_hotkey == Some(slot);
        rows.push(keybind_chip(
            slot.label(),
            binding,
            recording,
            p,
            UiMessage::StartRecordHotkey(slot),
            UiMessage::ClearHotkey(slot),
        ));
    }

    let global_card = settings_card("Global shortcuts", rows, p);

    let open_sheet_btn = button(
        row![
            icons::keyboard(14.0, p.ink),
            text("Open keyboard shortcuts")
                .size(13.0)
                .font(FONT_MEDIUM)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
    )
    .padding([8.0, 14.0])
    .style(theme::pill_button_style(p, false))
    .on_press(UiMessage::ToggleShortcutSheet);

    let in_app_card = settings_card(
        "In-app shortcuts",
        vec![setting_row(
            "Keyboard shortcut reference",
            "Browse all built-in playback, queue, and navigation shortcuts.",
            open_sheet_btn.into(),
            p,
        )],
        p,
    );

    column![global_card, in_app_card]
        .spacing(16.0)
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
    let app_badge = container(icons::music(24.0, p.on_accent))
        .width(Length::Fixed(52.0))
        .height(Length::Fixed(52.0))
        .center(Length::Fixed(52.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.accent)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 14.0.into(),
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
    .padding([3.0, 9.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(p.raise)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let repo_btn = button(
        row![
            icons::external(14.0, p.ink),
            text("GitHub repository")
                .size(13.0)
                .font(FONT_MEDIUM)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
    )
    .padding([8.0, 14.0])
    .style(theme::pill_button_style(p, false))
    .on_press(UiMessage::OpenUrlExternal(REPO_URL.to_owned()));

    let identity_card = container(
        column![
            row![
                app_badge,
                column![
                    row![
                        text("YTMusic")
                            .size(21.0)
                            .font(FONT_BOLD)
                            .color(p.ink),
                        version_pill,
                    ]
                    .spacing(10.0)
                    .align_y(Alignment::Center),
                    text("A fast, native YouTube Music desktop player.")
                        .size(13.0)
                        .color(p.ink2),
                ]
                .spacing(4.0)
                .width(Length::Fill),
                repo_btn,
            ]
            .spacing(14.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
            hairline_divider(p),
            text("Licensed under the MIT License.")
                .size(12.5)
                .color(p.ink3),
        ]
        .spacing(14.0)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([18.0, 20.0])
    .style(move |_theme: &Theme| theme::glass_card_style(p, 16.0));

    // Updates card
    let checking = state.integrations.update_checking;
    let check_now_btn = button(
        row![
            icons::refresh(13.5, if checking { p.ink3 } else { p.ink }),
            text(if checking { "Checking…" } else { "Check now" })
                .size(13.0)
                .font(FONT_MEDIUM)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
    )
    .padding([8.0, 14.0])
    .style(theme::pill_button_style(p, false))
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

    let check_row = row![
        column![
            text("Software updates")
                .size(14.0)
                .font(FONT_MEDIUM)
                .color(p.ink),
            text(status_subtitle)
                .size(12.5)
                .color(if state.integrations.update_info.is_some() {
                    p.accent
                } else {
                    p.ink2
                })
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(3.0)
        .width(Length::Fill),
        check_now_btn,
    ]
    .spacing(16.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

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
            p,
        ),
        check_row.into(),
    ];

    if let Some(info) = state.integrations.update_info.as_ref() {
        update_rows.push(update_info_panel(info, p));
    }

    let updates_card = settings_card("Updates", update_rows, p);

    column![identity_card, updates_card]
        .spacing(16.0)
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
        background: Some(Background::Color(p.accent.scale_alpha(0.16))),
        border: Border {
            color: p.accent.scale_alpha(0.32),
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let open_release_btn = button(
        row![
            icons::external(14.0, p.on_accent),
            text("Open release page")
                .size(13.0)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
    )
    .padding([8.0, 16.0])
    .style(theme::accent_button_style(p))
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
            container(
                text(clean_notes)
                    .size(12.5)
                    .line_height(1.45)
                    .color(p.ink2)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            )
            .width(Length::Fill)
            .padding([10.0, 12.0])
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(p.ground)),
                border: Border {
                    color: p.border,
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..container::Style::default()
            }),
        );
    }

    container(body)
        .width(Length::Fill)
        .padding([14.0, 16.0])
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.accent.scale_alpha(if p.dark {
                0.08
            } else {
                0.06
            }))),
            border: Border {
                color: p.accent.scale_alpha(0.30),
                width: 1.0,
                radius: 12.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

// ---------------------------------------------------------------------------
// Shared Settings Layout Primitives & Helpers
// ---------------------------------------------------------------------------

fn settings_card<'a>(
    title: &'static str,
    rows: Vec<Element<'a, UiMessage>>,
    p: Palette,
) -> Element<'a, UiMessage> {
    let mut col = Column::new().spacing(14.0).width(Length::Fill).push(
        text(title)
            .size(15.5)
            .font(FONT_BOLD)
            .color(p.ink),
    );

    for (idx, row_el) in rows.into_iter().enumerate() {
        if idx > 0 {
            col = col.push(hairline_divider(p));
        }
        col = col.push(row_el);
    }

    container(col)
        .width(Length::Fill)
        .padding([18.0, 20.0])
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(p.ink),
            background: Some(Background::Color(p.surface)),
            border: Border {
                color: p.border,
                width: 1.0,
                radius: 16.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn setting_row<'a>(
    title: &'static str,
    description: &'static str,
    control: Element<'a, UiMessage>,
    p: Palette,
) -> Element<'a, UiMessage> {
    let label_col = column![
        text(title).size(14.0).font(FONT_MEDIUM).color(p.ink),
        text(description)
            .size(12.5)
            .line_height(1.35)
            .color(p.ink2)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(3.0)
    .width(Length::Fill);

    row![label_col, control]
        .spacing(18.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

fn segmented_buttons<'a>(
    options: Vec<(Element<'a, UiMessage>, bool, UiMessage)>,
    p: Palette,
) -> Element<'a, UiMessage> {
    let mut strip = Row::new().spacing(4.0).align_y(Alignment::Center);

    for (label, active, msg) in options {
        let btn = button(label)
            .padding([6.0, 12.0])
            .style(segmented_item_style(p, active))
            .on_press(msg);
        strip = strip.push(btn);
    }

    container(strip)
        .padding(3.0)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.ground)),
            border: Border {
                color: p.border,
                width: 1.0,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn status_callout<'a>(message: &'a str, is_error: bool, p: Palette) -> Element<'a, UiMessage> {
    let tone = if is_error { p.danger } else { p.ink2 };
    let bg = if is_error {
        p.danger.scale_alpha(if p.dark { 0.13 } else { 0.08 })
    } else {
        p.raise
    };
    let rim = if is_error {
        p.danger.scale_alpha(0.36)
    } else {
        p.border
    };
    let icon = if is_error {
        icons::alert(15.0, p.danger)
    } else {
        icons::info(15.0, p.ink2)
    };

    container(
        row![
            icon,
            text(message)
                .size(12.5)
                .line_height(1.35)
                .color(tone)
                .width(Length::Fill)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(8.0)
        .align_y(Vertical::Center),
    )
    .padding([9.0, 12.0])
    .width(Length::Fill)
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: rim,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn hairline_divider<'a>(p: Palette) -> Element<'a, UiMessage> {
    rule::horizontal(1.0)
        .style(move |_theme: &Theme| rule::Style {
            color: p.border,
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        })
        .into()
}

fn is_wayland_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
            return true;
        }
        std::env::var("XDG_SESSION_TYPE")
            .is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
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
// Component Styles
// ---------------------------------------------------------------------------

fn segmented_item_style(
    p: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 7.0.into(),
        };

        if active {
            let bg = match status {
                button::Status::Hovered => p.accent_hover,
                button::Status::Pressed => p.accent.scale_alpha(0.90),
                _ => p.accent,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                text_color: p.on_accent,
                border,
                ..button::Style::default()
            }
        } else {
            match status {
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(p.raise)),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(p.raise2)),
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

fn subtle_danger_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.danger.scale_alpha(if p.dark { 0.16 } else { 0.10 });
    let press_bg = p.danger.scale_alpha(if p.dark { 0.24 } else { 0.16 });

    move |_theme, status| {
        let border = Border {
            color: p.danger.scale_alpha(0.32),
            width: 1.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.danger.scale_alpha(0.06))),
                text_color: p.danger,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(hover_bg)),
                text_color: p.danger,
                border: Border {
                    color: p.danger.scale_alpha(0.55),
                    ..border
                },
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
                border: Border {
                    color: p.danger.scale_alpha(0.18),
                    ..border
                },
                ..button::Style::default()
            },
        }
    }
}

fn settings_text_input_style(p: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    let selection = p.accent.scale_alpha(0.32);

    move |_theme, status| {
        let active = text_input::Style {
            background: Background::Color(p.ground),
            border: Border {
                color: p.border,
                width: 1.0,
                radius: 9.0.into(),
            },
            icon: p.ink3,
            placeholder: p.ink3,
            value: p.ink,
            selection,
        };

        match status {
            text_input::Status::Active => active,
            text_input::Status::Hovered => text_input::Style {
                border: Border {
                    color: p.border_strong,
                    ..active.border
                },
                ..active
            },
            text_input::Status::Focused { .. } => text_input::Style {
                border: Border {
                    color: p.accent,
                    width: 1.5,
                    ..active.border
                },
                ..active
            },
            text_input::Status::Disabled => text_input::Style {
                background: Background::Color(p.raise.scale_alpha(0.55)),
                border: Border {
                    color: p.border.scale_alpha(0.55),
                    ..active.border
                },
                value: p.ink3,
                placeholder: p.ink3.scale_alpha(0.70),
                ..active
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn settings_view_builds_for_every_tab() {
        let mut state = UiState::default();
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

        for tab in SettingsTab::ALL {
            let _ = settings_view(&state, tab);
        }
    }
}

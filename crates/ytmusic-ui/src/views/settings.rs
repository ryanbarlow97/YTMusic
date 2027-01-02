//! The settings, as in Electron's `SettingsView.vue`: one row for each, under tabs.

use std::borrow::Cow;
use std::fmt;

use iced::alignment::Vertical;
use iced::overlay;
use iced::widget::{
    button, column, container, pick_list, row, rule, space, stack, text, text_input,
};
use iced::{Alignment, Border, Color, Element, Length, Padding, Shadow, Theme, Vector, border};
use ytmusic_core::{
    AppearanceScheme, AudioQuality, DownloadQuality, EngineStatus, HotkeysSettings, SettingsTab,
    TrayIconStyle, VideoQuality,
};

use crate::icons;
use crate::overlays::sound_panel::sound_quality_subtitle;
use crate::state::{HotkeySlot, UiMessage, UiState, UpdateStep};
use crate::theme::{self, FONT_MEDIUM, FONT_SEMIBOLD, Palette};
use crate::views::downloads::format_bytes;
use crate::views::home_browse::{main_pane_width, page_pad_x, page_title};
use crate::widgets::controls::{
    SEEK_TRACK_INSET, SeekBar, SeekBarProps, icon_button, keybind_field, toggle_switch,
};
use crate::widgets::tip::tip;

const REPO_URL: &str = "https://github.com/ryanbarlow97/YTMusic";
const FALLBACK_RELEASE_URL: &str = "https://github.com/ryanbarlow97/YTMusic/releases/latest";

const TABS: [(SettingsTab, &str); 7] = [
    (SettingsTab::General, "General"),
    (SettingsTab::Look, "Look"),
    (SettingsTab::Playback, "Playback"),
    (SettingsTab::Downloads, "Downloads"),
    (SettingsTab::Integrations, "Connections"),
    (SettingsTab::Shortcuts, "Global shortcuts"),
    (SettingsTab::About, "About"),
];

type Rows<'a> = Vec<Element<'a, UiMessage>>;

pub fn settings_view(state: &UiState, tab: SettingsTab) -> Element<'_, UiMessage> {
    let p = state.palette;
    let rows = match tab {
        SettingsTab::General => general(state, p),
        SettingsTab::Look => look(state, p),
        SettingsTab::Playback => playback(state, p),
        SettingsTab::Downloads => downloads(state, p),
        SettingsTab::Integrations => connections(state, p),
        SettingsTab::Shortcuts => shortcuts(state, p),
        SettingsTab::About => about(state, p),
    };
    let needs_restart = state.config.appearance.without_card != state.is_without_card;
    let page = column![
        page_title(state, "Settings"),
        tabs(tab, main_pane_width(state) <= 680.0, p),
    ]
    .push(needs_restart.then(|| restart(p)))
    .push(column(rows));
    let pad = page_pad_x(state);
    let page = container(page.spacing(18.0).width(Length::Fill))
        .max_width(860.0)
        .padding(Padding::from([28.0, pad]).bottom(172.0));
    container(page).width(Length::Fill).into()
}

/// Words with a line below them, or pills where there is little room.
fn tabs<'a>(current: SettingsTab, is_narrow: bool, p: Palette) -> Element<'a, UiMessage> {
    let tab = |(tab, name): (SettingsTab, &'static str)| -> Element<'a, UiMessage> {
        let is_here = tab == current;
        let (size, height, side) = if is_narrow {
            (13.5, 32.0, 13.0)
        } else {
            (15.0, 41.0, 0.0)
        };
        let words = text(name)
            .size(size)
            .font(FONT_SEMIBOLD)
            .wrapping(text::Wrapping::None);
        let line = (is_here && !is_narrow).then(|| {
            let line = container(space()).width(Length::Fill).height(2.0);
            let line = line.style(move |_| container::background(p.accent));
            container(line).align_bottom(Length::Fill)
        });
        let content = stack![container(words).center_y(Length::Fill)].push(line);
        button(content)
            .height(height)
            .padding([0.0, side])
            .style(move |_, status| {
                let is_over = matches!(status, button::Status::Hovered | button::Status::Pressed);
                let (background, colour) = match (is_narrow, is_here) {
                    (true, true) => (Some(p.ink), p.well),
                    (true, false) => {
                        let shade = if is_over { 0.15 } else { 0.09 };
                        let colour = if is_over { p.ink } else { p.ink2 };
                        (Some(p.ink.scale_alpha(shade)), colour)
                    }
                    (false, _) if is_here || is_over => (None, p.ink),
                    (false, _) => (None, p.ink2),
                };
                button::Style {
                    background: background.map(Into::into),
                    text_color: colour,
                    border: border::rounded(if is_narrow { 16.0 } else { 0.0 }),
                    ..button::Style::default()
                }
            })
            .on_press(UiMessage::SelectSettingsTab(tab))
            .into()
    };
    let below = || {
        rule::horizontal(1.0).style(move |_: &Theme| rule::Style {
            color: p.ink.scale_alpha(0.14),
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        })
    };
    let all = row(TABS.map(tab));
    if is_narrow {
        let all = all.spacing(8.0).wrap().vertical_spacing(8.0);
        return column![all, below()].spacing(14.0).into();
    }
    let line = container(below()).align_bottom(Length::Fill);
    container(stack![line, all.spacing(20.0)])
        .height(41.0)
        .into()
}

fn restart<'a>(p: Palette) -> Element<'a, UiMessage> {
    let words = text("Restart the app to apply this change.").size(14.0);
    let now = main_action(p, "Restart now", UiMessage::RestartApp);
    let words = container(words.color(p.ink)).width(Length::Fill);
    container(row![words, now].spacing(16.0).align_y(Alignment::Center))
        .padding(Padding::from([10.0, 10.0]).left(16.0))
        .style(move |_| container::Style {
            background: Some(p.ink.scale_alpha(0.08).into()),
            border: border::rounded(12.0),
            ..container::Style::default()
        })
        .into()
}

// ---------------------------------------------------------------------------
// The tabs
// ---------------------------------------------------------------------------

fn general(state: &UiState, p: Palette) -> Rows<'_> {
    let now = &state.config.playback;
    let tray = state.integrations.tray_err.as_ref();
    let mut rows = vec![
        setting(
            p,
            "Keep playing in the tray when closed",
            tray.map_or("", |_| "This desktop has no tray to keep it in."),
            toggle(p, now.hide_to_tray_on_close, UiMessage::ToggleHideToTray),
        ),
        setting(
            p,
            "Show a notification when the track changes",
            "",
            toggle(
                p,
                now.notify_on_track_change,
                UiMessage::ToggleNotifyOnTrackChange,
            ),
        ),
        setting(
            p,
            "Start when you log in",
            "",
            toggle(p, now.start_on_boot, UiMessage::ToggleStartOnBoot),
        ),
    ];
    let can_hide = tray.is_none() || now.start_in_tray;
    if !cfg!(target_os = "macos") && now.start_on_boot && can_hide {
        rows.push(setting(
            p,
            "Start in the tray",
            "The window stays closed until you open it from there.",
            toggle(p, now.start_in_tray, UiMessage::ToggleStartInTray),
        ));
    }
    // macOS has nothing else that draws
    if !cfg!(target_os = "macos") {
        let without_card = state.config.appearance.without_card;
        rows.push(setting(
            p,
            "Draw without the graphics card",
            "Try this if the window flickers or stays blank. Needs a restart.",
            toggle(p, without_card, UiMessage::ToggleWithoutCard),
        ));
    }
    rows
}

fn look(state: &UiState, p: Palette) -> Rows<'_> {
    let now = &state.config.appearance;
    let zoom = f64::from(now.zoom);
    let mut rows = vec![
        setting(
            p,
            "Theme",
            "",
            choice(
                p,
                now.scheme,
                &[
                    (AppearanceScheme::Dark, "Dark"),
                    (AppearanceScheme::Light, "Light"),
                    (AppearanceScheme::System, "Same as the system"),
                ],
                UiMessage::SetAppearanceScheme,
            ),
        ),
        setting(
            p,
            "Colour the window from the sleeve",
            "The window takes its colours from whatever is playing. Off keeps one calm palette.",
            toggle(
                p,
                now.colour_from_artwork,
                UiMessage::ToggleColourFromArtwork,
            ),
        ),
        setting(
            p,
            "Size of everything",
            "",
            range(p, zoom, [50.0, 200.0], 10.0, |to| {
                UiMessage::SetZoom(to as u16)
            }),
        ),
    ];
    let file = now.stylesheet.as_deref();
    let notes = now.use_stylesheet.then(|| {
        let file = faint(p, file.unwrap_or("No file chosen"));
        let problem = state.stylesheet_problem.map(|why| warning(p, why));
        column![file].push(problem).spacing(4.0).into()
    });
    let choose = now
        .use_stylesheet
        .then(|| action(p, "Choose file", UiMessage::ChooseStylesheet));
    rows.push(setting_with(
        p,
        "Your own stylesheet",
        "A CSS file with colours for this window, such as --accent: #7cf. It reloads when you save it.",
        notes,
        row![]
            .push(choose)
            .push(toggle(p, now.use_stylesheet, UiMessage::ToggleStylesheet))
            .spacing(8.0)
            .align_y(Alignment::Center),
    ));
    if cfg!(target_os = "linux") {
        let styles = [
            (TrayIconStyle::Auto, "Automatic"),
            (TrayIconStyle::White, "White"),
            (TrayIconStyle::Black, "Black"),
        ];
        let style = choice(p, now.tray_icon_style, &styles, UiMessage::SetTrayIconStyle);
        rows.push(setting(p, "Tray icon", "", style));
    }
    rows
}

fn playback(state: &UiState, p: Palette) -> Rows<'_> {
    let now = &state.config.playback;
    let mut rows = vec![
        setting(
            p,
            "Video quality",
            "Videos that were not made in this size are shown in the best one they have.",
            choice(
                p,
                state.config.quality.video,
                &[
                    (VideoQuality::Auto, "Highest"),
                    (VideoQuality::P2160, "2160p"),
                    (VideoQuality::P1440, "1440p"),
                    (VideoQuality::P1080, "1080p"),
                    (VideoQuality::P720, "720p"),
                    (VideoQuality::P480, "480p"),
                    (VideoQuality::P360, "360p"),
                    (VideoQuality::Fitting, "Automatic"),
                ],
                UiMessage::SetVideoQuality,
            ),
        ),
        setting(
            p,
            "Sound quality",
            sound_quality_subtitle(state),
            choice(
                p,
                state.config.quality.audio,
                &[
                    (AudioQuality::High, "High"),
                    (AudioQuality::Normal, "Normal"),
                    (AudioQuality::Low, "Low"),
                ],
                UiMessage::SetAudioQuality,
            ),
        ),
        setting(
            p,
            "Crossfade",
            "Songs fade into one another, but not within an album.",
            choice(
                p,
                now.crossfade_secs,
                &[
                    (0, "Off"),
                    (2, "2 seconds"),
                    (4, "4 seconds"),
                    (6, "6 seconds"),
                    (8, "8 seconds"),
                    (10, "10 seconds"),
                    (12, "12 seconds"),
                ],
                UiMessage::SetCrossfade,
            ),
        ),
        setting(
            p,
            "Pick up where you left off",
            "",
            toggle(
                p,
                now.continue_where_left_off,
                UiMessage::ToggleContinueWhereLeftOff,
            ),
        ),
    ];
    if now.continue_where_left_off {
        rows.push(setting(
            p,
            "Start paused",
            "The last track is loaded but stays paused until you press play.",
            toggle(p, now.continue_paused, UiMessage::ToggleContinuePaused),
        ));
    }
    rows.push(setting(
        p,
        "Skip what is not music",
        "Jumps over spoken intros, skits and credits in videos, where the SponsorBlock community has marked them.",
        toggle(p, now.skip_non_music, UiMessage::ToggleSkipNonMusic),
    ));
    rows.push(setting(
        p,
        "Finer control at low volume",
        "The volume slider follows how loudness is heard, so quiet settings are easier to reach.",
        toggle(
            p,
            state.config.sound.ratio_volume,
            UiMessage::ToggleRatioVolume,
        ),
    ));
    rows.push(setting(
        p,
        "Show track progress on the taskbar",
        "",
        toggle(
            p,
            now.progress_in_taskbar,
            UiMessage::ToggleProgressInTaskbar,
        ),
    ));
    // On Linux the sound server decides which speakers play
    if !cfg!(target_os = "linux") {
        rows.push(setting(
            p,
            "Speaker fill",
            "Plays stereo music through every speaker of a surround setup.",
            toggle(
                p,
                state.config.sound.speaker_fill,
                UiMessage::ToggleSpeakerFill,
            ),
        ));
    }
    rows
}

fn downloads(state: &UiState, p: Palette) -> Rows<'_> {
    let now = &state.config.downloads;
    let kept = &state.downloads;
    let chosen = now.directory.as_deref();
    let folder = [chosen, Some(&kept.directory)]
        .into_iter()
        .flatten()
        .find(|folder| !folder.trim().is_empty());
    let folder = folder.map(|folder| faint(p, folder));
    let folders = row![
        action(p, "Choose folder", UiMessage::ChooseDownloadsFolder),
        action(p, "Open folder", UiMessage::OpenDownloadsFolder),
    ];

    let count = kept.tracks.len();
    let storage = match count {
        0 => "No tracks downloaded yet.".to_owned(),
        1 => format!("1 track taking {}.", format_bytes(kept.total_bytes)),
        _ => format!("{count} tracks taking {}.", format_bytes(kept.total_bytes)),
    };
    let clear = (count > 0).then_some(UiMessage::AskClearDownloads);

    let is_looking = kept.engine_status == EngineStatus::Updating;
    let helper = match (kept.engine_status, kept.engine_version.as_deref()) {
        (EngineStatus::Updating, _) => "Looking for yt-dlp…".to_owned(),
        (EngineStatus::Ready, Some(version)) => format!("Ready, with yt-dlp {version}."),
        (EngineStatus::Ready, None) => "Ready, with yt-dlp.".to_owned(),
        (EngineStatus::Missing, _) => {
            "Ready. The few songs that need yt-dlp as well can be saved once it is installed."
                .to_owned()
        }
    };
    let look = (!is_looking).then_some(UiMessage::LookForDownloadHelper);

    vec![
        setting(
            p,
            "Offline mode",
            "Plays only from your local downloads without streaming from YouTube Music.",
            toggle(p, now.offline_mode, UiMessage::ToggleOfflineMode),
        ),
        setting(
            p,
            "Play downloaded audio when online",
            "Starts downloaded songs, albums and playlists from this computer for instant playback.",
            toggle(p, now.prefer_downloaded, UiMessage::TogglePreferDownloaded),
        ),
        setting(
            p,
            "Download audio quality",
            "Applies to newly downloaded tracks.",
            choice(
                p,
                now.quality,
                &[
                    (DownloadQuality::Best, "Best available"),
                    (DownloadQuality::High, "High (up to 160 kbps)"),
                    (DownloadQuality::Normal, "Normal (up to 128 kbps)"),
                ],
                UiMessage::SetDownloadQuality,
            ),
        ),
        setting_with(
            p,
            "Downloads folder",
            "Where audio files and offline artwork are stored.",
            folder,
            folders.spacing(8.0),
        ),
        setting(
            p,
            "Storage used",
            storage,
            action_if(p, "Clear all downloads", clear),
        ),
        setting(
            p,
            "Offline download support",
            helper,
            action_if(
                p,
                if is_looking {
                    "Looking…"
                } else {
                    "Look again"
                },
                look,
            ),
        ),
    ]
}

fn connections(state: &UiState, p: Palette) -> Rows<'_> {
    let now = &state.config.integrations;
    let health = &state.integrations;

    let failed = |reason: &Option<String>| {
        let reason = reason.as_deref().map(str::trim).unwrap_or_default();
        !reason.is_empty()
    };
    let is_cut_off = now.discord_presence && failed(&health.discord_err);
    let again = is_cut_off.then(|| action(p, "Try again", UiMessage::DiscordTryAgain));
    let presence = toggle(p, now.discord_presence, UiMessage::ToggleDiscordPresence);
    let discord = setting_with(
        p,
        "Discord",
        "Shows what you listen to on your Discord profile.",
        is_cut_off.then(|| warning(p, "Couldn’t connect to Discord.")),
        row![]
            .push(again)
            .push(presence)
            .spacing(8.0)
            .align_y(Alignment::Center),
    );
    let mut rows = vec![discord];
    if now.discord_presence {
        rows.push(setting(
            p,
            "Show link button",
            "Include a button in your Discord status so friends can open the song.",
            toggle(p, now.discord_show_buttons, UiMessage::ToggleDiscordButtons),
        ));
    }
    rows.extend(lastfm(state, p));
    rows.push(setting_with(
        p,
        "Companion server",
        "Lets apps on your network, such as a Stream Deck, control playback.",
        health.companion_err.as_deref().map(|why| warning(p, why)),
        toggle(p, now.companion_server, UiMessage::ToggleCompanionServer),
    ));
    if now.companion_server {
        rows.push(setting(
            p,
            "Accept new companions",
            "Turns itself off after one companion connects, or after 5 minutes.",
            toggle(p, health.accepts_companions, UiMessage::AcceptCompanions),
        ));
        rows.push(setting(
            p,
            "Accept requests from web pages",
            "Any website you visit can then reach the companion server. Leave this off unless a companion needs it.",
            toggle(
                p,
                now.companion_web_pages,
                UiMessage::ToggleCompanionWebPages,
            ),
        ));
        rows.extend(health.companion_apps.iter().map(|(id, name, version)| {
            let bin = icons::TRASH.at(18.0, p.ink2).into();
            let forget = UiMessage::CompanionRevokeApp(id.clone());
            let forget = icon_button(bin, 36.0, false, p, Some(forget));
            let forget = tip(forget, format!("Remove {name}"), p);
            setting(p, name.as_str(), format!("Version {version}"), forget)
        }));
    }
    rows.push(setting(
        p,
        "Play on other devices",
        "Adds a button to the player that sends your music to a Chromecast, or to a TV or speaker that works like one.",
        toggle(p, now.other_devices, UiMessage::ToggleOtherDevices),
    ));
    let media = health.media_controls_err.as_deref();
    rows.push(setting_with(
        p,
        "Media controls",
        "Gives your desktop's media panel the sleeve and position, and lets media keys work.",
        media.map(|why| warning(p, why)),
        toggle(p, now.media_controls, UiMessage::ToggleMediaControls),
    ));
    rows
}

fn lastfm(state: &UiState, p: Palette) -> Rows<'_> {
    let now = &state.config.integrations;
    let health = &state.integrations;
    let mut rows = vec![setting_with(
        p,
        "Last.fm",
        "Adds what you play to your Last.fm history.",
        health.lastfm_err.as_deref().map(|why| warning(p, why)),
        toggle(p, now.lastfm_enabled, UiMessage::ToggleLastFm),
    )];
    if !now.lastfm_enabled {
        return rows;
    }

    let named = now.lastfm_username.as_deref().map(str::trim);
    let named = named.filter(|name| !name.is_empty());
    if health.lastfm_connected || named.is_some() {
        let name = named.map_or_else(
            || Cow::from("Connected to Last.fm"),
            |name| format!("Connected to Last.fm as {name}").into(),
        );
        let leave = action(p, "Sign out", UiMessage::LastFmDisconnect);
        rows.push(setting(p, name, "", leave));
    } else {
        let known = |part: &Option<String>| part.clone().unwrap_or_default();
        let field = |hint, value: String, on_input: fn(String) -> UiMessage| {
            text_input(hint, &value)
                .width(168.0)
                .size(14.0)
                .line_height(text::LineHeight::Relative(1.4))
                .padding([9.2, 14.0])
                .style(move |_, _| field_style(p))
                .on_input(on_input)
        };
        let key = known(&now.lastfm_api_key);
        let secret = known(&now.lastfm_api_secret);
        let fields = row![
            field("API key", key, UiMessage::LastFmApiKeyChanged),
            field("Shared secret", secret, UiMessage::LastFmApiSecretChanged).secure(true),
        ];
        rows.push(setting(
            p,
            "Your Last.fm API account",
            "Free to make at last.fm/api. It gives you both of these.",
            fields.spacing(8.0),
        ));
        rows.push(if health.lastfm_auth_pending {
            setting(
                p,
                "Finish connecting",
                "Allow access in your browser, then come back and press Finish.",
                row![
                    action(p, "Open again", UiMessage::LastFmStartAuth),
                    main_action(p, "Finish", UiMessage::LastFmFinishAuth),
                ]
                .spacing(8.0),
            )
        } else {
            setting(
                p,
                "Not connected yet",
                "Last.fm asks for your permission in the browser.",
                main_action(p, "Connect", UiMessage::LastFmStartAuth),
            )
        });
    }
    let after = f64::from(now.lastfm_percent);
    rows.push(setting(
        p,
        "Count a track after",
        "How much of it has to play before it is added.",
        range(p, after, [50.0, 95.0], 5.0, |to| {
            UiMessage::SetLastFmPercent(to as u8)
        }),
    ));
    rows
}

fn shortcuts(state: &UiState, p: Palette) -> Rows<'_> {
    let health = &state.integrations;
    let lead = if state.is_wayland {
        "Wayland does not let apps see keys while others are in front. Your desktop's own media keys work without any of these, and its settings can give a key to a command such as ytmusic --toggle-window or ytmusic --like."
    } else {
        "These work while other apps are in front. Click a field and press the keys you want."
    };
    let lead = container(about_text(p, lead)).padding(Padding::from([8.0, 0.0]).bottom(10.0));
    let mut rows = vec![lead.into()];
    if let Some(why) = health.hotkeys_err.as_deref().filter(|_| !state.is_wayland) {
        rows.push(warning(p, why));
    }
    rows.extend(HotkeySlot::ALL.map(|slot| {
        let field = keybind_field(
            hotkey_binding(&state.config.hotkeys, slot),
            health.recording_hotkey == Some(slot),
            p,
            UiMessage::StartRecordHotkey(slot),
            UiMessage::ClearHotkey(slot),
        );
        setting(p, slot.label(), "", field)
    }));
    rows
}

fn hotkey_binding(hotkeys: &HotkeysSettings, slot: HotkeySlot) -> Option<&str> {
    match slot {
        HotkeySlot::PlayPause => &hotkeys.play_pause,
        HotkeySlot::Next => &hotkeys.next,
        HotkeySlot::Previous => &hotkeys.previous,
        HotkeySlot::VolumeUp => &hotkeys.volume_up,
        HotkeySlot::VolumeDown => &hotkeys.volume_down,
        HotkeySlot::Mute => &hotkeys.mute,
        HotkeySlot::Like => &hotkeys.like,
        HotkeySlot::Dislike => &hotkeys.dislike,
        HotkeySlot::Shuffle => &hotkeys.shuffle,
        HotkeySlot::Repeat => &hotkeys.repeat,
    }
    .as_deref()
}

fn about(state: &UiState, p: Palette) -> Rows<'_> {
    let now = &state.config.integrations;
    let health = &state.integrations;
    let is_checking = health.update_checking;
    let found = health.update_info.as_ref();
    let updates: Cow<'_, str> = if is_checking {
        "Checking for updates…".into()
    } else if let Some(update) = found {
        let version = &update.version;
        match &health.update_step {
            UpdateStep::Found => format!("Version {version} is out.").into(),
            UpdateStep::Loading => format!("Getting version {version}…").into(),
            UpdateStep::Ready => format!("Version {version} is there after a restart.").into(),
            UpdateStep::Failed(why) => why.as_str().into(),
        }
    } else {
        health.update_status.as_deref().unwrap_or_default().into()
    };
    let get = match (found, &health.update_step) {
        (Some(_), UpdateStep::Loading) => action_if(p, "Updating…", None),
        (Some(_), UpdateStep::Ready) => main_action(p, "Restart now", UiMessage::RestartApp),
        (Some(update), UpdateStep::Found) if update.package.is_some() => {
            main_action(p, "Update", UiMessage::InstallUpdate)
        }
        (Some(update), _) => {
            let page = UiMessage::OpenUrlExternal(safe_release_url(&update.url));
            main_action(p, "Open its page", page)
        }
        (None, _) if is_checking => action_if(p, "Checking…", None),
        (None, _) => action(p, "Check for updates", UiMessage::CheckForUpdatesNow),
    };
    let news = found.map(|update| sanitize_plain_notes(&update.notes));
    let news = news.filter(|news| !news.is_empty());
    let project = UiMessage::OpenUrlExternal(REPO_URL.to_owned());
    vec![
        setting(
            p,
            "YTMusic",
            concat!("Version ", env!("CARGO_PKG_VERSION")),
            space(),
        ),
        setting_with(p, "Updates", updates, news.map(|news| faint(p, news)), get),
        setting(
            p,
            "Install updates automatically",
            "A new version is there the next time the app starts. Turned off, the app only tells you about it.",
            toggle(
                p,
                now.check_for_updates && now.install_updates,
                UiMessage::ToggleInstallUpdates,
            ),
        ),
        setting(
            p,
            "Something not working?",
            "Reloading playback fixes most playback issues.",
            row![
                action(p, "Reload player", UiMessage::ReloadPlayer),
                action(p, "Project on GitHub", project),
            ]
            .spacing(8.0),
        ),
    ]
}

// ---------------------------------------------------------------------------
// What the rows are made of
// ---------------------------------------------------------------------------

fn setting<'a>(
    p: Palette,
    name: impl Into<Cow<'a, str>>,
    about: impl Into<Cow<'a, str>>,
    control: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    setting_with(p, name, about, None, control)
}

/// A setting with something else below what it is about.
fn setting_with<'a>(
    p: Palette,
    name: impl Into<Cow<'a, str>>,
    about: impl Into<Cow<'a, str>>,
    notes: Option<Element<'a, UiMessage>>,
    control: impl Into<Element<'a, UiMessage>>,
) -> Element<'a, UiMessage> {
    let name = text(name.into())
        .size(15.0)
        .line_height(1.4)
        .font(FONT_MEDIUM)
        .color(p.ink);
    let about = about.into();
    let about = (!about.trim().is_empty()).then(|| about_text(p, about));
    let words = column![name].push(about).push(notes).spacing(2.0);
    let line = row![words.width(Length::Fill), control.into()]
        .spacing(28.0)
        .align_y(Alignment::Center);
    // At least 60 px high
    let least = space().width(0.0).height(38.0);
    container(row![least, line].align_y(Alignment::Center))
        .width(Length::Fill)
        .padding([11.0, 0.0])
        .into()
}

fn about_text<'a>(p: Palette, about: impl Into<Cow<'a, str>>) -> Element<'a, UiMessage> {
    let about = text(about.into()).size(14.0).line_height(1.4).color(p.ink2);
    container(about).max_width(550.0).into()
}

fn faint<'a>(p: Palette, note: impl Into<Cow<'a, str>>) -> Element<'a, UiMessage> {
    text(note.into())
        .size(14.0)
        .line_height(1.4)
        .color(p.ink3)
        .wrapping(text::Wrapping::WordOrGlyph)
        .into()
}

fn warning(p: Palette, why: &str) -> Element<'_, UiMessage> {
    let words = text(why).size(14.0).line_height(1.4).color(p.danger);
    row![icons::WARNING_CIRCLE.at(16.0, p.danger), words]
        .spacing(6.0)
        .align_y(Alignment::Center)
        .into()
}

fn toggle<'a>(
    p: Palette,
    is_on: bool,
    on_change: impl Fn(bool) -> UiMessage + 'a,
) -> Element<'a, UiMessage> {
    toggle_switch(is_on, false, p, on_change)
}

fn action<'a>(p: Palette, name: &'a str, press: UiMessage) -> Element<'a, UiMessage> {
    action_if(p, name, Some(press))
}

fn action_if<'a>(p: Palette, name: &'a str, press: Option<UiMessage>) -> Element<'a, UiMessage> {
    labelled(name)
        .style(theme::secondary_button_style(p))
        .on_press_maybe(press)
        .into()
}

fn main_action<'a>(p: Palette, name: &'a str, press: UiMessage) -> Element<'a, UiMessage> {
    labelled(name)
        .style(theme::primary_button_style(p))
        .on_press(press)
        .into()
}

fn labelled(name: &str) -> button::Button<'_, UiMessage> {
    let name = text(name)
        .size(14.0)
        .font(FONT_SEMIBOLD)
        .wrapping(text::Wrapping::None);
    let name = container(name)
        .height(Length::Fill)
        .align_y(Vertical::Center);
    button(name).height(38.0).padding([0.0, 18.0])
}

/// One of the things that can be picked from a list.
#[derive(Clone, PartialEq)]
struct Choice<T> {
    value: T,
    name: &'static str,
}

impl<T> fmt::Display for Choice<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

fn choice<'a, T: Copy + PartialEq + 'static>(
    p: Palette,
    now: T,
    all: &[(T, &'static str)],
    on_pick: fn(T) -> UiMessage,
) -> Element<'a, UiMessage> {
    let all = all.iter().map(|&(value, name)| Choice { value, name });
    let all: Vec<_> = all.collect();
    let now = all.iter().find(|choice| choice.value == now).cloned();
    pick_list(all, now, move |choice| on_pick(choice.value))
        .text_size(14.0)
        .text_line_height(1.4)
        .padding([9.2, 14.0])
        .style(move |_, status| {
            let is_over = !matches!(status, pick_list::Status::Active);
            let field = field_style(p);
            pick_list::Style {
                text_color: p.ink,
                placeholder_color: p.ink3,
                handle_color: p.ink2,
                background: if is_over {
                    p.ink.scale_alpha(0.13).into()
                } else {
                    field.background
                },
                border: field.border,
            }
        })
        .menu_style(move |_| overlay::menu::Style {
            background: p.raise.into(),
            border: border::rounded(10.0)
                .color(p.ink.scale_alpha(0.10))
                .width(1.0),
            text_color: p.ink,
            selected_text_color: p.ink,
            selected_background: p.ink.scale_alpha(0.12).into(),
            shadow: Shadow {
                color: Color::BLACK.scale_alpha(if p.dark { 0.5 } else { 0.2 }),
                offset: Vector::new(0.0, 12.0),
                blur_radius: 32.0,
            },
        })
        .into()
}

fn field_style(p: Palette) -> text_input::Style {
    text_input::Style {
        background: p.ink.scale_alpha(0.09).into(),
        border: Border::default().rounded(10.0),
        icon: p.ink2,
        placeholder: p.ink3,
        value: p.ink,
        selection: p.accent.scale_alpha(0.4),
    }
}

/// A slider in steps of so many percent, which only says where it went once it is let go of.
fn range<'a>(
    p: Palette,
    now: f64,
    [least, most]: [f64; 2],
    step: f64,
    on_change: impl Fn(f64) -> UiMessage + 'a,
) -> Element<'a, UiMessage> {
    let props = SeekBarProps {
        position_secs: now - least,
        duration_secs: most - least,
        disabled: false,
        loop_a: None,
        loop_b: None,
        left_out: &[],
        show_hover_time: true,
        height: 20.0,
        palette: p,
    };
    let stepped = move |at: f64| ((at + least) / step).round() * step;
    let bar = SeekBar::new(props, |_| UiMessage::Noop, move |at| on_change(stepped(at)))
        .label(move |at| format!("{:.0}%", stepped(at)));
    let number = text(format!("{now:.0}%")).size(14.0).color(p.ink);
    let number = container(number).width(44.0).align_right(44.0);
    row![
        container(bar.view()).width(200.0 + 2.0 * SEEK_TRACK_INSET),
        number
    ]
    .align_y(Alignment::Center)
    .into()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::UpdateInfo;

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
    fn every_tab_builds_in_every_state() {
        for dark in [true, false] {
            let mut state = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                ..UiState::default()
            };
            for tab in SettingsTab::ALL {
                let _ = settings_view(&state, tab);
            }
            state.viewport_w = 600.0;
            state.config.integrations.companion_server = true;
            state.config.integrations.lastfm_enabled = true;
            state.config.integrations.discord_presence = true;
            state.integrations.discord_err = Some("Discord is not running".to_owned());
            state.integrations.companion_apps = vec![(
                "remote-1".to_owned(),
                "Desktop Remote".to_owned(),
                "1.0.0".to_owned(),
            )];
            state.integrations.recording_hotkey = Some(HotkeySlot::PlayPause);
            state.integrations.update_info = Some(UpdateInfo {
                version: "0.2.0".to_owned(),
                name: "YTMusic 0.2.0".to_owned(),
                notes: "- Better performance".to_owned(),
                package: None,
                url: format!("{REPO_URL}/releases/tag/v0.2.0"),
            });
            for tab in SettingsTab::ALL {
                let _ = settings_view(&state, tab);
            }
        }
    }
}

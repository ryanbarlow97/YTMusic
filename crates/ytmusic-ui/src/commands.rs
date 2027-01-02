//! What the command palette offers, as in Electron's `CommandPalette.vue`.

use std::collections::HashSet;

use ytmusic_core::{
    AppearanceScheme, DownloadJobStatus, Item, ItemKind, LibraryTab, LikeStatus, PanelTab, Route,
    SettingsTab, WatchEndpoint, fold_search,
};

use crate::icons::{self, Icon};
use crate::shell::side_panel::item_from_track;
use crate::state::{UiMessage, UiState};
use crate::widgets::overlays::PaletteCommand;

type Command = PaletteCommand<UiMessage>;

/// So many are shown at once.
const MOST: usize = 28;

/// The best matches for what was typed, and how many there are.
pub fn matching_commands(state: &UiState) -> (Vec<Command>, usize) {
    let mut commands = commands(state);
    let query = fold_search(state.command_palette_query.trim());
    let words: Vec<&str> = query.split_whitespace().collect();
    if !words.is_empty() {
        let whole = words.join(" ");
        let scored = commands.into_iter().filter_map(|command| {
            let score = score(&command, &whole, &words)?;
            Some((score, command))
        });
        let mut scored: Vec<_> = scored.collect();
        scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        commands = scored.into_iter().map(|(_, command)| command).collect();
    }
    let count = commands.len();
    commands.truncate(MOST);
    (commands, count)
}

/// How well it fits, if every word is in it.
fn score(command: &Command, whole: &str, words: &[&str]) -> Option<u32> {
    let label = fold_search(&command.label);
    let detail = command.detail.as_deref().unwrap_or_default();
    let about = [command.group, detail, command.keywords].join(" ");
    let all = format!("{label} {}", fold_search(&about));
    if !words.iter().all(|word| all.contains(word)) {
        return None;
    }
    let of_whole = match label.find(whole) {
        Some(0) => 6,
        Some(_) => 4,
        None => 0,
    };
    let of_words = words.iter().map(|word| match label.find(word) {
        Some(0) => 3,
        Some(_) if label.contains(&format!(" {word}")) => 2,
        Some(_) => 1,
        None => 0,
    });
    Some(of_whole + of_words.sum::<u32>())
}

fn command(
    id: impl Into<String>,
    group: &'static str,
    icon: Icon,
    label: impl Into<String>,
    action: UiMessage,
) -> Command {
    PaletteCommand {
        id: id.into(),
        group,
        icon,
        label: label.into(),
        detail: None,
        keys: "",
        keywords: "",
        is_behind_stage: false,
        action,
    }
}

impl Command {
    fn keys(mut self, keys: &'static str) -> Self {
        self.keys = keys;
        self
    }

    fn detail(mut self, detail: impl Into<Option<String>>) -> Self {
        self.detail = detail.into().filter(|detail| !detail.trim().is_empty());
        self
    }

    fn keywords(mut self, keywords: &'static str) -> Self {
        self.keywords = keywords;
        self
    }

    fn behind_stage(mut self) -> Self {
        self.is_behind_stage = true;
        self
    }
}

fn commands(state: &UiState) -> Vec<Command> {
    let mut all = Vec::new();
    all.extend(of_song(state));
    all.extend(of_queue(state));
    all.extend(places(state));
    all.extend(of_downloads(state));
    all.extend(of_view(state));
    all.extend(of_sound(state));
    all.extend(of_looks(state));
    all.extend(of_library(state));
    all
}

fn of_song(state: &UiState) -> Vec<Command> {
    const GROUP: &str = "Playback";
    let mut all = Vec::new();
    let shuffled = state.player.shuffle;
    let always = [
        command(
            "shuffle",
            GROUP,
            icons::SHUFFLE,
            if shuffled {
                "Turn shuffle off"
            } else {
                "Turn shuffle on"
            },
            UiMessage::ToggleShuffle,
        )
        .keys("S")
        .keywords("toggle"),
        command(
            "repeat",
            GROUP,
            icons::REPEAT,
            "Cycle repeat mode",
            UiMessage::CycleRepeat,
        )
        .keys("R"),
        command(
            "mute",
            GROUP,
            icons::SPEAKER_X,
            if state.player.muted { "Unmute" } else { "Mute" },
            UiMessage::ToggleMute,
        )
        .keys("M")
        .keywords("silent volume"),
        command(
            "miniplayer",
            "View",
            icons::PICTURE_IN_PICTURE,
            "Open miniplayer",
            UiMessage::ToggleMiniplayer,
        ),
    ];
    let Some(track) = state.player.track.as_ref() else {
        all.extend(always);
        return all;
    };

    let title = || track.title.clone();
    let item = item_from_track(track);
    let is_playing = state.is_playing();
    let liked = state.effective_like(&track.id, track.like_status) == LikeStatus::Like;
    let radio = WatchEndpoint {
        video_id: Some(track.id.clone()),
        playlist_id: Some(format!("RDAMVM{}", track.id)),
        params: Some("wAEB".to_owned()),
        index: None,
    };
    let link = format!("https://music.youtube.com/watch?v={}", track.id);
    let is_record = state.config.appearance.record;
    all.extend([
        command(
            "play-pause",
            GROUP,
            if is_playing {
                icons::PAUSE
            } else {
                icons::PLAY
            },
            if is_playing {
                "Pause playback"
            } else {
                "Resume playback"
            },
            UiMessage::TogglePlayPause,
        )
        .detail(format!("{} by {}", track.title, track.author))
        .keys("Space"),
        command(
            "next",
            GROUP,
            icons::SKIP_FORWARD,
            "Next track",
            UiMessage::NextTrack,
        )
        .keys("Ctrl →"),
        command(
            "previous",
            GROUP,
            icons::SKIP_BACK,
            "Previous track",
            UiMessage::PreviousTrack,
        )
        .keys("Ctrl ←"),
        command(
            "like",
            GROUP,
            icons::HEART,
            if liked {
                "Remove like from current track"
            } else {
                "Like current track"
            },
            UiMessage::ToggleLikeCurrent,
        )
        .detail(title())
        .keys("Alt L"),
        command(
            "add-current",
            GROUP,
            icons::PLAYLIST,
            "Add current track to playlist",
            UiMessage::OpenAddToPlaylistModal {
                video_id: track.id.clone(),
                title: title(),
            },
        )
        .detail(title()),
        if state.is_track_downloaded(&track.id) {
            command(
                "remove-download",
                "Downloads",
                icons::TRASH,
                "Remove current track download",
                UiMessage::RemoveDownloadedTrack(track.id.clone()),
            )
        } else {
            command(
                "download",
                "Downloads",
                icons::ARROW_CIRCLE_DOWN,
                "Download current track for offline",
                UiMessage::DownloadTrack(item),
            )
        }
        .detail(title()),
        command(
            "radio",
            GROUP,
            icons::BROADCAST,
            "Start radio from current track",
            UiMessage::StartRadio(radio),
        )
        .detail(title()),
        command(
            "copy-link",
            GROUP,
            icons::LINK_SIMPLE,
            "Copy link to current track",
            UiMessage::CopyLink(link),
        ),
        command(
            "stage",
            "View",
            icons::ARROWS_OUT_SIMPLE,
            if state.stage.open {
                "Close full screen player"
            } else {
                "Open full screen player"
            },
            UiMessage::OpenStage(!state.stage.open),
        )
        .keys("F"),
        command(
            "record",
            "View",
            icons::VINYL_RECORD,
            if is_record {
                "Full screen: show album sleeve"
            } else {
                "Full screen: put the vinyl record on"
            },
            UiMessage::StageToggleRecord,
        ),
    ]);
    if !track.is_live {
        let at = |place: Option<f64>| place.map(|at| format!("Currently {}", clock(at)));
        all.extend([
            command(
                "loop-a",
                GROUP,
                icons::REPEAT,
                "Set A–B loop start (point A)",
                UiMessage::LoopSetA,
            )
            .detail(at(state.sound.loop_a))
            .keys("["),
            command(
                "loop-b",
                GROUP,
                icons::REPEAT,
                "Set A–B loop end (point B)",
                UiMessage::LoopSetB,
            )
            .detail(at(state.sound.loop_b))
            .keys("]"),
        ]);
        if state.sound.loop_a.is_some() || state.sound.loop_b.is_some() {
            all.push(
                command(
                    "loop-clear",
                    GROUP,
                    icons::X,
                    "Clear A–B loop",
                    UiMessage::LoopClear,
                )
                .keys("\\"),
            );
        }
    }
    let lines = state.lyrics.lyrics.as_ref().map(|lyrics| &lyrics.lines);
    if lines.is_some_and(|lines| !lines.is_empty()) {
        all.push(command(
            "lyric-card",
            GROUP,
            icons::QUOTES,
            "Make a lyric card",
            UiMessage::MakeCard(state.lyrics.active_line),
        ));
    }
    all.extend(always);
    all
}

fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn of_queue(state: &UiState) -> Vec<Command> {
    const GROUP: &str = "Queue";
    let next = state.player.current_index.map_or(0, |current| current + 1);
    let upcoming = state.player.queue.len().saturating_sub(next);
    if upcoming == 0 {
        return Vec::new();
    }
    let count = upcoming + usize::from(state.player.track.is_some());
    vec![
        command(
            "save-queue",
            GROUP,
            icons::PLAYLIST,
            "Save queue as playlist",
            UiMessage::SaveQueueAsPlaylist,
        )
        .detail(format!("{count} tracks")),
        command(
            "clear-queue",
            GROUP,
            icons::TRASH,
            "Clear upcoming queue",
            UiMessage::QueueClearUpcoming,
        ),
    ]
}

fn places(state: &UiState) -> Vec<Command> {
    let kept = state.downloads.tracks.len();
    let library = Route::Library {
        tab: LibraryTab::Playlists,
    };
    let downloads = Route::Downloads {
        collection_id: None,
    };
    let settings = Route::Settings {
        tab: SettingsTab::General,
    };
    let go = |id, icon, label, route| {
        command(id, "Go to", icon, label, UiMessage::Navigate(route)).behind_stage()
    };
    let mut all = vec![
        go("home", icons::HOUSE, "Go to Home", Route::Home).keys("Alt Home"),
        go("explore", icons::COMPASS, "Go to Explore", Route::Explore),
        go(
            "releases",
            icons::SPARKLE,
            "Go to New releases",
            Route::NewReleases,
        ),
        go("charts", icons::TREND_UP, "Go to Charts", Route::Charts),
        go(
            "moods",
            icons::MASK_HAPPY,
            "Go to Moods and genres",
            Route::Moods,
        ),
        go(
            "listening",
            icons::CHART_BAR,
            "Go to Your listening stats",
            Route::Listening,
        ),
        go("library", icons::BOOKS, "Go to Your library", library),
        go(
            "history",
            icons::CLOCK_COUNTER_CLOCKWISE,
            "Go to Listening history",
            Route::History,
        ),
        go(
            "downloads",
            icons::DOWNLOAD_SIMPLE,
            "Go to Downloads",
            downloads,
        )
        .detail((kept > 0).then(|| format!("{kept} downloaded")))
        .keywords("offline local saved"),
        go("settings", icons::GEAR_SIX, "Open Settings", settings).keys("Ctrl ,"),
    ];
    all.push(if state.account.signed_in {
        command(
            "new-playlist",
            "Library",
            icons::PLUS,
            "Create new playlist",
            UiMessage::OpenCreatePlaylistModal(Vec::new()),
        )
    } else {
        command(
            "sign-in",
            "Account",
            icons::SIGN_IN,
            "Sign in",
            UiMessage::OpenSignInModal,
        )
    });
    all
}

fn of_downloads(state: &UiState) -> Vec<Command> {
    const GROUP: &str = "Downloads";
    let offline = state.config.downloads.offline_mode;
    let mut all = vec![
        command(
            "offline",
            GROUP,
            icons::CLOUD_SLASH,
            if offline {
                "Turn off Offline mode"
            } else {
                "Turn on Offline mode"
            },
            UiMessage::ToggleOfflineMode(!offline),
        )
        .detail(Some(if offline {
            "Return to online streaming".to_owned()
        } else {
            "Play only downloaded music".to_owned()
        })),
        command(
            "downloads-folder",
            GROUP,
            icons::FOLDER_OPEN,
            "Open downloads folder",
            UiMessage::OpenDownloadsFolder,
        ),
    ];
    let jobs = state.downloads.jobs.iter();
    let active = jobs
        .filter(|job| {
            matches!(
                job.status,
                DownloadJobStatus::Queued | DownloadJobStatus::Downloading
            )
        })
        .count();
    if active > 0 {
        let (icon, label, action) = if state.downloads.paused {
            (icons::PLAY, "Resume downloads", UiMessage::ResumeDownloads)
        } else {
            (icons::PAUSE, "Pause downloads", UiMessage::PauseDownloads)
        };
        all.push(
            command("pause-downloads", GROUP, icon, label, action)
                .detail(format!("{active} active")),
        );
    }
    all
}

fn of_view(state: &UiState) -> Vec<Command> {
    const GROUP: &str = "View";
    let look = &state.config.appearance;
    let panel = |id, icon, tab, show: &'static str, hide: &'static str| {
        let is_open = look.panel_open && look.panel_tab == tab;
        let label = if is_open { hide } else { show };
        command(id, GROUP, icon, label, UiMessage::TogglePanelTab(tab))
            .keywords("toggle")
            .behind_stage()
    };
    vec![
        panel(
            "panel-playing",
            icons::SIDEBAR_SIMPLE_MIRRORED,
            PanelTab::Playing,
            "Show Now playing panel",
            "Hide Now playing panel",
        )
        .keys("P"),
        panel(
            "panel-queue",
            icons::QUEUE,
            PanelTab::Queue,
            "Show Up next queue",
            "Hide Up next queue",
        )
        .keys("Q"),
        panel(
            "panel-lyrics",
            icons::MICROPHONE_STAGE,
            PanelTab::Lyrics,
            "Show Lyrics panel",
            "Hide Lyrics panel",
        )
        .keys("L"),
        panel(
            "panel-related",
            icons::COMPASS,
            PanelTab::Related,
            "Show Related music panel",
            "Hide Related music panel",
        ),
        command(
            "sidebar",
            GROUP,
            icons::SIDEBAR_SIMPLE,
            if look.sidebar_slim {
                "Expand sidebar names"
            } else {
                "Collapse sidebar to covers only"
            },
            UiMessage::ToggleSidebarSlim,
        ),
        command(
            "shortcuts",
            GROUP,
            icons::KEYBOARD,
            "Show keyboard shortcuts",
            UiMessage::ToggleShortcutSheet,
        )
        .keys("?"),
    ]
}

fn of_sound(state: &UiState) -> Vec<Command> {
    const GROUP: &str = "Sound";
    let sound = &state.config.sound;
    let mut all = vec![
        command(
            "sound",
            GROUP,
            icons::FADERS_HORIZONTAL,
            if state.sound.open {
                "Hide Sound, EQ and sleep timer"
            } else {
                "Show Sound, EQ and sleep timer"
            },
            UiMessage::ToggleSoundPanel,
        )
        .keys("E"),
        command(
            "equaliser",
            GROUP,
            icons::FADERS_HORIZONTAL,
            if sound.equaliser {
                "Turn equaliser off"
            } else {
                "Turn equaliser on"
            },
            UiMessage::ToggleEqualiser(!sound.equaliser),
        ),
        command(
            "even",
            GROUP,
            icons::FADERS_HORIZONTAL,
            if sound.even_loudness {
                "Turn volume normalisation off"
            } else {
                "Even out the volume (normalise)"
            },
            UiMessage::ToggleEvenLoudness(!sound.even_loudness),
        ),
    ];
    if state.config.integrations.other_devices {
        all.push(
            command(
                "devices",
                GROUP,
                icons::SCREENCAST,
                "Play on another device",
                UiMessage::ToggleDevices,
            )
            .keywords("chromecast cast tv speaker"),
        );
    }
    all.extend(state.sound.presets.iter().map(|preset| {
        let kind = if preset.custom {
            "Custom preset"
        } else {
            "Built-in preset"
        };
        command(
            format!("preset.{}", preset.id),
            GROUP,
            icons::FADERS_HORIZONTAL,
            format!("Equaliser preset: {}", preset.name),
            UiMessage::ApplyEqPreset(preset.id.clone()),
        )
        .detail(kind.to_owned())
    }));
    all.extend([0.75_f32, 1.0, 1.25, 1.5, 2.0].map(|speed| {
        command(
            format!("speed.{speed}"),
            GROUP,
            icons::SPEEDOMETER,
            format!("Playback speed: {speed}×"),
            UiMessage::PickSpeed(speed),
        )
        .detail((speed == 1.0).then(|| "Normal speed".to_owned()))
    }));
    if state.sound.sleep_left.is_some() || state.sound.sleep_end_of_track {
        all.push(command(
            "sleep-cancel",
            GROUP,
            icons::MOON,
            "Cancel sleep timer",
            UiMessage::SleepCancel,
        ));
    } else {
        all.extend([15, 30, 45, 60].map(|minutes| {
            command(
                format!("sleep.{minutes}"),
                GROUP,
                icons::MOON,
                format!("Sleep timer: stop in {minutes} minutes"),
                UiMessage::SleepSetMinutes(minutes),
            )
        }));
        all.push(command(
            "sleep.track",
            GROUP,
            icons::MOON,
            "Sleep timer: stop after this track",
            UiMessage::SleepSetEndOfTrack,
        ));
    }
    all
}

fn of_looks(state: &UiState) -> Vec<Command> {
    const GROUP: &str = "Appearance";
    let scheme = |id, icon, label, scheme| {
        command(
            id,
            GROUP,
            icon,
            label,
            UiMessage::SetAppearanceScheme(scheme),
        )
    };
    let from_sleeve = state.config.appearance.colour_from_artwork;
    vec![
        scheme(
            "dark",
            icons::MOON,
            "Theme: Dark mode",
            AppearanceScheme::Dark,
        ),
        scheme(
            "light",
            icons::SUN,
            "Theme: Light mode",
            AppearanceScheme::Light,
        ),
        scheme(
            "system",
            icons::MONITOR,
            "Theme: Follow system theme",
            AppearanceScheme::System,
        ),
        command(
            "colours",
            GROUP,
            icons::SPARKLE,
            if from_sleeve {
                "Turn sleeve window colours off"
            } else {
                "Colour the window from the sleeve"
            },
            UiMessage::ToggleColourFromArtwork(!from_sleeve),
        ),
    ]
}

fn of_library(state: &UiState) -> Vec<Command> {
    let pinned = state.pins.iter().map(|pin| {
        let open = UiMessage::OpenBrowse(pin.browse.clone());
        command(
            format!("pin.{}", pin.id),
            "Pinned",
            icons::PUSH_PIN,
            &pin.title,
            open,
        )
        .detail(pin.subtitle.clone())
        .behind_stage()
    });
    let mut known: HashSet<&str> = state
        .pins
        .iter()
        .map(|pin| pin.browse.id.as_str())
        .collect();
    let library = &state.sidebar_library;
    let all = library.playlists.iter().chain(&library.albums);
    let saved = all.chain(&library.artists).filter_map(|item| {
        let browse = item.browse.as_ref()?;
        known.insert(&browse.id).then(|| {
            command(
                format!("library.{}", browse.id),
                "Library",
                icons::BOOKS,
                &item.title,
                UiMessage::OpenBrowse(browse.clone()),
            )
            .detail(about(item))
            .behind_stage()
        })
    });
    pinned.chain(saved).collect()
}

fn about(item: &Item) -> String {
    let by: Vec<&str> = item.artists.iter().map(|by| by.text.trim()).collect();
    match item.kind {
        ItemKind::Album => format!("Album by {}", by.join(", ")),
        ItemKind::Artist => "Artist".to_owned(),
        ItemKind::Podcast => "Podcast".to_owned(),
        _ => "Playlist".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menus::tests::item;

    fn found(state: &mut UiState, query: &str) -> Vec<String> {
        state.command_palette_query = query.to_owned();
        let (commands, _) = matching_commands(state);
        commands.into_iter().map(|command| command.id).collect()
    }

    #[test]
    fn no_two_commands_have_the_same_name() {
        let mut state = UiState::default();
        state.sidebar_library.playlists = vec![item(ItemKind::Playlist)];
        let all = commands(&state);
        let ids: HashSet<_> = all.iter().map(|command| &command.id).collect();
        assert_eq!(ids.len(), all.len());
        let (shown, count) = matching_commands(&state);
        assert_eq!((shown.len(), count), (MOST, all.len()));
    }

    #[test]
    fn words_match_in_any_order_and_the_best_comes_first() {
        let mut state = UiState::default();
        assert_eq!(found(&mut state, "settings")[0], "settings");
        assert_eq!(found(&mut state, "mode dark")[0], "dark");
        assert_eq!(found(&mut state, "30 sleep"), ["sleep.30"]);
        assert!(found(&mut state, "offline").contains(&"downloads".to_owned()));
        assert!(found(&mut state, "no such thing").is_empty());
    }
}

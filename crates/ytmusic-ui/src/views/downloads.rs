//! Offline Downloads view (`views/downloads.rs`) for `ytmusic-ui`.
//!
//! Renders an open borderless downloads canvas matching Electron's
//! `DownloadsView.vue`: single-row `34px` ExtraBold header with inline right
//! actions (`.button.primary` `Play all`, `.button` `Shuffle`, `Offline mode`,
//! and a `36×36` borderless folder icon button), whisper-subtle borderless queue
//! rows (`ink @ 0.05` surface, transparent rows, zero heavy dark boxes or borders),
//! crisp `Albums & playlists` 1:1 cover grid, clean borderless downloaded track
//! rows with `12px` accent download marks and inline file sizes beside duration,
//! and `132px` bottom clearance above `PlayerDock`.

use std::path::Path;
use std::time::Duration;

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, Space, Stack, button, column, container, hover, row, rule, scrollable, space,
    stack, text, text_input, tooltip,
};
use iced::{
    Alignment, Background, Border, Color, Element, Event, Length, Padding, Rectangle, Shadow, Size,
    Theme, Vector, mouse, touch, window,
};
use ytmusic_core::{
    DownloadJob, DownloadJobStatus, DownloadedCollection, DownloadedTrack, Item, ItemKind,
    LikeStatus, Route, SettingsTab, Thumbnail, WatchEndpoint, clock, duration_text,
    humanize_download_error,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, FONT_BOLD, FONT_EXTRABOLD, FONT_MEDIUM, FONT_SEMIBOLD, Palette};
use crate::widgets::cards::card_grid;
use crate::widgets::controls::{icon_button, play_disc_button};
use crate::widgets::media::{cover, empty_state, playing_bars};
use crate::widgets::track_table::sort_track_indices;

const PAGE_PADDING: Padding = Padding {
    top: 28.0,
    right: 32.0,
    bottom: 132.0,
    left: 32.0,
};

/// Renders the Offline Downloads overview or a single downloaded collection detail view.
pub fn downloads_view<'a>(
    state: &'a UiState,
    active_collection_id: Option<&'a str>,
) -> Element<'a, UiMessage> {
    let p = state.palette;
    let active_collection = active_collection_id.and_then(|id| state.downloads.collections.get(id));

    let scoped_tracks = collect_scoped_tracks(state, active_collection);
    let scoped_bytes = compute_scoped_bytes(state, active_collection, &scoped_tracks);

    let failed_jobs: Vec<&'a DownloadJob> = state
        .downloads
        .jobs
        .iter()
        .filter(|job| {
            job.status == DownloadJobStatus::Failed
                && active_collection_id.is_none_or(|cid| job.collection_id.as_deref() == Some(cid))
        })
        .collect();

    let active_jobs: Vec<&'a DownloadJob> = state
        .downloads
        .jobs
        .iter()
        .filter(|job| {
            matches!(
                job.status,
                DownloadJobStatus::Queued | DownloadJobStatus::Downloading
            ) && active_collection_id.is_none_or(|cid| job.collection_id.as_deref() == Some(cid))
        })
        .collect();

    let mut page = Column::new()
        .spacing(28.0)
        .width(Length::Fill)
        .max_width(1180.0);

    // 1. Editorial Header (overview or collection sub-view) + Borderless Action Pills
    page = page.push(header_section(
        state,
        active_collection_id,
        active_collection,
        &scoped_tracks,
        scoped_bytes,
        p,
    ));

    // 2. Conditional Active / Failed Queue Section (subtle borderless surface)
    if active_jobs.is_empty() && failed_jobs.len() == 1 {
        page = page.push(single_failed_job_banner(failed_jobs[0], &state.images, p));
    } else if !active_jobs.is_empty() || !failed_jobs.is_empty() {
        page = page.push(download_queue_section(&active_jobs, &failed_jobs, state, p));
    }

    // 3. Downloaded Albums & Playlists Grid (overview only, when collections exist)
    if active_collection_id.is_none() && !state.downloads.collections.is_empty() {
        page = page.push(downloaded_collections_section(state, p));
    }

    // 4. Downloaded Tracks (unified borderless track_table + filter + sort) or Empty State
    let completely_empty = scoped_tracks.is_empty()
        && active_jobs.is_empty()
        && failed_jobs.is_empty()
        && (active_collection_id.is_some() || state.downloads.collections.is_empty());

    if completely_empty {
        if active_collection_id.is_some() {
            page = page.push(
                container(empty_state(
                    icons::download(28.0, p.ink3),
                    "No downloaded tracks in this collection",
                    "Tracks saved for this collection will appear here for offline playback.",
                    None,
                    p,
                ))
                .width(Length::Fill)
                .height(Length::Fixed(320.0)),
            );
        } else {
            page = page.push(downloads_empty_state(p));
        }
    } else if !scoped_tracks.is_empty() {
        page = page.push(downloaded_tracks_section(
            state,
            active_collection_id,
            active_collection,
            &scoped_tracks,
            p,
        ));
    }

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
// Header & Borderless Action Pills
// ---------------------------------------------------------------------------

fn header_section<'a>(
    state: &'a UiState,
    active_collection_id: Option<&'a str>,
    active_collection: Option<&'a DownloadedCollection>,
    scoped_tracks: &[&'a DownloadedTrack],
    total_bytes: u64,
    p: Palette,
) -> Element<'a, UiMessage> {
    let track_count = scoped_tracks.len();
    let offline_on = state.config.downloads.offline_mode;
    let can_play = track_count > 0;

    // Collection detail sub-view (matches DownloadsView.vue .col-head)
    if active_collection_id.is_some() {
        let back_btn = button(
            row![
                icons::chevron_left(15.0, p.ink2),
                text("All downloads")
                    .size(14.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Alignment::Center),
        )
        .padding([6.0, 10.0])
        .style(theme::ghost_button_style(p))
        .on_press(UiMessage::Navigate(Route::Downloads {
            collection_id: None,
        }));

        let heading_title = active_collection
            .map(|col| col.title.as_str())
            .unwrap_or("Collection");
        let eyebrow_text = active_collection
            .map(|col| match col.kind {
                ItemKind::Album => "Downloaded album",
                ItemKind::Playlist => "Downloaded playlist",
                ItemKind::Podcast => "Downloaded podcast",
                _ => "Downloaded collection",
            })
            .unwrap_or("Downloaded collection");

        let total_secs: u64 = scoped_tracks.iter().fold(0_u64, |acc, t| {
            acc.saturating_add(u64::from(t.duration_seconds))
        });

        let mut meta_parts: Vec<String> = Vec::new();
        if let Some(sub) = active_collection
            .map(|col| col.subtitle.trim())
            .filter(|s| !s.is_empty())
        {
            meta_parts.push(sub.to_owned());
        }
        meta_parts.push(tracks_count_label(track_count));
        if total_secs > 0 {
            meta_parts.push(duration_text(total_secs));
        }
        if total_bytes > 0 {
            meta_parts.push(format_bytes(total_bytes));
        }
        let meta_line = meta_parts.join(" · ");

        let is_col_current = active_collection.is_some_and(|col| {
            state
                .player
                .playlist_id
                .as_deref()
                .is_some_and(|pid| pid == col.id || col.playlist_id.as_deref() == Some(pid))
        });
        let is_col_playing = is_col_current && state.is_playing();

        let play_action = can_play.then(|| {
            if is_col_playing {
                UiMessage::TogglePlayPause
            } else {
                UiMessage::PlayDownloadedCollection {
                    collection_id: active_collection_id.map(str::to_owned),
                    shuffle: false,
                }
            }
        });

        let mut col_actions = Row::new()
            .spacing(10.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .push(play_disc_button(is_col_playing, 56.0, p, play_action))
            .push(icon_button(
                icons::shuffle(20.0, if can_play { p.ink2 } else { p.ink3 }).into(),
                44.0,
                false,
                p,
                can_play.then(|| UiMessage::PlayDownloadedCollection {
                    collection_id: active_collection_id.map(str::to_owned),
                    shuffle: true,
                }),
            ));

        if let Some(col) = active_collection {
            col_actions = col_actions.push(icon_button(
                icons::trash(19.0, p.ink2).into(),
                44.0,
                false,
                p,
                Some(UiMessage::RemoveDownloadedCollection(col.id.clone())),
            ));
        }

        if can_play || !state.collection.filter.is_empty() {
            col_actions = col_actions
                .push(space::horizontal())
                .push(filter_input_field(
                    "Filter tracks",
                    &state.collection.filter,
                    p,
                ));
        }

        let meta_col = Column::new()
            .spacing(8.0)
            .width(Length::Fill)
            .push(
                text(eyebrow_text)
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .color(p.accent),
            )
            .push(
                text(heading_title)
                    .size(34.0)
                    .font(FONT_EXTRABOLD)
                    .line_height(1.04)
                    .color(p.ink)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            )
            .push(
                text(meta_line)
                    .size(14.0)
                    .color(p.ink2)
                    .shaping(text::Shaping::Auto),
            )
            .push(container(col_actions).padding(Padding {
                top: 10.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }));

        let hero_body: Element<'a, UiMessage> = if let Some(col) = active_collection {
            let cover_key = resolve_collection_cover_key(col, state);
            let float_shadow = Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.44 } else { 0.18 }),
                offset: Vector::new(0.0, 14.0),
                blur_radius: 38.0,
            };
            let cover_box = container(cover(
                cover_key.as_deref(),
                192.0,
                14.0,
                col.kind == ItemKind::Artist,
                &state.images,
                p,
            ))
            .width(Length::Fixed(192.0))
            .height(Length::Fixed(192.0))
            .style(move |_theme: &Theme| container::Style {
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 14.0.into(),
                },
                shadow: float_shadow,
                ..container::Style::default()
            });

            if state.viewport_w >= 680.0 {
                row![cover_box, meta_col]
                    .spacing(26.0)
                    .align_y(Vertical::Bottom)
                    .width(Length::Fill)
                    .into()
            } else {
                column![cover_box, meta_col]
                    .spacing(16.0)
                    .width(Length::Fill)
                    .into()
            }
        } else {
            meta_col.into()
        };

        return column![back_btn, hero_body]
            .spacing(16.0)
            .width(Length::Fill)
            .into();
    }

    // Main Downloads Hub Header (matches DownloadsView.vue .top)
    let mut actions = Row::new().spacing(8.0).align_y(Alignment::Center);

    if can_play {
        let play_all_btn = button(
            container(
                row![
                    icons::play_optical(13.5, p.well),
                    text("Play all")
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
        .height(Length::Fixed(38.0))
        .padding([0.0, 16.0])
        .style(theme::primary_button_style(p))
        .on_press(UiMessage::PlayDownloadedCollection {
            collection_id: None,
            shuffle: false,
        });
        actions = actions.push(play_all_btn);
    }

    if track_count > 1 {
        let shuffle_btn = button(
            container(
                row![
                    icons::shuffle(14.5, p.ink),
                    text("Shuffle")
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
        .height(Length::Fixed(38.0))
        .padding([0.0, 16.0])
        .style(theme::secondary_button_style(p))
        .on_press(UiMessage::PlayDownloadedCollection {
            collection_id: None,
            shuffle: true,
        });
        actions = actions.push(shuffle_btn);
    }

    let offline_pill: Element<'a, UiMessage> = if offline_on {
        button(
            container(
                row![
                    icons::wifi_off(14.5, p.on_accent),
                    text("Offline mode")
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
        .height(Length::Fixed(38.0))
        .padding([0.0, 16.0])
        .style(offline_active_pill_style(p))
        .on_press(UiMessage::ToggleOfflineMode(false))
        .into()
    } else {
        button(
            container(
                row![
                    icons::wifi(14.5, p.ink),
                    text("Offline mode")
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
        .height(Length::Fixed(38.0))
        .padding([0.0, 16.0])
        .style(theme::secondary_button_style(p))
        .on_press(UiMessage::ToggleOfflineMode(true))
        .into()
    };
    actions = actions.push(offline_pill);

    let folder_tip = container(
        text("Open downloads folder")
            .size(12.0)
            .font(FONT_MEDIUM)
            .color(p.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([5.0_f32, 10.0_f32]));

    let open_folder_btn = tooltip(
        icon_button(
            icons::folder(18.0, p.ink2).into(),
            36.0,
            false,
            p,
            Some(UiMessage::OpenDownloadsFolder),
        ),
        folder_tip,
        tooltip::Position::Bottom,
    )
    .gap(8.0)
    .padding(0.0)
    .delay(Duration::from_millis(350))
    .style(move |_theme: &Theme| tooltip_box_style(p));
    actions = actions.push(open_folder_btn);

    let collection_count = state.downloads.collections.len();
    let meta_text = if track_count == 0 {
        "Save songs, albums and playlists locally to play offline.".to_owned()
    } else if collection_count > 0 {
        format!(
            "{} · {} · {}",
            tracks_count_label(track_count),
            collections_count_label(collection_count),
            format_bytes(total_bytes),
        )
    } else {
        format!(
            "{} · {}",
            tracks_count_label(track_count),
            format_bytes(total_bytes),
        )
    };

    let title_block = column![
        text("Downloads")
            .size(34.0)
            .font(FONT_EXTRABOLD)
            .line_height(1.04)
            .color(p.ink)
            .shaping(text::Shaping::Auto),
        text(meta_text)
            .size(14.0)
            .color(p.ink2)
            .shaping(text::Shaping::Auto),
    ]
    .spacing(8.0);

    if header_uses_single_row(state) {
        row![title_block, space::horizontal(), actions]
            .spacing(16.0)
            .align_y(Vertical::Bottom)
            .width(Length::Fill)
            .into()
    } else {
        column![
            title_block,
            actions.width(Length::Fill).wrap().vertical_spacing(8.0),
        ]
        .spacing(16.0)
        .width(Length::Fill)
        .into()
    }
}

// ---------------------------------------------------------------------------
// Active / Failed Queue Section (Whisper-Subtle Borderless Grammar)
// ---------------------------------------------------------------------------

fn single_failed_job_banner<'a>(
    job: &'a DownloadJob,
    images: &'a ImageCache,
    p: Palette,
) -> Element<'a, UiMessage> {
    let artwork = cover(job.thumb_url.as_deref(), 44.0, 8.0, false, images, p);
    let friendly_err = humanize_download_error(job.error.as_deref().unwrap_or("Download failed."));

    let mut line = Row::new().spacing(5.0).align_y(Alignment::Center).push(
        text(job.title.as_str())
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .color(p.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    );
    if !job.artist.trim().is_empty() {
        line = line.push(
            text(format!("· {}", job.artist.trim()))
                .size(13.5)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );
    }

    let main_col = column![
        container(line).width(Length::Fill).clip(true),
        text(friendly_err)
            .size(12.5)
            .color(p.danger)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(2.0)
    .width(Length::Fill);

    let retry_btn = button(
        container(
            row![
                icons::refresh(13.0, p.ink),
                text("Try again")
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(30.0))
    .padding([0.0, 11.0])
    .style(retry_pill_style(p))
    .on_press(UiMessage::RetryFailedDownloads);

    let dismiss_btn = icon_button(
        icons::close(14.0, p.ink2).into(),
        28.0,
        false,
        p,
        Some(UiMessage::CancelDownloadTrack(job.video_id.clone())),
    );

    container(
        row![artwork, main_col, retry_btn, dismiss_btn]
            .spacing(12.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([12.0, 14.0])
    .style(move |_theme: &Theme| subtle_queue_surface_style(p, true))
    .into()
}

fn download_queue_section<'a>(
    active_jobs: &[&'a DownloadJob],
    failed_jobs: &[&'a DownloadJob],
    state: &'a UiState,
    p: Palette,
) -> Element<'a, UiMessage> {
    let paused = state.downloads.paused;
    let failed_only = active_jobs.is_empty() && !failed_jobs.is_empty();

    let overall_percent: u8 = if active_jobs.is_empty() {
        0
    } else {
        let sum: u32 = active_jobs
            .iter()
            .map(|j| u32::from(j.progress.min(100)))
            .sum();
        ((sum + (active_jobs.len() as u32 / 2)) / active_jobs.len() as u32).min(100) as u8
    };

    let (badge_icon, badge_bg): (Element<'a, UiMessage>, Color) = if failed_only {
        (
            icons::alert(17.0, p.danger).into(),
            p.danger.scale_alpha(if p.dark { 0.16 } else { 0.12 }),
        )
    } else if paused {
        (icons::pause(15.0, p.ink2).into(), p.ink.scale_alpha(0.10))
    } else {
        (
            icons::circle_arrow_down(17.0, p.accent).into(),
            p.accent.scale_alpha(if p.dark { 0.16 } else { 0.12 }),
        )
    };

    let status_badge = container(badge_icon)
        .width(Length::Fixed(34.0))
        .height(Length::Fixed(34.0))
        .center(Length::Fixed(34.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(badge_bg)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        });

    let heading = if paused && !active_jobs.is_empty() {
        "Downloads paused".to_owned()
    } else if !active_jobs.is_empty() {
        format!(
            "Downloading {} · {overall_percent}%",
            tracks_count_label(active_jobs.len())
        )
    } else {
        format!(
            "Couldn't download {}",
            tracks_count_label(failed_jobs.len())
        )
    };

    let sub_line: Option<String> = if paused && !active_jobs.is_empty() {
        Some(format!(
            "{} remaining",
            tracks_count_label(active_jobs.len())
        ))
    } else if !active_jobs.is_empty() && !failed_jobs.is_empty() {
        Some(format!(
            "{} couldn't be saved",
            tracks_count_label(failed_jobs.len())
        ))
    } else {
        None
    };

    let mut info_col = Column::new().spacing(2.0).push(
        text(heading)
            .size(14.5)
            .font(FONT_SEMIBOLD)
            .color(p.ink)
            .shaping(text::Shaping::Auto),
    );
    if let Some(sub) = sub_line {
        info_col = info_col.push(
            text(sub)
                .size(12.5)
                .color(p.ink2)
                .shaping(text::Shaping::Auto),
        );
    }

    let mut queue_actions = Row::new().spacing(6.0).align_y(Alignment::Center);

    if !active_jobs.is_empty() {
        let toggle_icon: Element<'a, UiMessage> = if paused {
            icons::play_optical(12.0, p.ink)
        } else {
            icons::pause(13.0, p.ink).into()
        };
        let pause_resume_btn = button(
            container(
                row![
                    toggle_icon,
                    text(if paused { "Resume" } else { "Pause" })
                        .size(12.5)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(6.0)
                .align_y(Alignment::Center),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(30.0))
        .padding([0.0, 11.0])
        .style(retry_pill_style(p))
        .on_press(if paused {
            UiMessage::ResumeDownloads
        } else {
            UiMessage::PauseDownloads
        });
        queue_actions = queue_actions.push(pause_resume_btn);
    }

    if !failed_jobs.is_empty() {
        let retry_label = if failed_jobs.len() > 1 {
            "Retry all"
        } else {
            "Try again"
        };
        let retry_btn = button(
            container(
                row![
                    icons::refresh(13.0, p.ink),
                    text(retry_label)
                        .size(12.5)
                        .font(FONT_SEMIBOLD)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(6.0)
                .align_y(Alignment::Center),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(30.0))
        .padding([0.0, 11.0])
        .style(retry_pill_style(p))
        .on_press(UiMessage::RetryFailedDownloads);
        queue_actions = queue_actions.push(retry_btn);
    }

    let dismiss_or_cancel_btn = button(
        container(
            row![
                icons::close(13.0, p.ink2),
                text(if failed_only { "Dismiss all" } else { "Cancel" })
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(5.0)
            .align_y(Alignment::Center),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(30.0))
    .padding([0.0, 10.0])
    .style(quiet_pill_button_style(p))
    .on_press(if failed_only {
        UiMessage::ClearFailedDownloads
    } else {
        UiMessage::CancelAllDownloads
    });
    queue_actions = queue_actions.push(dismiss_or_cancel_btn);

    let queue_head = row![status_badge, info_col, space::horizontal(), queue_actions]
        .spacing(11.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    let mut body = Column::new()
        .spacing(12.0)
        .width(Length::Fill)
        .push(queue_head);

    if !active_jobs.is_empty() {
        body = body.push(progress_strip(overall_percent, paused, p));
    }

    let divider = rule::horizontal(1.0).style(move |_theme: &Theme| rule::Style {
        color: p.ink.scale_alpha(0.08),
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    });
    body = body.push(divider);

    let total_jobs = active_jobs.len() + failed_jobs.len();
    let mut rows = Column::new().spacing(2.0).width(Length::Fill);
    for &job in active_jobs.iter().chain(failed_jobs.iter()).take(8) {
        rows = rows.push(queue_job_row(job, paused, &state.images, p));
    }
    if total_jobs > 8 {
        rows = rows.push(
            container(
                text(format!("And {} more in queue…", total_jobs - 8))
                    .size(12.5)
                    .color(p.ink3),
            )
            .padding(Padding {
                top: 6.0,
                right: 8.0,
                bottom: 2.0,
                left: 8.0,
            }),
        );
    }

    body = body.push(rows);

    container(body)
        .width(Length::Fill)
        .padding([14.0, 16.0])
        .style(move |_theme: &Theme| subtle_queue_surface_style(p, failed_only))
        .into()
}

fn queue_job_row<'a>(
    job: &'a DownloadJob,
    paused: bool,
    images: &'a ImageCache,
    p: Palette,
) -> Element<'a, UiMessage> {
    let pct = job.progress.min(100);
    let artwork = cover(job.thumb_url.as_deref(), 38.0, 7.0, false, images, p);

    let mut title_line = Row::new().spacing(5.0).align_y(Alignment::Center).push(
        text(job.title.as_str())
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .color(p.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    );
    if !job.artist.trim().is_empty() {
        title_line = title_line.push(
            text(format!("· {}", job.artist.trim()))
                .size(13.5)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );
    }

    let detail_line: Element<'a, UiMessage> = match job.status {
        DownloadJobStatus::Downloading => {
            let meta = if paused {
                format!("Paused · {pct}%")
            } else if let Some(speed) = job.speed.as_deref().filter(|s| !s.trim().is_empty()) {
                format!("{pct}% · {speed}")
            } else {
                format!("{pct}%")
            };
            row![
                container(progress_strip(pct, paused, p)).width(Length::Fixed(140.0)),
                text(meta)
                    .size(12.0)
                    .color(if paused { p.ink3 } else { p.ink2 })
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(8.0)
            .align_y(Alignment::Center)
            .into()
        }
        DownloadJobStatus::Queued => text(if paused { "Paused" } else { "Waiting…" })
            .size(12.0)
            .color(if paused { p.ink3 } else { p.ink2 })
            .into(),
        DownloadJobStatus::Failed => {
            let friendly_err =
                humanize_download_error(job.error.as_deref().unwrap_or("Download failed."));
            text(friendly_err)
                .size(12.5)
                .color(p.danger)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph)
                .into()
        }
    };

    let info_col = column![
        container(title_line).width(Length::Fill).clip(true),
        detail_line,
    ]
    .spacing(3.0)
    .width(Length::Fill);

    let mut controls = Row::new().spacing(4.0).align_y(Alignment::Center);
    if job.status == DownloadJobStatus::Failed {
        controls = controls.push(icon_button(
            icons::refresh(13.5, p.ink2).into(),
            28.0,
            false,
            p,
            Some(UiMessage::RetryFailedDownloads),
        ));
    }
    controls = controls.push(icon_button(
        icons::close(14.0, p.ink2).into(),
        28.0,
        false,
        p,
        Some(UiMessage::CancelDownloadTrack(job.video_id.clone())),
    ));

    container(
        row![artwork, info_col, controls]
            .spacing(11.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
    )
    .padding([6.0, 6.0])
    .width(Length::Fill)
    .into()
}

fn progress_strip<'a>(percent: u8, paused: bool, p: Palette) -> Element<'a, UiMessage> {
    let clamped = percent.min(100);
    let fill_color = if paused {
        p.ink3.scale_alpha(0.60)
    } else {
        p.accent
    };

    let mut bar = Row::new().width(Length::Fill).height(Length::Fixed(4.0));

    if clamped > 0 {
        bar = bar.push(
            container(space())
                .width(Length::FillPortion(u16::from(clamped)))
                .height(Length::Fixed(4.0))
                .style(move |_theme: &Theme| container::Style {
                    background: Some(Background::Color(fill_color)),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: 999.0.into(),
                    },
                    ..container::Style::default()
                }),
        );
    }

    let remaining = 100 - clamped;
    if remaining > 0 {
        bar = bar.push(
            space()
                .width(Length::FillPortion(u16::from(remaining)))
                .height(Length::Fixed(4.0)),
        );
    }

    container(bar)
        .width(Length::Fill)
        .height(Length::Fixed(4.0))
        .clip(true)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.ink.scale_alpha(0.11))),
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
// Downloaded Albums & Playlists Grid (Borderless 1:1 Open Cards)
// ---------------------------------------------------------------------------

fn downloaded_collections_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let mut collections: Vec<&'a DownloadedCollection> =
        state.downloads.collections.values().collect();
    collections.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| b.added_at_ms.cmp(&a.added_at_ms))
            .then_with(|| a.title.cmp(&b.title))
    });

    let content_w = effective_content_width(state);
    let cols = collection_grid_columns(content_w);
    let art_size = collection_card_art_size(content_w, cols);

    let cards: Vec<Element<'a, UiMessage>> = collections
        .into_iter()
        .map(|col| downloaded_collection_card(col, art_size, state, p))
        .collect();

    let grid = card_grid(cards, cols, 6.0);

    column![
        text("Albums & playlists")
            .size(22.0)
            .font(FONT_BOLD)
            .color(p.ink),
        grid,
    ]
    .spacing(12.0)
    .width(Length::Fill)
    .into()
}

fn downloaded_collection_card<'a>(
    col: &'a DownloadedCollection,
    art_size: f32,
    state: &'a UiState,
    p: Palette,
) -> Element<'a, UiMessage> {
    const CARD_PAD: f32 = 12.0;
    let card_w = art_size + CARD_PAD * 2.0;

    let downloaded_count = col
        .track_ids
        .iter()
        .filter(|vid| state.downloads.tracks.contains_key(vid.as_str()))
        .count();

    let cover_key = resolve_collection_cover_key(col, state);
    let sleeve_shadow = Shadow {
        color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.38 } else { 0.18 }),
        offset: Vector::new(0.0, 10.0),
        blur_radius: 26.0,
    };

    let artwork = container(cover(
        cover_key.as_deref(),
        art_size,
        10.0,
        col.kind == ItemKind::Artist,
        &state.images,
        p,
    ))
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(art_size))
    .style(move |_theme: &Theme| container::Style {
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        },
        shadow: sleeve_shadow,
        ..container::Style::default()
    });

    let is_col_current = state
        .player
        .playlist_id
        .as_deref()
        .is_some_and(|pid| pid == col.id || col.playlist_id.as_deref() == Some(pid));
    let is_col_playing = is_col_current && state.is_playing();
    let play_diameter = (art_size * 0.28).clamp(38.0, 44.0).round();

    let mut art_layers: Stack<'a, UiMessage> = stack![artwork];

    if is_col_current {
        art_layers = art_layers.push(
            container(play_disc_button(
                is_col_playing,
                play_diameter,
                p,
                (downloaded_count > 0).then(|| {
                    if is_col_playing {
                        UiMessage::TogglePlayPause
                    } else {
                        UiMessage::PlayDownloadedCollection {
                            collection_id: Some(col.id.clone()),
                            shuffle: false,
                        }
                    }
                }),
            ))
            .width(Length::Fixed(art_size))
            .height(Length::Fixed(art_size))
            .align_x(Horizontal::Right)
            .align_y(Vertical::Bottom)
            .padding(10.0),
        );
    }

    let art_box = art_layers
        .width(Length::Fixed(art_size))
        .height(Length::Fixed(art_size));

    let title_el = container(
        text(col.title.as_str())
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .line_height(1.25)
            .color(if is_col_current { p.accent } else { p.ink })
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(21.0))
    .align_y(Vertical::Center)
    .clip(true);

    // Matches DownloadsView.vue: download mark + concise track count (never clips mid-word)
    let sub_el = container(
        row![
            icons::circle_arrow_down(13.5, p.accent),
            text(tracks_count_label(downloaded_count))
                .size(13.0)
                .line_height(1.25)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(5.0)
        .align_y(Alignment::Center),
    )
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(18.0))
    .align_y(Vertical::Center)
    .clip(true);

    let card_body = column![
        art_box,
        column![title_el, sub_el]
            .spacing(2.0)
            .width(Length::Fixed(art_size)),
    ]
    .spacing(10.0)
    .width(Length::Fixed(art_size));

    let open_card_btn = button(card_body)
        .width(Length::Fixed(card_w))
        .padding(CARD_PAD)
        .style(open_collection_card_style(p))
        .on_press(UiMessage::Navigate(Route::Downloads {
            collection_id: Some(col.id.clone()),
        }));

    // Overlay layer: top-right delete button + hover play disc (never nested inside open_card_btn)
    let delete_btn = button(container(icons::trash(14.0, Color::WHITE)).center(Length::Fill))
        .width(Length::Fixed(30.0))
        .height(Length::Fixed(30.0))
        .padding(0.0)
        .style(artwork_delete_button_style(p))
        .on_press(UiMessage::RemoveDownloadedCollection(col.id.clone()));

    let mut hover_layers: Stack<'a, UiMessage> = stack![
        space()
            .width(Length::Fixed(art_size))
            .height(Length::Fixed(art_size)),
        container(delete_btn)
            .width(Length::Fixed(art_size))
            .height(Length::Fixed(art_size))
            .align_x(Horizontal::Right)
            .align_y(Vertical::Top)
            .padding(8.0),
    ];

    if !is_col_current && downloaded_count > 0 {
        hover_layers = hover_layers.push(
            container(play_disc_button(
                false,
                play_diameter,
                p,
                Some(UiMessage::PlayDownloadedCollection {
                    collection_id: Some(col.id.clone()),
                    shuffle: false,
                }),
            ))
            .width(Length::Fixed(art_size))
            .height(Length::Fixed(art_size))
            .align_x(Horizontal::Right)
            .align_y(Vertical::Bottom)
            .padding(10.0),
        );
    }

    let overlay = container(
        hover_layers
            .width(Length::Fixed(art_size))
            .height(Length::Fixed(art_size)),
    )
    .width(Length::Fixed(card_w))
    .height(Length::Fixed(CARD_PAD + art_size))
    .padding(Padding {
        top: CARD_PAD,
        right: CARD_PAD,
        bottom: 0.0,
        left: CARD_PAD,
    });

    hover(open_card_btn, overlay)
}

// ---------------------------------------------------------------------------
// Downloaded Tracks (Borderless Inline Filter + Electron-Parity Rows)
// ---------------------------------------------------------------------------

const DOWNLOAD_ROW_HEIGHT: f32 = 58.0;
const DOWNLOAD_ROW_RADIUS: f32 = 11.0;

fn downloaded_tracks_section<'a>(
    state: &'a UiState,
    active_collection_id: Option<&'a str>,
    active_collection: Option<&'a DownloadedCollection>,
    scoped_tracks: &[&'a DownloadedTrack],
    p: Palette,
) -> Element<'a, UiMessage> {
    let items: Vec<Item> = scoped_tracks
        .iter()
        .map(|track| downloaded_track_to_item(track, active_collection_id, state))
        .collect();

    let visible_indices = sort_track_indices(
        &items,
        state.collection.sort,
        state.collection.dir,
        &state.collection.filter,
    );
    let visible_count = visible_indices.len();
    let filter_has_text = !state.collection.filter.is_empty();

    let content_w = effective_content_width(state);
    let show_album =
        active_collection.is_none_or(|c| c.kind != ItemKind::Album) && content_w >= 780.0;
    let show_size = content_w >= 560.0;

    let table_body: Element<'a, UiMessage> = if visible_indices.is_empty() {
        let clear_action = button(
            container(
                text("Clear filter")
                    .size(13.0)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            )
            .height(Length::Fill)
            .align_y(Vertical::Center),
        )
        .height(Length::Fixed(36.0))
        .padding([0.0, 16.0])
        .style(theme::secondary_button_style(p))
        .on_press(UiMessage::CollectionFilterChanged(String::new()));

        container(empty_state(
            icons::search(26.0, p.ink3),
            "No matching tracks",
            "Try a different search term or clear your filter.",
            Some(clear_action.into()),
            p,
        ))
        .width(Length::Fill)
        .height(Length::Fixed(240.0))
        .into()
    } else {
        let mut rows = Column::with_capacity(visible_indices.len())
            .spacing(0.0)
            .width(Length::Fill);

        for (display_idx, orig_idx) in visible_indices.into_iter().enumerate() {
            let track = scoped_tracks[orig_idx];
            let item = items[orig_idx].clone();
            rows = rows.push(downloaded_track_row(
                display_idx + 1,
                track,
                item,
                active_collection_id,
                show_album,
                show_size,
                state,
                p,
            ));
        }

        rows.into()
    };

    if active_collection_id.is_some() {
        return table_body;
    }

    let mut section_top = Row::new()
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(
            text("Downloaded tracks")
                .size(22.0)
                .font(FONT_BOLD)
                .color(p.ink),
        );

    if filter_has_text {
        section_top = section_top.push(
            text(format!("{visible_count} of {}", scoped_tracks.len()))
                .size(13.0)
                .color(p.ink3)
                .wrapping(text::Wrapping::None),
        );
    }

    section_top = section_top
        .push(space::horizontal())
        .push(filter_input_field(
            "Filter downloads",
            &state.collection.filter,
            p,
        ));

    column![section_top, table_body]
        .spacing(14.0)
        .width(Length::Fill)
        .into()
}

#[allow(clippy::too_many_arguments)]
fn downloaded_track_row<'a>(
    row_num: usize,
    track: &'a DownloadedTrack,
    item: Item,
    collection_id: Option<&'a str>,
    show_album: bool,
    show_size: bool,
    state: &'a UiState,
    p: Palette,
) -> Element<'a, UiMessage> {
    let is_current = state.is_track_current(&track.video_id);
    let is_playing = is_current && state.is_playing();
    let cover_key = resolve_local_cover_key(
        track.cover.as_deref(),
        &state.downloads.directory,
        &state.images,
    );
    let artist_label = downloaded_track_artist_label(track);
    let size_label = format_bytes(track.size_bytes);
    let duration_label = downloaded_track_duration_label(track);
    let album_label = track.album.as_ref().map(|a| a.text.as_str()).unwrap_or("");

    let play_msg = if is_current {
        UiMessage::TogglePlayPause
    } else {
        UiMessage::PlayDownloadedTrack {
            video_id: track.video_id.clone(),
            collection_id: collection_id.map(str::to_owned),
        }
    };

    let rest = build_downloaded_track_row_content(
        row_num,
        track,
        cover_key.as_deref(),
        &artist_label,
        album_label,
        &size_label,
        &duration_label,
        is_current,
        is_playing,
        show_album,
        show_size,
        false,
        &item,
        state,
        p,
    );
    let hovered = build_downloaded_track_row_content(
        row_num,
        track,
        cover_key.as_deref(),
        &artist_label,
        album_label,
        &size_label,
        &duration_label,
        is_current,
        is_playing,
        show_album,
        show_size,
        true,
        &item,
        state,
        p,
    );

    Element::new(DownloadedTrackRow {
        rest,
        hovered,
        palette: p,
        on_play: play_msg,
        menu_item: item,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_downloaded_track_row_content<'a>(
    row_num: usize,
    track: &'a DownloadedTrack,
    cover_key: Option<&str>,
    artist_label: &str,
    album_label: &'a str,
    size_label: &str,
    duration_label: &str,
    is_current: bool,
    is_playing: bool,
    show_album: bool,
    show_size: bool,
    show_hover: bool,
    menu_item: &Item,
    state: &'a UiState,
    p: Palette,
) -> Element<'a, UiMessage> {
    let leading: Element<'a, UiMessage> = if show_hover {
        if is_current && is_playing {
            icons::pause(16.0, p.ink).into()
        } else {
            icons::play_optical(16.0, p.ink)
        }
    } else if is_current {
        playing_bars(state.anim_time, is_playing, p.accent, 14.0)
    } else {
        text(row_num.to_string())
            .size(14.0)
            .color(p.ink3)
            .wrapping(text::Wrapping::None)
            .into()
    };

    let lead_cell = container(leading)
        .width(Length::Fixed(36.0))
        .height(Length::Fixed(36.0))
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center);

    let artwork = cover(cover_key, 44.0, 7.0, false, &state.images, p);

    let title_el = container(
        text(track.title.as_str())
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .color(if is_current { p.accent } else { p.ink })
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .align_y(Vertical::Center)
    .clip(true);

    // Matches `elec_03_downloads.png`: tiny 12px accent download mark right before artist name.
    let sub_line = row![
        icons::circle_arrow_down(12.0, p.accent),
        container(
            text(artist_label.to_owned())
                .size(13.0)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .align_y(Vertical::Center)
        .clip(true),
    ]
    .spacing(5.0)
    .align_y(Vertical::Center)
    .width(Length::Fill);

    let words_col = container(
        column![title_el, sub_line]
            .spacing(2.0)
            .width(Length::Fill)
            .clip(true),
    )
    .width(Length::FillPortion(4))
    .height(Length::Fill)
    .align_y(Vertical::Center)
    .clip(true);

    let mut row_el = Row::new()
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 10.0,
        })
        .spacing(12.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fixed(DOWNLOAD_ROW_HEIGHT))
        .push(lead_cell)
        .push(artwork)
        .push(words_col);

    if show_album {
        let album_cell = container(
            text(album_label)
                .size(13.0)
                .color(p.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::FillPortion(2))
        .height(Length::Fill)
        .align_x(Horizontal::Left)
        .align_y(Vertical::Center)
        .clip(true);
        row_el = row_el.push(album_cell);
    }

    if show_size {
        let size_cell = container(
            text(size_label.to_owned())
                .size(13.0)
                .color(p.ink3)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fixed(68.0))
        .height(Length::Fill)
        .align_x(Horizontal::Right)
        .align_y(Vertical::Center)
        .clip(true);
        row_el = row_el.push(size_cell);
    }

    let duration_cell = container(
        text(duration_label.to_owned())
            .size(13.0)
            .color(p.ink2)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(48.0))
    .height(Length::Fill)
    .align_x(Horizontal::Right)
    .align_y(Vertical::Center)
    .clip(true);

    let more_cell: Element<'a, UiMessage> = if show_hover {
        icon_button(
            icons::more(18.0, p.ink2).into(),
            36.0,
            false,
            p,
            Some(UiMessage::OpenItemContextMenu {
                item: menu_item.clone(),
                anchor_x: 0.0,
                anchor_y: 0.0,
            }),
        )
    } else {
        Space::new()
            .width(Length::Fixed(36.0))
            .height(Length::Fixed(36.0))
            .into()
    };

    row_el.push(duration_cell).push(more_cell).into()
}

fn filter_input_field<'a>(
    placeholder: &'static str,
    value: &'a str,
    p: Palette,
) -> Element<'a, UiMessage> {
    let mut inner = Row::new()
        .spacing(8.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(icons::search(15.0, p.ink3))
        .push(
            text_input(placeholder, value)
                .padding([6.0, 2.0])
                .size(13.5)
                .style(transparent_input_style(p))
                .on_input(UiMessage::CollectionFilterChanged),
        );

    if !value.is_empty() {
        inner = inner.push(icon_button(
            icons::close(13.0, p.ink2).into(),
            24.0,
            false,
            p,
            Some(UiMessage::CollectionFilterChanged(String::new())),
        ));
    }

    let bg = p.ink.scale_alpha(0.09);
    container(inner)
        .width(Length::Fixed(220.0))
        .height(Length::Fixed(38.0))
        .align_y(Vertical::Center)
        .padding([0.0, 12.0])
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

fn downloads_empty_state<'a>(p: Palette) -> Element<'a, UiMessage> {
    let badge = container(icons::download(32.0, p.accent))
        .width(Length::Fixed(68.0))
        .height(Length::Fixed(68.0))
        .center(Length::Fixed(68.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.ink.scale_alpha(0.09))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 18.0.into(),
            },
            ..container::Style::default()
        });

    let browse_btn = button(
        container(
            text("Browse music")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(38.0))
    .padding([0.0, 18.0])
    .style(theme::primary_button_style(p))
    .on_press(UiMessage::Navigate(Route::Home));

    let settings_btn = button(
        container(
            text("Download settings")
                .size(13.5)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        )
        .height(Length::Fill)
        .align_y(Vertical::Center),
    )
    .height(Length::Fixed(38.0))
    .padding([0.0, 18.0])
    .style(theme::secondary_button_style(p))
    .on_press(UiMessage::Navigate(Route::Settings {
        tab: SettingsTab::Downloads,
    }));

    container(
        column![
            badge,
            text("Nothing downloaded yet")
                .size(26.0)
                .font(FONT_BOLD)
                .line_height(1.18)
                .color(p.ink),
            text("Hit the download button on any album or playlist, or right-click any track and pick Download. Downloaded tracks play instantly and stay available even without an internet connection.")
                .size(14.5)
                .line_height(1.5)
                .color(p.ink2)
                .wrapping(text::Wrapping::WordOrGlyph),
            container(
                row![browse_btn, settings_btn]
                    .spacing(10.0)
                    .align_y(Alignment::Center),
            )
            .padding(Padding {
                top: 6.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }),
        ]
        .spacing(12.0)
        .max_width(480.0),
    )
    .width(Length::Fill)
    .padding(Padding {
        top: 24.0,
        right: 0.0,
        bottom: 24.0,
        left: 0.0,
    })
    .into()
}

// ---------------------------------------------------------------------------
// Zero-Jitter Interactive Downloaded Track Row Frame
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
struct DownloadedTrackRowState {
    is_hovered: bool,
    is_pressed: bool,
}

/// Interactive borderless row matching `DownloadsView.vue` (58px height, zero-jitter
/// hover play/pause swap, hover `...` reveal, left-click play, and right-click menu).
struct DownloadedTrackRow<'a> {
    rest: Element<'a, UiMessage>,
    hovered: Element<'a, UiMessage>,
    palette: Palette,
    on_play: UiMessage,
    menu_item: Item,
}

impl<'a> Widget<UiMessage, Theme, iced::Renderer> for DownloadedTrackRow<'a> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<DownloadedTrackRowState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(DownloadedTrackRowState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.rest), Tree::new(&self.hovered)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.rest, &self.hovered]);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(DOWNLOAD_ROW_HEIGHT))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let row_limits = limits
            .width(Length::Fill)
            .height(Length::Fixed(DOWNLOAD_ROW_HEIGHT));
        let rest_node =
            self.rest
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, &row_limits);
        let hovered_node =
            self.hovered
                .as_widget_mut()
                .layout(&mut tree.children[1], renderer, &row_limits);
        let size = row_limits.resolve(
            Length::Fill,
            Length::Fixed(DOWNLOAD_ROW_HEIGHT),
            rest_node.size(),
        );
        layout::Node::with_children(size, vec![rest_node, hovered_node])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            let mut children = layout.children().zip(&mut tree.children);
            if let Some((rest_layout, rest_tree)) = children.next() {
                self.rest
                    .as_widget_mut()
                    .operate(rest_tree, rest_layout, renderer, operation);
            }
            if let Some((hovered_layout, hovered_tree)) = children.next() {
                self.hovered.as_widget_mut().operate(
                    hovered_tree,
                    hovered_layout,
                    renderer,
                    operation,
                );
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, UiMessage>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let is_hovered = cursor.is_over(bounds);

        let (was_hovered, was_pressed) = {
            let state = tree.state.downcast_mut::<DownloadedTrackRowState>();
            let prev_hovered = state.is_hovered;
            let prev_pressed = state.is_pressed;
            if prev_hovered != is_hovered {
                state.is_hovered = is_hovered;
                shell.request_redraw();
            }
            (prev_hovered, prev_pressed)
        };

        let mut children = layout.children().zip(&mut tree.children);
        let (rest_layout, rest_tree) = children.next().expect("rest row child layout");
        let (hovered_layout, hovered_tree) = children.next().expect("hovered row child layout");

        if matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            self.rest.as_widget_mut().update(
                rest_tree,
                event,
                rest_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            self.hovered.as_widget_mut().update(
                hovered_tree,
                event,
                hovered_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            return;
        }

        let is_release = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonReleased(_))
                | Event::Touch(touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. })
        );
        let is_cursor_change = matches!(
            event,
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft)
        );

        if is_hovered || (was_hovered && (is_cursor_change || is_release)) || is_release {
            let prev_redraw = shell.redraw_request();
            self.hovered.as_widget_mut().update(
                hovered_tree,
                event,
                hovered_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            if !is_hovered && !was_hovered {
                Shell::replace_redraw_request(shell, prev_redraw);
            }
        } else if !is_hovered && is_cursor_change {
            self.rest.as_widget_mut().update(
                rest_tree,
                event,
                rest_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }

        if shell.is_event_captured() {
            if was_pressed {
                let state = tree.state.downcast_mut::<DownloadedTrackRowState>();
                state.is_pressed = false;
                shell.request_redraw();
            }
            return;
        }

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                if is_hovered {
                    let state = tree.state.downcast_mut::<DownloadedTrackRowState>();
                    state.is_pressed = true;
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. }) => {
                let state = tree.state.downcast_mut::<DownloadedTrackRowState>();
                if state.is_pressed {
                    state.is_pressed = false;
                    shell.request_redraw();
                    if is_hovered {
                        shell.publish(self.on_play.clone());
                    }
                    shell.capture_event();
                }
            }
            Event::Touch(touch::Event::FingerLost { .. }) => {
                let state = tree.state.downcast_mut::<DownloadedTrackRowState>();
                if state.is_pressed {
                    state.is_pressed = false;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) if is_hovered => {
                let (anchor_x, anchor_y) = cursor.position().map_or((0.0, 0.0), |pt| (pt.x, pt.y));
                shell.publish(UiMessage::OpenItemContextMenu {
                    item: self.menu_item.clone(),
                    anchor_x,
                    anchor_y,
                });
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        let is_hovered = cursor.is_over(bounds);

        let mut children = layout.children().zip(&tree.children);
        let (rest_layout, rest_tree) = children.next().expect("rest row child layout");
        let (hovered_layout, hovered_tree) = children.next().expect("hovered row child layout");

        let child_interaction = if is_hovered {
            self.hovered.as_widget().mouse_interaction(
                hovered_tree,
                hovered_layout,
                cursor,
                viewport,
                renderer,
            )
        } else {
            self.rest.as_widget().mouse_interaction(
                rest_tree,
                rest_layout,
                cursor,
                viewport,
                renderer,
            )
        };

        if child_interaction != mouse::Interaction::None {
            child_interaction
        } else if is_hovered {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_ref::<DownloadedTrackRowState>();
        let is_hovered = cursor.is_over(bounds);
        let is_pressed = state.is_pressed;

        let bg = if is_pressed {
            Some(self.palette.ink.scale_alpha(0.15))
        } else if is_hovered {
            Some(self.palette.ink.scale_alpha(0.09))
        } else {
            None
        };

        if let Some(color) = bg {
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: DOWNLOAD_ROW_RADIUS.into(),
                    },
                    shadow: Shadow::default(),
                    ..Quad::default()
                },
                Background::Color(color),
            );
        }

        let mut children = layout.children().zip(&tree.children);
        let (rest_layout, rest_tree) = children.next().expect("rest row child layout");
        let (hovered_layout, hovered_tree) = children.next().expect("hovered row child layout");

        if is_hovered {
            self.hovered.as_widget().draw(
                hovered_tree,
                renderer,
                theme,
                style,
                hovered_layout,
                cursor,
                viewport,
            );
        } else {
            self.rest.as_widget().draw(
                rest_tree,
                renderer,
                theme,
                style,
                rest_layout,
                cursor,
                viewport,
            );
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, UiMessage, Theme, iced::Renderer>> {
        let mut children = layout.children().zip(&mut tree.children);
        let (rest_layout, rest_tree) = children.next()?;
        let (hovered_layout, hovered_tree) = children.next()?;

        if let Some(overlay) = self.hovered.as_widget_mut().overlay(
            hovered_tree,
            hovered_layout,
            renderer,
            viewport,
            translation,
        ) {
            return Some(overlay);
        }

        self.rest
            .as_widget_mut()
            .overlay(rest_tree, rest_layout, renderer, viewport, translation)
    }
}

// ---------------------------------------------------------------------------
// Data Conversion & Formatting Helpers
// ---------------------------------------------------------------------------

fn collect_scoped_tracks<'a>(
    state: &'a UiState,
    active_collection: Option<&'a DownloadedCollection>,
) -> Vec<&'a DownloadedTrack> {
    if let Some(col) = active_collection {
        col.track_ids
            .iter()
            .filter_map(|vid| state.downloads.tracks.get(vid.as_str()))
            .collect()
    } else {
        let mut all: Vec<&'a DownloadedTrack> = state.downloads.tracks.values().collect();
        all.sort_by(|a, b| {
            b.added_at_ms
                .cmp(&a.added_at_ms)
                .then_with(|| a.title.cmp(&b.title))
                .then_with(|| a.video_id.cmp(&b.video_id))
        });
        all
    }
}

fn compute_scoped_bytes(
    state: &UiState,
    active_collection: Option<&DownloadedCollection>,
    scoped_tracks: &[&DownloadedTrack],
) -> u64 {
    if active_collection.is_none() && state.downloads.total_bytes > 0 {
        return state.downloads.total_bytes;
    }
    scoped_tracks
        .iter()
        .fold(0_u64, |acc, t| acc.saturating_add(t.size_bytes))
}

fn resolve_local_cover_key(
    stored: Option<&str>,
    downloads_dir: &str,
    images: &ImageCache,
) -> Option<String> {
    let raw = stored.map(str::trim).filter(|s| !s.is_empty())?;
    if images.get(raw).is_some() {
        return Some(raw.to_owned());
    }
    if !raw.starts_with("http://")
        && !raw.starts_with("https://")
        && !Path::new(raw).is_absolute()
        && !downloads_dir.trim().is_empty()
    {
        let joined = Path::new(downloads_dir).join(raw);
        return Some(joined.to_string_lossy().into_owned());
    }
    Some(raw.to_owned())
}

fn resolve_collection_cover_key(col: &DownloadedCollection, state: &UiState) -> Option<String> {
    if let Some(key) = resolve_local_cover_key(
        col.cover.as_deref(),
        &state.downloads.directory,
        &state.images,
    ) && state.images.get(&key).is_some()
    {
        return Some(key);
    }
    let mut first_track_cover: Option<String> = None;
    for vid in &col.track_ids {
        if let Some(track) = state.downloads.tracks.get(vid.as_str())
            && let Some(key) = resolve_local_cover_key(
                track.cover.as_deref(),
                &state.downloads.directory,
                &state.images,
            )
        {
            if state.images.get(&key).is_some() {
                return Some(key);
            }
            if first_track_cover.is_none() {
                first_track_cover = Some(key);
            }
        }
    }
    resolve_local_cover_key(
        col.cover.as_deref(),
        &state.downloads.directory,
        &state.images,
    )
    .or(first_track_cover)
}

fn downloaded_track_to_item(
    track: &DownloadedTrack,
    collection_id: Option<&str>,
    state: &UiState,
) -> Item {
    let mut thumbs = Vec::new();
    if let Some(cover_key) = resolve_local_cover_key(
        track.cover.as_deref(),
        &state.downloads.directory,
        &state.images,
    ) {
        thumbs.push(Thumbnail {
            url: cover_key,
            width: 240,
            height: 240,
        });
    }

    let duration = if !track.duration_text.trim().is_empty() {
        Some(track.duration_text.clone())
    } else if track.duration_seconds > 0 {
        Some(clock(f64::from(track.duration_seconds)))
    } else {
        None
    };

    let playlist_id = collection_id.map(str::to_owned);

    Item {
        key: track.video_id.clone(),
        kind: ItemKind::Song,
        title: track.title.clone(),
        artists: track.artists.clone(),
        album: track.album.clone(),
        details: Vec::new(),
        thumbs,
        duration,
        plays: None,
        explicit: false,
        unavailable: false,
        video_id: Some(track.video_id.clone()),
        playlist_id: playlist_id.clone(),
        set_video_id: None,
        play: Some(WatchEndpoint {
            video_id: Some(track.video_id.clone()),
            playlist_id,
            params: None,
            index: None,
        }),
        shuffle: None,
        radio: None,
        browse: None,
        like_status: Some(state.effective_like(&track.video_id, LikeStatus::Indifferent)),
        in_library: None,
        library_tokens: None,
    }
}

fn downloaded_track_artist_label(track: &DownloadedTrack) -> String {
    let joined = track
        .artists
        .iter()
        .map(|a| a.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if joined.is_empty() {
        "Unknown artist".to_owned()
    } else {
        joined
    }
}

fn downloaded_track_duration_label(track: &DownloadedTrack) -> String {
    if !track.duration_text.trim().is_empty() {
        track.duration_text.trim().to_owned()
    } else if track.duration_seconds > 0 {
        clock(f64::from(track.duration_seconds))
    } else {
        String::new()
    }
}

fn header_uses_single_row(state: &UiState) -> bool {
    state.viewport_w >= 780.0 && effective_content_width(state) >= 560.0
}

fn tracks_count_label(count: usize) -> String {
    if count == 1 {
        "1 track".to_owned()
    } else {
        format!("{count} tracks")
    }
}

fn collections_count_label(count: usize) -> String {
    if count == 1 {
        "1 collection".to_owned()
    } else {
        format!("{count} collections")
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if bytes == 0 {
        "0 MB".to_owned()
    } else if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= 10.0 * MB {
        format!("{:.0} MB", b / MB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn effective_content_width(state: &UiState) -> f32 {
    let sidebar_w = if state.config.appearance.sidebar_slim || state.viewport_w < 960.0 {
        68.0
    } else {
        state.config.appearance.sidebar_width.clamp(210.0, 320.0)
    };
    let panel_w = if state.config.appearance.panel_open && state.viewport_w >= 880.0 {
        state.config.appearance.panel_width.clamp(290.0, 440.0)
    } else {
        0.0
    };
    (state.viewport_w - sidebar_w - panel_w - 104.0).clamp(320.0, 1180.0)
}

fn collection_grid_columns(content_w: f32) -> usize {
    ((content_w / 176.0).floor() as usize).clamp(2, 6)
}

fn collection_card_art_size(content_w: f32, cols: usize) -> f32 {
    let gaps = (cols.saturating_sub(1) as f32) * 6.0;
    let card_w = (content_w - gaps) / (cols.max(1) as f32);
    (card_w - 24.0).clamp(120.0, 156.0).floor()
}

// ---------------------------------------------------------------------------
// Component Styles (100% Borderless)
// ---------------------------------------------------------------------------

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

fn subtle_queue_surface_style(p: Palette, failed_tint: bool) -> container::Style {
    let bg = if failed_tint {
        p.danger.scale_alpha(if p.dark { 0.07 } else { 0.05 })
    } else {
        p.ink.scale_alpha(if p.dark { 0.05 } else { 0.04 })
    };

    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(bg)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 16.0.into(),
        },
        ..container::Style::default()
    }
}

fn retry_pill_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let rest_bg = p.ink.scale_alpha(0.10);
    let hover_bg = p.ink.scale_alpha(0.17);
    let press_bg = p.ink.scale_alpha(0.23);
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 999.0.into(),
    };

    move |_theme, status| match status {
        button::Status::Active => button::Style {
            background: Some(Background::Color(rest_bg)),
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
            background: Some(Background::Color(p.ink.scale_alpha(0.05))),
            text_color: p.ink3,
            border,
            ..button::Style::default()
        },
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

fn offline_active_pill_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 999.0.into(),
    };

    move |_theme, status| match status {
        button::Status::Active => button::Style {
            background: Some(Background::Color(p.accent)),
            text_color: p.on_accent,
            border,
            ..button::Style::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(p.accent_hover)),
            text_color: p.on_accent,
            border,
            ..button::Style::default()
        },
        button::Status::Pressed => button::Style {
            background: Some(Background::Color(p.accent.scale_alpha(0.88))),
            text_color: p.on_accent,
            border,
            ..button::Style::default()
        },
        button::Status::Disabled => button::Style {
            background: Some(Background::Color(p.accent.scale_alpha(0.42))),
            text_color: p.on_accent.scale_alpha(0.55),
            border,
            ..button::Style::default()
        },
    }
}

fn open_collection_card_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(0.09);
    let press_bg = p.ink.scale_alpha(0.15);
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 16.0.into(),
    };

    move |_theme, status| match status {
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

fn artwork_delete_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 999.0.into(),
    };

    move |_theme, status| match status {
        button::Status::Hovered | button::Status::Pressed => button::Style {
            background: Some(Background::Color(p.danger)),
            text_color: Color::WHITE,
            border,
            ..button::Style::default()
        },
        _ => button::Style {
            background: Some(Background::Color(Color::from_rgba(0.06, 0.06, 0.08, 0.72))),
            text_color: Color::WHITE,
            border,
            ..button::Style::default()
        },
    }
}

fn transparent_input_style(p: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::Link;

    #[test]
    fn format_bytes_produces_clean_readable_sizes() {
        assert_eq!(format_bytes(0), "0 MB");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(142 * 1024 * 1024), "142 MB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.0 GB");
    }

    #[test]
    fn downloaded_track_converts_cleanly_to_item() {
        let mut state = UiState::default();
        state.downloads.directory = "/music/downloads".to_owned();
        let track = DownloadedTrack {
            video_id: "abc123".to_owned(),
            title: "Offline Track".to_owned(),
            artists: vec![Link {
                text: "Artist Name".to_owned(),
                browse: None,
            }],
            album: Some(Link {
                text: "Album Name".to_owned(),
                browse: None,
            }),
            duration_seconds: 215,
            duration_text: "3:35".to_owned(),
            file: "Offline Track [abc123].m4a".to_owned(),
            cover: Some("covers/abc123.jpg".to_owned()),
            size_bytes: 4_500_000,
            format: "m4a".to_owned(),
            bitrate_kbps: Some(256),
            added_at_ms: 1_700_000_000_000,
            collection_ids: vec!["col1".to_owned()],
        };

        let item = downloaded_track_to_item(&track, Some("col1"), &state);
        assert_eq!(item.video_id.as_deref(), Some("abc123"));
        assert_eq!(item.duration.as_deref(), Some("3:35"));
        assert_eq!(item.thumbs.len(), 1);
        assert!(item.thumbs[0].url.ends_with("covers/abc123.jpg"));
    }

    #[test]
    fn downloads_header_stays_single_row_on_desktop_and_wraps_below_780px() {
        let desktop = UiState::default();
        assert!(header_uses_single_row(&desktop));

        let laptop = UiState {
            viewport_w: 1280.0,
            ..UiState::default()
        };
        assert!(header_uses_single_row(&laptop));

        let narrow = UiState {
            viewport_w: 760.0,
            ..UiState::default()
        };
        assert!(!header_uses_single_row(&narrow));
    }

    #[test]
    fn downloaded_track_artist_and_duration_labels_format_cleanly() {
        let track = DownloadedTrack {
            video_id: "v1".to_owned(),
            title: "Song".to_owned(),
            artists: vec![
                Link {
                    text: "Demi Lovato".to_owned(),
                    browse: None,
                },
                Link {
                    text: "Speed Radio".to_owned(),
                    browse: None,
                },
            ],
            album: None,
            duration_seconds: 192,
            duration_text: String::new(),
            file: "song.m4a".to_owned(),
            cover: None,
            size_bytes: 3_040_870,
            format: "m4a".to_owned(),
            bitrate_kbps: Some(256),
            added_at_ms: 0,
            collection_ids: Vec::new(),
        };
        assert_eq!(
            downloaded_track_artist_label(&track),
            "Demi Lovato, Speed Radio"
        );
        assert_eq!(downloaded_track_duration_label(&track), "3:12");

        let unknown_artist = DownloadedTrack {
            artists: Vec::new(),
            duration_text: "3:32".to_owned(),
            ..track
        };
        assert_eq!(
            downloaded_track_artist_label(&unknown_artist),
            "Unknown artist"
        );
        assert_eq!(downloaded_track_duration_label(&unknown_artist), "3:32");
    }

    #[test]
    fn downloads_view_builds_across_empty_active_failed_and_collection_states() {
        for dark in [true, false] {
            let empty = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                ..UiState::default()
            };
            let _ = downloads_view(&empty, None);

            let mut populated = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                ..UiState::default()
            };
            populated.downloads.total_bytes = 142 * 1024 * 1024;
            populated.downloads.tracks.insert(
                "v1".to_owned(),
                DownloadedTrack {
                    video_id: "v1".to_owned(),
                    title: "First Track".to_owned(),
                    artists: vec![Link {
                        text: "The Band".to_owned(),
                        browse: None,
                    }],
                    album: None,
                    duration_seconds: 180,
                    duration_text: "3:00".to_owned(),
                    file: "First Track [v1].m4a".to_owned(),
                    cover: None,
                    size_bytes: 5_000_000,
                    format: "m4a".to_owned(),
                    bitrate_kbps: Some(256),
                    added_at_ms: 100,
                    collection_ids: vec!["col1".to_owned()],
                },
            );
            populated.downloads.collections.insert(
                "col1".to_owned(),
                DownloadedCollection {
                    id: "col1".to_owned(),
                    playlist_id: Some("PL1".to_owned()),
                    kind: ItemKind::Album,
                    title: "Saved Album".to_owned(),
                    subtitle: "The Band".to_owned(),
                    cover: None,
                    track_ids: vec!["v1".to_owned()],
                    added_at_ms: 100,
                    updated_at_ms: 200,
                },
            );
            populated.downloads.jobs = vec![
                DownloadJob {
                    video_id: "v2".to_owned(),
                    title: "Queued Song".to_owned(),
                    artist: "Artist".to_owned(),
                    thumb_url: None,
                    collection_id: None,
                    status: DownloadJobStatus::Downloading,
                    progress: 64,
                    speed: Some("2.1 MB/s".to_owned()),
                    error: None,
                },
                DownloadJob {
                    video_id: "v3".to_owned(),
                    title: "Broken Song".to_owned(),
                    artist: "Artist".to_owned(),
                    thumb_url: None,
                    collection_id: None,
                    status: DownloadJobStatus::Failed,
                    progress: 0,
                    speed: None,
                    error: Some("requested format not available --list-formats".to_owned()),
                },
            ];

            let _ = downloads_view(&populated, None);
            let _ = downloads_view(&populated, Some("col1"));

            populated.viewport_w = 720.0;
            let _ = downloads_view(&populated, None);
        }
    }
}

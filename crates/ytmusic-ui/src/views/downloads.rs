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

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, Space, Stack, button, column, container, hover, mouse_area, row, rule, space,
    stack, text, text_input,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Shadow, Theme, Vector};
use ytmusic_core::{
    DownloadJob, DownloadJobStatus, DownloadedCollection, DownloadedTrack, Item, ItemKind,
    LikeStatus, Route, SettingsTab, Thumbnail, WatchEndpoint, clock, duration_text, fold_search,
    humanize_download_error,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::menus::MenuAbout;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, FONT_HEADING, FONT_REGULAR, FONT_SEMIBOLD, Palette};
use crate::views::collection::COLLECTION_FILTER_INPUT_ID;
use crate::views::home_browse::{inner_pane_width, main_pane_width, page_pad_x, page_title};
use crate::widgets::clip_text::clip_text;
use crate::widgets::controls::{icon_button, play_disc_button};
use crate::widgets::drag::{Drags, drag_source};
use crate::widgets::fit_title::text_width;
use crate::widgets::hover_row::{Frame, hover_row};
use crate::widgets::long_list::long_list;
use crate::widgets::media::{cover, empty_state};
use crate::widgets::playing_bars::playing_bars;
use crate::widgets::tip::tip;

/// How far the rows reach out of the page's padding.
const REACH: f32 = 10.0;

/// Renders the Offline Downloads overview or a single downloaded collection detail view.
pub fn downloads_view<'a>(
    state: &'a UiState,
    active_collection_id: Option<&'a str>,
) -> Element<'a, UiMessage> {
    let p = state.palette;
    let active_collection = active_collection_id.and_then(|id| state.downloads.collections.get(id));

    let scoped_tracks = kept_songs(state, active_collection);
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

    let mut page = Column::new().spacing(28.0).width(Length::Fill);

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
                    icons::DOWNLOAD_SIMPLE.at(28.0, p.ink3),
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

    container(page)
        .width(Length::Fill)
        .padding(Padding::from([28.0, page_pad_x(state)]).bottom(132.0))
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
                icons::CARET_LEFT.bold().at(15.0, p.ink2),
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

        let is_col_playing =
            active_collection.is_some_and(|col| state.is_playing_from(col)) && state.is_playing();
        let play_action = active_collection
            .filter(|_| can_play)
            .map(|col| state.play_downloaded(col));
        let play_name = if is_col_playing { "Pause" } else { "Play" };

        let mut col_actions = Row::new()
            .spacing(10.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .push(tip(
                play_disc_button(is_col_playing, 56.0, p, play_action),
                play_name,
                p,
            ))
            .push(tip(
                icon_button(
                    icons::SHUFFLE
                        .bold()
                        .at(20.0, if can_play { p.ink2 } else { p.ink3 })
                        .into(),
                    44.0,
                    false,
                    p,
                    can_play.then(|| UiMessage::PlayDownloadedCollection {
                        collection_id: active_collection_id.map(str::to_owned),
                        shuffle: true,
                    }),
                ),
                "Shuffle",
                p,
            ));

        if let Some(col) = active_collection {
            let remove = icon_button(
                icons::TRASH.at(19.0, p.ink2).into(),
                44.0,
                false,
                p,
                Some(UiMessage::RemoveDownloadedCollection(col.id.clone())),
            );
            col_actions = col_actions.push(tip(remove, "Remove download", p));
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
            .push(page_title(state, heading_title))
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
            let width = main_pane_width(state);
            let is_narrow = width <= 560.0;
            let size = if is_narrow {
                170.0
            } else {
                (width * 0.22).clamp(140.0, 220.0).round()
            };
            let float_shadow = Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.44 } else { 0.18 }),
                offset: Vector::new(0.0, 14.0),
                blur_radius: 38.0,
            };
            let cover_box = container(cover(
                cover_key.as_deref(),
                size,
                14.0,
                col.kind == ItemKind::Artist,
                &state.images,
                p,
            ))
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .style(move |_theme: &Theme| container::Style {
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 14.0.into(),
                },
                shadow: float_shadow,
                ..container::Style::default()
            });

            let gap = (width * 0.03).clamp(18.0, 28.0);
            if is_narrow {
                column![cover_box, meta_col]
                    .spacing(gap)
                    .width(Length::Fill)
                    .into()
            } else {
                row![cover_box, meta_col]
                    .spacing(gap)
                    .align_y(Vertical::Bottom)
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
                    icons::PLAY.fill().at(13.5, p.well),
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
                    icons::SHUFFLE.bold().at(14.5, p.ink),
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
                    icons::CLOUD_SLASH.at(14.5, p.on_accent),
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
                    icons::WIFI_HIGH.at(14.5, p.ink),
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

    let open_folder_btn = tip(
        icon_button(
            icons::FOLDER_OPEN.at(18.0, p.ink2).into(),
            36.0,
            false,
            p,
            Some(UiMessage::OpenDownloadsFolder),
        ),
        "Open downloads folder",
        p,
    );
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

    let beside = fits_beside_buttons(&meta_text, inner_pane_width(state));
    let title_block = column![
        page_title(state, "Downloads"),
        text(meta_text)
            .size(14.0)
            .color(p.ink2)
            .shaping(text::Shaping::Auto),
    ]
    .spacing(8.0);

    if beside {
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
                icons::ARROW_CLOCKWISE.bold().at(13.0, p.ink),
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
    .on_press(UiMessage::RetryDownload(job.video_id.clone()));

    let dismiss_btn = tip(
        icon_button(
            icons::X.at(14.0, p.ink2).into(),
            28.0,
            false,
            p,
            Some(UiMessage::CancelDownloadTrack(job.video_id.clone())),
        ),
        "Dismiss",
        p,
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
            icons::WARNING_CIRCLE.fill().at(17.0, p.danger).into(),
            p.danger.scale_alpha(if p.dark { 0.16 } else { 0.12 }),
        )
    } else if paused {
        (
            icons::PAUSE.fill().at(15.0, p.ink2).into(),
            p.ink.scale_alpha(0.10),
        )
    } else {
        (
            icons::ARROW_CIRCLE_DOWN.fill().at(17.0, p.accent).into(),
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
        let toggle_icon: Element<'a, UiMessage> = icons::play_or_pause(!paused, 12.0, p.ink);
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
                    icons::ARROW_CLOCKWISE.bold().at(13.0, p.ink),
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
                icons::X.at(13.0, p.ink2),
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
    let has_failed = job.status == DownloadJobStatus::Failed;
    if has_failed {
        let again = icon_button(
            icons::ARROW_CLOCKWISE.bold().at(13.5, p.ink2).into(),
            28.0,
            false,
            p,
            Some(UiMessage::RetryDownload(job.video_id.clone())),
        );
        controls = controls.push(tip(again, "Try again", p));
    }
    let cancel = icon_button(
        icons::X.at(14.0, p.ink2).into(),
        28.0,
        false,
        p,
        Some(UiMessage::CancelDownloadTrack(job.video_id.clone())),
    );
    let cancel_name = if has_failed { "Dismiss" } else { "Cancel" };
    controls = controls.push(tip(cancel, cancel_name, p));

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

const CARD_PAD: f32 = 12.0;
const CARD_GAP: f32 = 4.0;

/// How many cards go next to each other, and how large their covers are.
fn card_columns(width: f32) -> (usize, f32) {
    const LEAST: f32 = 176.0;
    let width = width + 2.0 * CARD_PAD;
    let columns = ((width + CARD_GAP) / (LEAST + CARD_GAP)).floor().max(1.0);
    let card = (width - (columns - 1.0) * CARD_GAP) / columns;
    (columns as usize, (card - 2.0 * CARD_PAD).floor())
}

fn downloaded_collections_section<'a>(state: &'a UiState, p: Palette) -> Element<'a, UiMessage> {
    let mut collections: Vec<&'a DownloadedCollection> =
        state.downloads.collections.values().collect();
    collections.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| b.added_at_ms.cmp(&a.added_at_ms))
            .then_with(|| a.title.cmp(&b.title))
    });

    let (columns, art_size) = card_columns(inner_pane_width(state));
    let rows = collections.chunks(columns).map(|collections| {
        let cards = collections
            .iter()
            .map(|col| downloaded_collection_card(col, art_size, state, p));
        Row::with_children(cards).spacing(CARD_GAP).into()
    });
    // The cards have room around them, so the covers line up with the heading
    let grid = container(Column::with_children(rows).spacing(10.0))
        .padding(Padding::ZERO.left(-CARD_PAD).right(-CARD_PAD));

    column![
        text("Albums & playlists")
            .size(22.0)
            .font(FONT_HEADING)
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

    let is_col_current = state.is_playing_from(col);
    let is_col_playing = is_col_current && state.is_playing();
    let play_diameter = 44.0;

    let mut art_layers: Stack<'a, UiMessage> = stack![artwork];

    if is_col_current {
        art_layers = art_layers.push(
            container(play_disc_button(
                is_col_playing,
                play_diameter,
                p,
                (downloaded_count > 0).then(|| state.play_downloaded(col)),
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
        clip_text(col.title.as_str())
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .line_height(1.25)
            .color(if is_col_current { p.accent } else { p.ink }),
    )
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(21.0))
    .align_y(Vertical::Center)
    .clip(true);

    // Matches DownloadsView.vue: download mark + concise track count (never clips mid-word)
    let sub_el = container(
        row![
            icons::ARROW_CIRCLE_DOWN.fill().at(13.5, p.accent),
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

    let mut hover_layers: Stack<'a, UiMessage> = stack![
        space()
            .width(Length::Fixed(art_size))
            .height(Length::Fixed(art_size))
    ];

    if !is_col_current && downloaded_count > 0 {
        hover_layers = hover_layers.push(
            container(play_disc_button(
                false,
                play_diameter,
                p,
                Some(state.play_downloaded(col)),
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

    let menu = UiMessage::OpenMenu(MenuAbout::DownloadedList(col.id.clone()));
    mouse_area(hover(open_card_btn, overlay))
        .on_right_press(menu)
        .into()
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
    let filter = state.collection.filter.as_str();
    let mut shown = scoped_tracks.to_vec();
    shown.retain(|track| is_looked_for(track, filter));
    let visible_count = shown.len();
    let filter_has_text = !filter.is_empty();

    let width = main_pane_width(state);
    let show_album = active_collection.is_none_or(|c| c.kind != ItemKind::Album) && width > 780.0;
    let show_size = width > 560.0;

    let table_body: Element<'a, UiMessage> = if shown.is_empty() {
        let none = text(format!("No downloaded tracks match “{filter}”."));
        container(none.size(14.0).color(p.ink2))
            .padding([18.0, 0.0])
            .into()
    } else {
        let rows = long_list(
            shown.len(),
            DOWNLOAD_ROW_HEIGHT,
            0.0,
            &state.images,
            move |place| {
                let track = shown[place];
                downloaded_track_row(
                    place + 1,
                    track,
                    downloaded_track_to_item(track, active_collection_id, state),
                    active_collection_id,
                    show_album,
                    show_size,
                    state,
                    p,
                )
            },
        );
        container(rows)
            .padding(Padding::ZERO.left(-REACH).right(-REACH))
            .into()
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
                .font(FONT_HEADING)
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

    let dragged = item.clone();
    let menu = UiMessage::OpenMenu(MenuAbout::Downloaded {
        item,
        collection: collection_id.map(str::to_owned),
    });
    let more = menu.clone();
    let frame = Frame {
        height: DOWNLOAD_ROW_HEIGHT,
        radius: DOWNLOAD_ROW_RADIUS,
        surface: Box::new(move |hovered, pressed| match (hovered, pressed) {
            (_, true) => Some(p.ink.scale_alpha(0.15)),
            (true, false) => Some(p.ink.scale_alpha(0.09)),
            (false, false) => None,
        }),
        on_play: Some(Box::new(move || {
            if is_current {
                UiMessage::TogglePlayPause
            } else {
                UiMessage::PlayDownloadedTrack {
                    video_id: track.video_id.clone(),
                    collection_id: collection_id.map(str::to_owned),
                }
            }
        })),
        on_menu: Some(Box::new(move || menu.clone())),
    };
    let row = hover_row(frame, move |hovered| {
        build_downloaded_track_row_content(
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
            hovered,
            &more,
            state,
            p,
        )
    });
    drag_source(row, Some(move || UiMessage::picked_up(&dragged)))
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
    menu: &UiMessage,
    state: &'a UiState,
    p: Palette,
) -> Element<'a, UiMessage> {
    let leading: Element<'a, UiMessage> = if show_hover {
        icons::play_or_pause(is_current && is_playing, 16.0, p.ink)
    } else if is_current {
        playing_bars(is_playing, p.accent, 14.0)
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
        clip_text(track.title.as_str())
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .color(if is_current { p.accent } else { p.ink }),
    )
    .width(Length::Fill)
    .align_y(Vertical::Center)
    .clip(true);

    // Matches `elec_03_downloads.png`: tiny 12px accent download mark right before artist name.
    let sub_line = row![
        icons::ARROW_CIRCLE_DOWN.fill().at(12.0, p.accent),
        container(clip_text(artist_label.to_owned()).size(13.0).color(p.ink2),)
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
        .align_x(Horizontal::Right)
        .clip(true);
        row_el = row_el.push(tip(size_cell, format_label(track), p));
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
        let more = icon_button(
            icons::DOTS_THREE.bold().at(18.0, p.ink2).into(),
            36.0,
            false,
            p,
            Some(menu.clone()),
        );
        tip(more, "More", p)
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
        .push(icons::MAGNIFYING_GLASS.at(15.0, p.ink3))
        .push(
            text_input(placeholder, value)
                .id(COLLECTION_FILTER_INPUT_ID)
                .padding([6.0, 2.0])
                .size(13.5)
                .style(transparent_input_style(p))
                .on_input(UiMessage::CollectionFilterChanged),
        );

    if !value.is_empty() {
        inner = inner.push(icon_button(
            icons::X.at(13.0, p.ink2).into(),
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
    let badge = container(icons::DOWNLOAD_SIMPLE.at(32.0, p.accent))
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
                .font(FONT_HEADING)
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
// Data Conversion & Formatting Helpers
// ---------------------------------------------------------------------------

/// Whether the filter of the page leaves it in.
fn is_looked_for(track: &DownloadedTrack, filter: &str) -> bool {
    let wanted = fold_search(filter.trim());
    let artists = track.artists.iter().map(|artist| artist.text.as_str());
    let album = track.album.iter().map(|album| album.text.as_str());
    let title = std::iter::once(track.title.as_str());
    let said: Vec<&str> = title.chain(artists).chain(album).collect();
    wanted.is_empty() || fold_search(&said.join(" ")).contains(&wanted)
}

/// The songs that the page of the downloads lists at the moment.
pub fn listed_songs<'a>(
    state: &'a UiState,
    collection_id: Option<&str>,
) -> Vec<&'a DownloadedTrack> {
    let collection = collection_id.and_then(|id| state.downloads.collections.get(id));
    let mut songs = kept_songs(state, collection);
    if matches!(state.route, Route::Downloads { .. }) {
        songs.retain(|track| is_looked_for(track, &state.collection.filter));
    }
    songs
}

/// All songs of a collection, or of all the downloads.
pub fn kept_songs<'a>(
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
    if images.has(raw) {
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

pub fn resolve_collection_cover_key(col: &DownloadedCollection, state: &UiState) -> Option<String> {
    if let Some(key) = resolve_local_cover_key(
        col.cover.as_deref(),
        &state.downloads.directory,
        &state.images,
    ) && state.images.has(&key)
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
            if state.images.has(&key) {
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
        colour: None,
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

fn format_label(track: &DownloadedTrack) -> String {
    let format = track.format.to_uppercase();
    match track.bitrate_kbps {
        Some(rate) if rate > 0 => format!("{format} · {rate} kbps"),
        _ => format,
    }
}

/// Whether the buttons have room next to the title and what is said under it.
fn fits_beside_buttons(said: &str, width: f32) -> bool {
    const TITLE: f32 = 220.0;
    const BUTTONS: f32 = 400.0;
    const GAP: f32 = 24.0;
    text_width(said, 14.0, FONT_REGULAR).max(TITLE) + GAP + BUTTONS <= width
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

pub fn format_bytes(bytes: u64) -> String {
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

// ---------------------------------------------------------------------------
// Component Styles (100% Borderless)
// ---------------------------------------------------------------------------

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
    fn covers_fill_the_width() {
        for width in [320.0, 548.0, 700.0, 1180.0] {
            let (columns, art) = card_columns(width);
            let count = columns as f32;
            let taken = count * (art + 2.0 * CARD_PAD) + (count - 1.0) * CARD_GAP;
            assert!(taken <= width + 2.0 * CARD_PAD, "{width}");
            assert!(taken > width + 2.0 * CARD_PAD - count - 1.0, "{width}");
            assert!((152.0..344.0).contains(&art), "{art} in {width}");
        }
    }

    #[test]
    fn the_filter_finds_titles_artists_and_albums() {
        let link = |text: &str| Link {
            text: text.to_owned(),
            browse: None,
        };
        let track = DownloadedTrack {
            video_id: "v1".to_owned(),
            title: "Déjà Vu".to_owned(),
            artists: vec![link("Beyoncé"), link("JAY-Z")],
            album: Some(link("B'Day")),
            duration_seconds: 0,
            duration_text: String::new(),
            file: String::new(),
            cover: None,
            size_bytes: 0,
            format: "m4a".to_owned(),
            bitrate_kbps: Some(256),
            added_at_ms: 0,
            collection_ids: Vec::new(),
        };
        for wanted in ["", "deja", "beyonce", "jay", "  DAY "] {
            assert!(is_looked_for(&track, wanted), "{wanted}");
        }
        assert!(!is_looked_for(&track, "rihanna"));
        assert_eq!(format_label(&track), "M4A · 256 kbps");
    }

    #[test]
    fn the_buttons_go_below_the_title_where_there_is_no_room() {
        let said = "30 tracks · 2 collections · 42 MB";
        assert!(fits_beside_buttons(said, 660.0));
        assert!(!fits_beside_buttons(said, 574.0));
        let more = "Save songs, albums and playlists locally to play offline.";
        assert!(!fits_beside_buttons(more, 660.0));
        assert!(fits_beside_buttons(more, 900.0));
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
                    owners: Vec::new(),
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
                    owners: Vec::new(),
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

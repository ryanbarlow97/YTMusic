//! Offline Downloads view (`views/downloads.rs`) for `ytmusic-ui`.
//!
//! Displays offline storage summary, Offline Mode toggle, failed download
//! recovery banner with humanized messages, live active download queue with
//! progress bars and pause/resume/cancel controls, downloaded Albums & Playlists
//! grid, and the unified sortable `track_table` for downloaded tracks.

use std::path::Path;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    Column, Row, Stack, button, column, container, hover, row, scrollable, space, stack, text,
    text_input,
};
use iced::{
    Alignment, Background, Border, Color, Element, Event, Font, Length, Padding, Rectangle, Size,
    Theme, font, mouse,
};
use ytmusic_core::{
    DownloadJob, DownloadJobStatus, DownloadedCollection, DownloadedTrack, Item, ItemKind,
    LikeStatus, Route, Thumbnail, WatchEndpoint, clock, humanize_download_error,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::widgets::cards::{card_grid, section_header};
use crate::widgets::controls::{icon_button, play_disc_button};
use crate::widgets::media::{cover, empty_state};
use crate::widgets::track_table::{
    TrackRowCallbacks, TrackRowState, TrackTableConfig, sort_track_indices, track_table,
};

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
        .spacing(22.0)
        .width(Length::Fill)
        .max_width(1180.0);

    // 1. Heading (with optional "Back to Downloads" breadcrumb) + Header Controls Row
    page = page.push(header_section(
        state,
        active_collection_id,
        active_collection,
        scoped_tracks.len(),
        scoped_bytes,
        p,
    ));

    // 2. Failed Downloads Banner (ONLY shown when any job is Failed)
    if !failed_jobs.is_empty() {
        page = page.push(failed_downloads_banner(&failed_jobs, p));
    }

    // 3. Active Queue Card (ONLY shown when any job is Queued or Downloading)
    if !active_jobs.is_empty() {
        page = page.push(active_queue_card(&active_jobs, state, p));
    }

    // 4. Downloaded Albums & Playlists Grid (overview only, when collections exist)
    if active_collection_id.is_none() && !state.downloads.collections.is_empty() {
        page = page.push(downloaded_collections_section(state, p));
    }

    // 5. Downloaded Tracks (unified track_table + filter + sort) or Empty State
    let completely_empty = scoped_tracks.is_empty()
        && active_jobs.is_empty()
        && failed_jobs.is_empty()
        && (active_collection_id.is_some() || state.downloads.collections.is_empty());

    if completely_empty {
        let (title, subtitle) = if active_collection_id.is_some() {
            (
                "No downloaded tracks in this collection",
                "Tracks saved for this collection will appear here for offline playback.",
            )
        } else {
            (
                "No downloads yet",
                "Download songs, albums, or playlists to listen offline anytime.",
            )
        };
        page = page.push(
            container(empty_state(
                icons::download(28.0, p.ink3),
                title,
                subtitle,
                None,
                p,
            ))
            .width(Length::Fill)
            .height(Length::Fixed(340.0)),
        );
    } else if !scoped_tracks.is_empty() {
        page = page.push(downloaded_tracks_section(
            state,
            active_collection_id,
            &scoped_tracks,
            p,
        ));
    }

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
// Header & Controls Row
// ---------------------------------------------------------------------------

fn header_section<'a>(
    state: &'a UiState,
    active_collection_id: Option<&'a str>,
    active_collection: Option<&'a DownloadedCollection>,
    track_count: usize,
    total_bytes: u64,
    p: Palette,
) -> Element<'a, UiMessage> {
    let mut top_col = Column::new().spacing(10.0).width(Length::Fill);

    if active_collection_id.is_some() {
        let back_btn = button(
            row![
                icons::chevron_left(15.0, p.ink2),
                text("Back to Downloads")
                    .size(13.0)
                    .font(FONT_MEDIUM)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(5.0)
            .align_y(Alignment::Center),
        )
        .padding([5.0, 10.0])
        .style(theme::ghost_button_style(p))
        .on_press(UiMessage::Navigate(Route::Downloads {
            collection_id: None,
        }));
        top_col = top_col.push(back_btn);
    }

    let heading_title = active_collection.map(|col| col.title.as_str()).unwrap_or(
        if active_collection_id.is_some() {
            "Collection"
        } else {
            "Downloads"
        },
    );

    let mut title_block = Column::new().spacing(4.0).width(Length::Fill).push(
        text(heading_title)
            .size(28.0)
            .font(FONT_BOLD)
            .line_height(1.15)
            .color(p.ink)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    );

    if let Some(col) = active_collection
        && !col.subtitle.trim().is_empty()
    {
        title_block = title_block.push(
            text(col.subtitle.as_str())
                .size(13.5)
                .color(p.ink2)
                .shaping(text::Shaping::Auto),
        );
    }

    top_col = top_col.push(title_block);

    // Header Controls Row: storage summary, Offline Mode toggle pill, Play all / Shuffle, Open folder
    let summary_text = format!(
        "{} · {}",
        tracks_count_label(track_count),
        format_bytes(total_bytes)
    );
    let summary_pill = container(
        text(summary_text)
            .size(12.5)
            .font(FONT_MEDIUM)
            .color(p.ink2)
            .wrapping(text::Wrapping::None),
    )
    .padding([6.0, 12.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(p.surface)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    });

    let offline_on = state.config.downloads.offline_mode;
    let offline_icon = if offline_on {
        icons::wifi_off(14.0, p.on_accent)
    } else {
        icons::wifi(14.0, p.ink2)
    };
    let offline_pill = button(
        row![
            offline_icon,
            text(if offline_on {
                "Offline mode: On"
            } else {
                "Offline mode"
            })
            .size(13.0)
            .font(if offline_on {
                FONT_SEMIBOLD
            } else {
                FONT_MEDIUM
            })
            .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
    )
    .padding([7.0, 14.0])
    .style(theme::pill_button_style(p, offline_on))
    .on_press(UiMessage::ToggleOfflineMode(!offline_on));

    let can_play = track_count > 0;
    let play_all_btn = button(
        row![
            icons::play_optical(
                13.0,
                if can_play {
                    p.on_accent
                } else {
                    p.on_accent.scale_alpha(0.55)
                },
            ),
            text("Play all")
                .size(13.0)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
    )
    .padding([8.0, 16.0])
    .style(theme::accent_button_style(p))
    .on_press_maybe(can_play.then(|| UiMessage::PlayDownloadedCollection {
        collection_id: active_collection_id.map(str::to_owned),
        shuffle: false,
    }));

    let shuffle_btn = button(
        row![
            icons::shuffle(14.0, if can_play { p.ink } else { p.ink3 }),
            text("Shuffle")
                .size(13.0)
                .font(FONT_MEDIUM)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center),
    )
    .padding([8.0, 15.0])
    .style(theme::pill_button_style(p, false))
    .on_press_maybe(can_play.then(|| UiMessage::PlayDownloadedCollection {
        collection_id: active_collection_id.map(str::to_owned),
        shuffle: true,
    }));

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

    let mut actions_row = Row::new()
        .spacing(10.0)
        .align_y(Alignment::Center)
        .push(summary_pill)
        .push(offline_pill)
        .push(play_all_btn)
        .push(shuffle_btn)
        .push(open_folder_btn);

    if let Some(col) = active_collection {
        let remove_col_btn = button(
            row![
                icons::trash(14.0, p.danger),
                text("Remove collection")
                    .size(13.0)
                    .font(FONT_MEDIUM)
                    .color(p.danger)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Alignment::Center),
        )
        .padding([8.0, 14.0])
        .style(subtle_danger_button_style(p))
        .on_press(UiMessage::RemoveDownloadedCollection(col.id.clone()));
        actions_row = actions_row.push(remove_col_btn);
    }

    top_col = top_col.push(
        actions_row
            .width(Length::Fill)
            .wrap()
            .vertical_spacing(10.0),
    );
    top_col.into()
}

// ---------------------------------------------------------------------------
// Failed Downloads Banner
// ---------------------------------------------------------------------------

fn failed_downloads_banner<'a>(
    failed_jobs: &[&'a DownloadJob],
    p: Palette,
) -> Element<'a, UiMessage> {
    let count = failed_jobs.len();
    let heading = if count == 1 {
        "1 download failed".to_owned()
    } else {
        format!("{count} downloads failed")
    };

    let retry_btn = button(
        row![
            icons::refresh(13.0, p.ink),
            text("Retry failed")
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center),
    )
    .padding([6.0, 12.0])
    .style(theme::pill_button_style(p, false))
    .on_press(UiMessage::RetryFailedDownloads);

    let clear_btn = button(
        text("Clear")
            .size(12.5)
            .font(FONT_MEDIUM)
            .wrapping(text::Wrapping::None),
    )
    .padding([6.0, 11.0])
    .style(theme::ghost_button_style(p))
    .on_press(UiMessage::ClearFailedDownloads);

    let banner_header = row![
        icons::alert(17.0, p.danger),
        text(heading).size(14.5).font(FONT_SEMIBOLD).color(p.ink),
        space::horizontal(),
        retry_btn,
        clear_btn,
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut job_rows = Column::new().spacing(8.0).width(Length::Fill);
    for job in failed_jobs {
        let friendly_err =
            humanize_download_error(job.error.as_deref().unwrap_or("Download failed."));

        let title_line = if job.artist.trim().is_empty() {
            job.title.clone()
        } else {
            format!("{} — {}", job.title, job.artist)
        };

        let meta = column![
            container(
                text(title_line)
                    .size(13.5)
                    .font(FONT_MEDIUM)
                    .color(p.ink)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
            text(friendly_err)
                .size(12.0)
                .color(p.danger)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(2.0)
        .width(Length::Fill);

        let dismiss_btn = icon_button(
            icons::close(14.0, p.ink2).into(),
            28.0,
            false,
            p,
            Some(UiMessage::CancelDownloadTrack(job.video_id.clone())),
        );

        let job_row = container(
            row![meta, dismiss_btn]
                .spacing(10.0)
                .align_y(Alignment::Center)
                .width(Length::Fill),
        )
        .padding([8.0, 12.0])
        .width(Length::Fill)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.surface.scale_alpha(0.75))),
            border: Border {
                color: p.danger.scale_alpha(0.24),
                width: 1.0,
                radius: 10.0.into(),
            },
            ..container::Style::default()
        });

        job_rows = job_rows.push(job_row);
    }

    let bg_alpha = if p.dark { 0.13 } else { 0.08 };
    container(
        column![banner_header, job_rows]
            .spacing(12.0)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([16.0, 18.0])
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(p.danger.scale_alpha(bg_alpha))),
        border: Border {
            color: p.danger.scale_alpha(0.42),
            width: 1.0,
            radius: 14.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

// ---------------------------------------------------------------------------
// Active Queue Card
// ---------------------------------------------------------------------------

fn active_queue_card<'a>(
    active_jobs: &[&'a DownloadJob],
    state: &'a UiState,
    p: Palette,
) -> Element<'a, UiMessage> {
    let paused = state.downloads.paused;
    let count = active_jobs.len();

    let heading = if paused {
        format!("Downloads paused ({count})")
    } else {
        format!("Downloading ({count})")
    };

    let pause_resume_btn = if paused {
        button(
            row![
                icons::play_optical(12.0, p.on_accent),
                text("Resume")
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Alignment::Center),
        )
        .padding([6.0, 13.0])
        .style(theme::accent_button_style(p))
        .on_press(UiMessage::ResumeDownloads)
    } else {
        button(
            row![
                icons::pause(13.0, p.ink),
                text("Pause")
                    .size(12.5)
                    .font(FONT_SEMIBOLD)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(6.0)
            .align_y(Alignment::Center),
        )
        .padding([6.0, 13.0])
        .style(theme::pill_button_style(p, false))
        .on_press(UiMessage::PauseDownloads)
    };

    let cancel_all_btn = button(
        text("Cancel all")
            .size(12.5)
            .font(FONT_MEDIUM)
            .color(p.danger)
            .wrapping(text::Wrapping::None),
    )
    .padding([6.0, 12.0])
    .style(subtle_danger_button_style(p))
    .on_press(UiMessage::CancelAllDownloads);

    let card_header = row![
        icons::download(16.0, p.accent),
        text(heading).size(15.0).font(FONT_SEMIBOLD).color(p.ink),
        space::horizontal(),
        pause_resume_btn,
        cancel_all_btn,
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut rows = Column::new().spacing(10.0).width(Length::Fill);
    for job in active_jobs {
        rows = rows.push(active_job_row(job, paused, &state.images, p));
    }

    container(column![card_header, rows].spacing(14.0).width(Length::Fill))
        .width(Length::Fill)
        .padding([16.0, 18.0])
        .style(move |_theme: &Theme| theme::glass_card_style(p, 16.0))
        .into()
}

fn active_job_row<'a>(
    job: &'a DownloadJob,
    paused: bool,
    images: &'a ImageCache,
    p: Palette,
) -> Element<'a, UiMessage> {
    let pct = job.progress.min(100);
    let artwork = cover(job.thumb_url.as_deref(), 40.0, 6.0, false, images, p);

    let status_text = match job.status {
        DownloadJobStatus::Queued => {
            if paused {
                "Paused · Queued".to_owned()
            } else {
                "Queued".to_owned()
            }
        }
        DownloadJobStatus::Downloading => {
            if paused {
                format!("Paused · {pct}%")
            } else if let Some(speed) = job.speed.as_deref().filter(|s| !s.trim().is_empty()) {
                format!("{pct}% · {speed}")
            } else {
                format!("{pct}%")
            }
        }
        DownloadJobStatus::Failed => "Failed".to_owned(),
    };

    let title_row = row![
        container(
            text(job.title.as_str())
                .size(13.5)
                .font(FONT_MEDIUM)
                .color(p.ink)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true),
        text(status_text)
            .size(11.5)
            .font(Font::MONOSPACE)
            .color(if paused { p.ink3 } else { p.accent })
            .wrapping(text::Wrapping::None),
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut info_col = Column::new()
        .spacing(4.0)
        .width(Length::Fill)
        .push(title_row);

    if !job.artist.trim().is_empty() {
        info_col = info_col.push(
            container(
                text(job.artist.as_str())
                    .size(12.0)
                    .color(p.ink2)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
        );
    }

    info_col = info_col.push(progress_strip(pct, paused, p));

    let cancel_btn = icon_button(
        icons::close(14.0, p.ink2).into(),
        28.0,
        false,
        p,
        Some(UiMessage::CancelDownloadTrack(job.video_id.clone())),
    );

    container(
        row![artwork, info_col, cancel_btn]
            .spacing(12.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
    )
    .padding([10.0, 12.0])
    .width(Length::Fill)
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(p.surface)),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 10.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn progress_strip<'a>(percent: u8, paused: bool, p: Palette) -> Element<'a, UiMessage> {
    let clamped = percent.min(100);
    let fill_color = if paused {
        p.ink3.scale_alpha(0.60)
    } else {
        p.accent
    };

    let mut bar = Row::new().width(Length::Fill).height(Length::Fixed(5.0));

    if clamped > 0 {
        bar = bar.push(
            container(space())
                .width(Length::FillPortion(u16::from(clamped)))
                .height(Length::Fixed(5.0))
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
                .height(Length::Fixed(5.0)),
        );
    }

    container(bar)
        .width(Length::Fill)
        .height(Length::Fixed(5.0))
        .clip(true)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.raise2)),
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
// Downloaded Albums & Playlists Grid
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

    let heading = section_header(None, "Albums & playlists", None, None, p);
    let grid = card_grid(cards, cols, 16.0);

    column![heading, grid]
        .spacing(14.0)
        .width(Length::Fill)
        .into()
}

fn downloaded_collection_card<'a>(
    col: &'a DownloadedCollection,
    art_size: f32,
    state: &'a UiState,
    p: Palette,
) -> Element<'a, UiMessage> {
    const CARD_PAD: f32 = 10.0;
    let card_w = art_size + CARD_PAD * 2.0;

    let downloaded_count = col
        .track_ids
        .iter()
        .filter(|vid| state.downloads.tracks.contains_key(vid.as_str()))
        .count();

    let cover_key = resolve_collection_cover_key(col, state);
    let artwork = cover(
        cover_key.as_deref(),
        art_size,
        10.0,
        col.kind == ItemKind::Artist,
        &state.images,
        p,
    );

    let is_col_current = state
        .player
        .playlist_id
        .as_deref()
        .is_some_and(|pid| pid == col.id || col.playlist_id.as_deref() == Some(pid));
    let is_col_playing = is_col_current && state.is_playing();
    let play_diameter = (art_size * 0.24).clamp(34.0, 42.0).round();

    let offline_badge = container(icons::circle_arrow_down(12.0, Color::WHITE))
        .width(Length::Fixed(22.0))
        .height(Length::Fixed(22.0))
        .center(Length::Fixed(22.0))
        .style(|_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.06, 0.06, 0.08, 0.78))),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
                width: 1.0,
                radius: 999.0.into(),
            },
            ..container::Style::default()
        });

    let mut art_layers: Stack<'a, UiMessage> = stack![
        artwork,
        container(offline_badge)
            .width(Length::Fixed(art_size))
            .height(Length::Fixed(art_size))
            .align_x(Horizontal::Left)
            .align_y(Vertical::Bottom)
            .padding(8.0),
    ];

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
            .padding(8.0),
        );
    }

    let art_box = art_layers
        .width(Length::Fixed(art_size))
        .height(Length::Fixed(art_size));

    let title_el = container(
        text(col.title.as_str())
            .size(14.0)
            .font(FONT_SEMIBOLD)
            .line_height(1.22)
            .color(if is_col_current { p.accent } else { p.ink })
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(art_size))
    .height(Length::Fixed(20.0))
    .align_y(Vertical::Center)
    .clip(true);

    let sub_line = if col.subtitle.trim().is_empty() {
        tracks_count_label(downloaded_count)
    } else {
        format!(
            "{} · {}",
            col.subtitle,
            tracks_count_label(downloaded_count)
        )
    };

    let sub_el = container(
        text(sub_line)
            .size(12.0)
            .line_height(1.22)
            .color(p.ink2)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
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
        .style(collection_card_style(p, is_col_current))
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
            .padding(8.0),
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
// Downloaded Tracks (Filter + Sort + Unified track_table)
// ---------------------------------------------------------------------------

fn downloaded_tracks_section<'a>(
    state: &'a UiState,
    active_collection_id: Option<&'a str>,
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

    let filter_has_text = !state.collection.filter.is_empty();
    let mut filter_bar_inner = Row::new()
        .spacing(8.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(icons::search(15.0, p.ink3))
        .push(
            text_input("Filter downloaded tracks…", &state.collection.filter)
                .padding([6.0, 2.0])
                .size(13.5)
                .style(transparent_input_style(p))
                .on_input(UiMessage::CollectionFilterChanged),
        );

    if filter_has_text {
        filter_bar_inner = filter_bar_inner.push(icon_button(
            icons::close(13.0, p.ink2).into(),
            24.0,
            false,
            p,
            Some(UiMessage::CollectionFilterChanged(String::new())),
        ));
    }

    let filter_box = container(filter_bar_inner)
        .width(Length::Fixed(280.0))
        .padding([3.0, 12.0])
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(p.surface)),
            border: Border {
                color: p.border,
                width: 1.0,
                radius: 999.0.into(),
            },
            ..container::Style::default()
        });

    let count_badge = text(if filter_has_text {
        format!("{} of {}", visible_indices.len(), items.len())
    } else {
        tracks_count_label(items.len())
    })
    .size(12.5)
    .color(p.ink3)
    .wrapping(text::Wrapping::None);

    let section_top = row![
        text("Tracks").size(22.0).font(FONT_BOLD).color(p.ink),
        count_badge,
        space::horizontal(),
        filter_box,
    ]
    .spacing(12.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let table_body: Element<'a, UiMessage> = if visible_indices.is_empty() {
        let clear_action = button(
            text("Clear filter")
                .size(13.0)
                .font(FONT_SEMIBOLD)
                .wrapping(text::Wrapping::None),
        )
        .padding([8.0, 16.0])
        .style(theme::pill_button_style(p, false))
        .on_press(UiMessage::CollectionFilterChanged(String::new()));

        container(empty_state(
            icons::search(26.0, p.ink3),
            "No matching tracks",
            "Try a different search term or clear your filter.",
            Some(clear_action.into()),
            p,
        ))
        .width(Length::Fill)
        .height(Length::Fixed(260.0))
        .into()
    } else {
        let row_states: Vec<TrackRowState> = scoped_tracks
            .iter()
            .map(|track| {
                let is_current = state.is_track_current(&track.video_id);
                let is_liked = state.effective_like(&track.video_id, LikeStatus::Indifferent)
                    == LikeStatus::Like;
                TrackRowState {
                    is_current,
                    is_playing: is_current && state.is_playing(),
                    is_downloaded: true,
                    is_downloading: false,
                    download_progress: None,
                    is_liked,
                    is_selected: false,
                    phase: state.anim_time,
                }
            })
            .collect();

        let config = TrackTableConfig {
            numbered: true,
            show_cover: true,
            show_album: true,
            show_plays: false,
            sortable: true,
            sort: state.collection.sort,
            dir: state.collection.dir,
        };

        Element::new(OwnedDownloadedTrackTable {
            items,
            indices: visible_indices,
            row_states,
            config,
            images: &state.images,
            palette: p,
            collection_id: active_collection_id.map(str::to_owned),
        })
    };

    column![section_top, table_body]
        .spacing(12.0)
        .width(Length::Fill)
        .into()
}

// ---------------------------------------------------------------------------
// Owned Wrapper Around Unified `track_table` (Zero Hand-Rolled Table Copy)
// ---------------------------------------------------------------------------

struct OwnedDownloadedTrackTableTag;

/// Owns the ephemeral `Vec<Item>` converted from `DownloadedTrack` records so the
/// unified [`track_table`] widget can borrow `&[Item]` cleanly with zero unsafe code
/// and full Iced `Tree` state preservation across frames.
struct OwnedDownloadedTrackTable<'a> {
    items: Vec<Item>,
    indices: Vec<usize>,
    row_states: Vec<TrackRowState>,
    config: TrackTableConfig,
    images: &'a ImageCache,
    palette: Palette,
    collection_id: Option<String>,
}

impl<'a> OwnedDownloadedTrackTable<'a> {
    fn build_table<'s>(&'s self) -> Element<'s, UiMessage> {
        let collection_id = self.collection_id.clone();
        let row_states = &self.row_states;

        let callbacks = TrackRowCallbacks::new(
            move |idx, item| {
                let is_current = row_states.get(idx).is_some_and(|s| s.is_current);
                if is_current {
                    UiMessage::TogglePlayPause
                } else {
                    UiMessage::PlayDownloadedTrack {
                        video_id: item.video_id.clone().unwrap_or_else(|| item.key.clone()),
                        collection_id: collection_id.clone(),
                    }
                }
            },
            move |idx, item| {
                let video_id = item.video_id.as_deref().unwrap_or(item.key.as_str());
                let is_liked = row_states.get(idx).is_some_and(|s| s.is_liked);
                let next = if is_liked {
                    LikeStatus::Indifferent
                } else {
                    LikeStatus::Like
                };
                Some(UiMessage::ToggleLikeVideo(video_id.to_owned(), next))
            },
            |target| UiMessage::OpenBrowse(target.clone()),
            |target| UiMessage::OpenBrowse(target.clone()),
            |_idx, item| UiMessage::OpenItemContextMenu {
                item: item.clone(),
                anchor_x: 0.0,
                anchor_y: 0.0,
            },
            UiMessage::CollectionSortClicked,
        );

        track_table(
            &self.items,
            Some(self.indices.as_slice()),
            self.config,
            self.images,
            self.palette,
            move |idx, _item| row_states.get(idx).copied().unwrap_or_default(),
            callbacks,
        )
    }
}

impl<'a> Widget<UiMessage, Theme, iced::Renderer> for OwnedDownloadedTrackTable<'a> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<OwnedDownloadedTrackTableTag>()
    }

    fn state(&self) -> tree::State {
        tree::State::None
    }

    fn children(&self) -> Vec<Tree> {
        let table = self.build_table();
        vec![Tree::new(&table)]
    }

    fn diff(&self, tree: &mut Tree) {
        let table = self.build_table();
        tree.diff_children(std::slice::from_ref(&table));
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let mut table = self.build_table();
        if let Some(child_tree) = tree.children.first_mut() {
            table.as_widget_mut().layout(child_tree, renderer, limits)
        } else {
            layout::Node::new(Size::ZERO)
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let mut table = self.build_table();
        if let Some(child_tree) = tree.children.first_mut() {
            table
                .as_widget_mut()
                .operate(child_tree, layout, renderer, operation);
        }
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
        let mut table = self.build_table();
        if let Some(child_tree) = tree.children.first_mut() {
            table.as_widget_mut().update(
                child_tree, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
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
        let table = self.build_table();
        if let Some(child_tree) = tree.children.first() {
            table
                .as_widget()
                .mouse_interaction(child_tree, layout, cursor, viewport, renderer)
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
        let table = self.build_table();
        if let Some(child_tree) = tree.children.first() {
            table
                .as_widget()
                .draw(child_tree, renderer, theme, style, layout, cursor, viewport);
        }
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

fn tracks_count_label(count: usize) -> String {
    if count == 1 {
        "1 track".to_owned()
    } else {
        format!("{count} tracks")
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
    (state.viewport_w - sidebar_w - panel_w - 64.0).max(320.0)
}

fn collection_grid_columns(content_w: f32) -> usize {
    ((content_w / 192.0).floor() as usize).clamp(2, 5)
}

fn collection_card_art_size(content_w: f32, cols: usize) -> f32 {
    let gaps = (cols.saturating_sub(1) as f32) * 16.0;
    let card_w = (content_w - gaps) / (cols.max(1) as f32);
    (card_w - 22.0).clamp(112.0, 176.0).floor()
}

// ---------------------------------------------------------------------------
// Component Styles
// ---------------------------------------------------------------------------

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

fn collection_card_style(
    p: Palette,
    is_current: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let base_border = Border {
        color: if is_current {
            p.accent.scale_alpha(0.42)
        } else {
            p.border
        },
        width: 1.0,
        radius: 14.0.into(),
    };

    move |_theme, status| match status {
        button::Status::Active => button::Style {
            background: Some(Background::Color(p.surface)),
            text_color: p.ink,
            border: base_border,
            ..button::Style::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(p.raise)),
            text_color: p.ink,
            border: Border {
                color: if is_current {
                    p.accent.scale_alpha(0.60)
                } else {
                    p.border_strong
                },
                ..base_border
            },
            ..button::Style::default()
        },
        button::Status::Pressed => button::Style {
            background: Some(Background::Color(p.raise2)),
            text_color: p.ink,
            border: base_border,
            ..button::Style::default()
        },
        button::Status::Disabled => button::Style {
            background: Some(Background::Color(p.surface.scale_alpha(0.65))),
            text_color: p.ink3,
            border: base_border,
            ..button::Style::default()
        },
    }
}

fn artwork_delete_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
            width: 1.0,
            radius: 999.0.into(),
        };
        match status {
            button::Status::Hovered | button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.danger)),
                text_color: Color::WHITE,
                border: Border {
                    color: p.danger,
                    ..border
                },
                ..button::Style::default()
            },
            _ => button::Style {
                background: Some(Background::Color(Color::from_rgba(0.06, 0.06, 0.08, 0.76))),
                text_color: Color::WHITE,
                border,
                ..button::Style::default()
            },
        }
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
    fn downloads_view_builds_across_empty_active_failed_and_collection_states() {
        let empty = UiState::default();
        let _ = downloads_view(&empty, None);

        let mut populated = UiState::default();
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
    }
}

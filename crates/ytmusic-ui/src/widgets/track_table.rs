//! Unified track row and sortable track table widgets for `ytmusic-ui`.
//!
//! Shared across collection (album, playlist, podcast), search, library,
//! artist, and offline downloads views so every tracklist has pixel-locked
//! columns, zero-jitter hover transitions, and consistent keyboard/pointer
//! affordances.

use std::cmp::Ordering;

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{Column, Row, Space, Stack, button, container, rule, text};
use iced::{
    Background, Border, Color, Element, Event, Font, Length, Padding, Rectangle, Shadow, Size,
    Theme, Vector, font, mouse, touch, window,
};
use ytmusic_core::{BrowseTarget, Item, best_thumbnail, fold_search, parse_duration_str};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::theme::Palette;
use crate::widgets::media::{cover, playing_bars};

// ---------------------------------------------------------------------------
// Shared Column Geometry (Header <-> Row Alignment Contract)
// ---------------------------------------------------------------------------

/// Fixed track row height in logical pixels (invariant across hover states).
pub const TRACK_ROW_HEIGHT: f32 = 54.0;

/// Fixed table header bar height in logical pixels.
pub const TRACK_HEADER_HEIGHT: f32 = 34.0;

const ROW_PAD_X: f32 = 12.0;
const ROW_RADIUS: f32 = 8.0;
const COL_GAP: f32 = 12.0;

const COL_INDEX_W: f32 = 32.0;
const COL_TITLE_PORTION: u16 = 5;
const COL_ALBUM_PORTION: u16 = 3;
const COL_PLAYS_W: f32 = 88.0;
const COL_LIKE_W: f32 = 34.0;
const COL_DURATION_W: f32 = 68.0;
const COL_MENU_W: f32 = 32.0;

const COVER_SIZE: f32 = 40.0;
const COVER_RADIUS: f32 = 6.0;
const ACTION_BTN_SIZE: f32 = 30.0;

const TITLE_FONT: Font = Font {
    weight: font::Weight::Medium,
    ..Font::DEFAULT
};

const TITLE_CURRENT_FONT: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};

const BADGE_FONT: Font = Font {
    weight: font::Weight::Bold,
    ..Font::DEFAULT
};

const HEADER_FONT: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};

// ---------------------------------------------------------------------------
// Sorting & Filtering Model
// ---------------------------------------------------------------------------

/// Active sort column for a track table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrackSort {
    #[default]
    Default,
    Title,
    Artist,
    Album,
    Duration,
}

impl TrackSort {
    /// Human-readable column label for menus and headers.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Title => "Title",
            Self::Artist => "Artist",
            Self::Album => "Album",
            Self::Duration => "Length",
        }
    }

    /// Computes the next `(sort, dir)` state when a user clicks a column header.
    ///
    /// Clicking the active column toggles ascending/descending order; clicking
    /// a different column activates it in ascending order.
    #[must_use]
    pub const fn next_state(current: Self, current_dir: SortDir, clicked: Self) -> (Self, SortDir) {
        if matches!(
            (current, clicked),
            (Self::Default, Self::Default)
                | (Self::Title, Self::Title)
                | (Self::Artist, Self::Artist)
                | (Self::Album, Self::Album)
                | (Self::Duration, Self::Duration)
        ) {
            (current, current_dir.toggle())
        } else {
            (clicked, SortDir::Asc)
        }
    }
}

/// Sort direction for a track table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortDir {
    #[default]
    Asc,
    Desc,
}

impl SortDir {
    /// Flips [`SortDir::Asc`] to [`SortDir::Desc`] and vice versa.
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }
}

/// Filters and sorts track indices without mutating the source slice.
///
/// Filtering uses [`ytmusic_core::fold_search`] (case- and diacritic-insensitive)
/// against each item's title, artists, and album. Multi-word queries match when
/// every whitespace-separated token appears in at least one of those fields.
/// Missing metadata (empty artist/album or unknown duration) always sorts after
/// populated entries, with the original index used as a deterministic tie-breaker.
#[must_use]
pub fn sort_track_indices(
    items: &[Item],
    sort: TrackSort,
    dir: SortDir,
    filter: &str,
) -> Vec<usize> {
    let query = fold_search(filter);

    let mut matched: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item_matches_filter(item, &query))
        .map(|(idx, _)| idx)
        .collect();

    match sort {
        TrackSort::Default => {
            if dir == SortDir::Desc {
                matched.reverse();
            }
            matched
        }
        TrackSort::Title => {
            let mut keyed: Vec<(usize, String)> = matched
                .into_iter()
                .map(|idx| (idx, fold_search(&items[idx].title)))
                .collect();
            keyed.sort_by(|(idx_a, a), (idx_b, b)| {
                apply_dir(a.cmp(b), dir).then_with(|| idx_a.cmp(idx_b))
            });
            keyed.into_iter().map(|(idx, _)| idx).collect()
        }
        TrackSort::Artist => {
            let mut keyed: Vec<(usize, Option<String>, String)> = matched
                .into_iter()
                .map(|idx| {
                    let item = &items[idx];
                    let artist_key = folded_artists_key(item);
                    let title_key = fold_search(&item.title);
                    (idx, artist_key, title_key)
                })
                .collect();
            keyed.sort_by(|(idx_a, art_a, title_a), (idx_b, art_b, title_b)| {
                cmp_optional_key(art_a.as_deref(), art_b.as_deref(), dir)
                    .then_with(|| title_a.cmp(title_b))
                    .then_with(|| idx_a.cmp(idx_b))
            });
            keyed.into_iter().map(|(idx, _, _)| idx).collect()
        }
        TrackSort::Album => {
            let mut keyed: Vec<(usize, Option<String>, String)> = matched
                .into_iter()
                .map(|idx| {
                    let item = &items[idx];
                    let album_key = item
                        .album
                        .as_ref()
                        .map(|link| fold_search(&link.text))
                        .filter(|s| !s.is_empty());
                    let title_key = fold_search(&item.title);
                    (idx, album_key, title_key)
                })
                .collect();
            keyed.sort_by(|(idx_a, alb_a, title_a), (idx_b, alb_b, title_b)| {
                cmp_optional_key(alb_a.as_deref(), alb_b.as_deref(), dir)
                    .then_with(|| title_a.cmp(title_b))
                    .then_with(|| idx_a.cmp(idx_b))
            });
            keyed.into_iter().map(|(idx, _, _)| idx).collect()
        }
        TrackSort::Duration => {
            let mut keyed: Vec<(usize, Option<u32>)> = matched
                .into_iter()
                .map(|idx| {
                    let secs = items[idx]
                        .duration
                        .as_deref()
                        .filter(|raw| raw.contains(':'))
                        .map(parse_duration_str)
                        .filter(|&secs| secs > 0);
                    (idx, secs)
                })
                .collect();
            keyed.sort_by(|(idx_a, dur_a), (idx_b, dur_b)| {
                cmp_optional_key(*dur_a, *dur_b, dir).then_with(|| idx_a.cmp(idx_b))
            });
            keyed.into_iter().map(|(idx, _)| idx).collect()
        }
    }
}

fn item_matches_filter(item: &Item, folded_query: &str) -> bool {
    if folded_query.is_empty() {
        return true;
    }

    let title = fold_search(&item.title);
    if title.contains(folded_query) {
        return true;
    }

    let artists: Vec<String> = item
        .artists
        .iter()
        .map(|link| fold_search(&link.text))
        .collect();
    if artists.iter().any(|artist| artist.contains(folded_query)) {
        return true;
    }

    let album = item.album.as_ref().map(|link| fold_search(&link.text));
    if album
        .as_deref()
        .is_some_and(|alb| alb.contains(folded_query))
    {
        return true;
    }

    if folded_query.contains(' ') {
        return folded_query.split(' ').all(|token| {
            title.contains(token)
                || artists.iter().any(|artist| artist.contains(token))
                || album.as_deref().is_some_and(|alb| alb.contains(token))
        });
    }

    false
}

fn folded_artists_key(item: &Item) -> Option<String> {
    if item.artists.is_empty() {
        return None;
    }
    let joined: String = item
        .artists
        .iter()
        .map(|link| link.text.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let folded = fold_search(&joined);
    (!folded.is_empty()).then_some(folded)
}

#[inline]
fn apply_dir(ord: Ordering, dir: SortDir) -> Ordering {
    match dir {
        SortDir::Asc => ord,
        SortDir::Desc => ord.reverse(),
    }
}

#[inline]
fn cmp_optional_key<T: Ord>(a: Option<T>, b: Option<T>, dir: SortDir) -> Ordering {
    match (a, b) {
        (Some(va), Some(vb)) => apply_dir(va.cmp(&vb), dir),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

// ---------------------------------------------------------------------------
// Public Row & Table Options / Callbacks
// ---------------------------------------------------------------------------

/// Presentation and live status options for a single track row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackRowOptions {
    /// 1-based track number when numbered.
    pub index: Option<usize>,
    /// False on Album tracklists, true on Playlists / Search / Downloads.
    pub show_cover: bool,
    pub show_album: bool,
    pub show_plays: bool,
    pub is_current: bool,
    pub is_playing: bool,
    pub is_downloaded: bool,
    pub is_downloading: bool,
    pub download_progress: Option<u8>,
    pub is_liked: bool,
    pub is_selected: bool,
    /// Animation phase in radians/turns forwarded to `playing_bars`.
    pub phase: f32,
}

impl Default for TrackRowOptions {
    fn default() -> Self {
        Self {
            index: None,
            show_cover: true,
            show_album: true,
            show_plays: false,
            is_current: false,
            is_playing: false,
            is_downloaded: false,
            is_downloading: false,
            download_progress: None,
            is_liked: false,
            is_selected: false,
            phase: 0.0,
        }
    }
}

/// Per-row dynamic playback, download, like, and selection state supplied to [`track_table`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TrackRowState {
    pub is_current: bool,
    pub is_playing: bool,
    pub is_downloaded: bool,
    pub is_downloading: bool,
    pub download_progress: Option<u8>,
    pub is_liked: bool,
    pub is_selected: bool,
    pub phase: f32,
}

impl TrackRowState {
    /// Combines this per-row state with table-wide column config and optional 1-based track index.
    #[must_use]
    pub const fn into_options(
        self,
        index: Option<usize>,
        config: TrackTableConfig,
    ) -> TrackRowOptions {
        TrackRowOptions {
            index,
            show_cover: config.show_cover,
            show_album: config.show_album,
            show_plays: config.show_plays,
            is_current: self.is_current,
            is_playing: self.is_playing,
            is_downloaded: self.is_downloaded,
            is_downloading: self.is_downloading,
            download_progress: self.download_progress,
            is_liked: self.is_liked,
            is_selected: self.is_selected,
            phase: self.phase,
        }
    }
}

/// Column layout and sort configuration shared between [`track_table_header`] and [`track_table`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackTableConfig {
    pub numbered: bool,
    pub show_cover: bool,
    pub show_album: bool,
    pub show_plays: bool,
    pub sortable: bool,
    pub sort: TrackSort,
    pub dir: SortDir,
}

impl Default for TrackTableConfig {
    fn default() -> Self {
        Self {
            numbered: true,
            show_cover: true,
            show_album: true,
            show_plays: false,
            sortable: false,
            sort: TrackSort::Default,
            dir: SortDir::Asc,
        }
    }
}

pub type TrackItemCallback<'a, M> = Box<dyn Fn(usize, &Item) -> M + 'a>;
pub type TrackLikeCallback<'a, M> = Box<dyn Fn(usize, &Item) -> Option<M> + 'a>;

/// Message builders for every interactive control in a [`track_table`].
pub struct TrackRowCallbacks<'a, M> {
    pub on_play: TrackItemCallback<'a, M>,
    pub on_toggle_like: TrackLikeCallback<'a, M>,
    pub on_artist: Box<dyn Fn(&BrowseTarget) -> M + 'a>,
    pub on_album: Box<dyn Fn(&BrowseTarget) -> M + 'a>,
    pub on_menu: TrackItemCallback<'a, M>,
    pub on_sort: Box<dyn Fn(TrackSort) -> M + 'a>,
}

impl<'a, M> TrackRowCallbacks<'a, M> {
    /// Creates a new [`TrackRowCallbacks`] bundle from closure arguments.
    pub fn new(
        on_play: impl Fn(usize, &Item) -> M + 'a,
        on_toggle_like: impl Fn(usize, &Item) -> Option<M> + 'a,
        on_artist: impl Fn(&BrowseTarget) -> M + 'a,
        on_album: impl Fn(&BrowseTarget) -> M + 'a,
        on_menu: impl Fn(usize, &Item) -> M + 'a,
        on_sort: impl Fn(TrackSort) -> M + 'a,
    ) -> Self {
        Self {
            on_play: Box::new(on_play),
            on_toggle_like: Box::new(on_toggle_like),
            on_artist: Box::new(on_artist),
            on_album: Box::new(on_album),
            on_menu: Box::new(on_menu),
            on_sort: Box::new(on_sort),
        }
    }
}

// ---------------------------------------------------------------------------
// Public Widget Constructors
// ---------------------------------------------------------------------------

/// Renders a single fixed-height (`54px`) interactive track row with zero-jitter
/// hover play/pause swap, download indicators, inline artist/album navigation,
/// like toggle, tabular duration, and context menu trigger (button + right-click).
#[allow(clippy::too_many_arguments)]
pub fn track_row<'a, M: Clone + 'a>(
    item: &'a Item,
    opts: TrackRowOptions,
    images: &'a ImageCache,
    palette: Palette,
    on_play: M,
    on_toggle_like: Option<M>,
    on_artist: impl Fn(&BrowseTarget) -> M + 'a,
    on_album: impl Fn(&BrowseTarget) -> M + 'a,
    on_menu: M,
) -> Element<'a, M> {
    build_track_row(
        item,
        opts,
        images,
        palette,
        on_play,
        on_toggle_like,
        &on_artist,
        &on_album,
        on_menu,
    )
}

/// Renders the sortable column header bar matching the exact column geometry of [`track_row`].
pub fn track_table_header<'a, M: Clone + 'a>(
    config: TrackTableConfig,
    palette: Palette,
    on_sort: impl Fn(TrackSort) -> M + 'a,
) -> Element<'a, M> {
    build_table_header(config, palette, &on_sort)
}

/// Renders a unified track table with aligned column headers followed by all visible track rows.
///
/// When `indices` is `Some(slice)`, rows are rendered in that exact index order
/// (for views that pre-filter via [`sort_track_indices`]). When `indices` is `None`,
/// indices are sorted automatically according to `config.sort` and `config.dir`.
pub fn track_table<'a, M: Clone + 'a>(
    items: &'a [Item],
    indices: Option<&[usize]>,
    config: TrackTableConfig,
    images: &'a ImageCache,
    palette: Palette,
    row_state: impl Fn(usize, &Item) -> TrackRowState + 'a,
    callbacks: TrackRowCallbacks<'a, M>,
) -> Element<'a, M> {
    let owned_indices: Vec<usize>;
    let visible: &[usize] = match indices {
        Some(slice) => slice,
        None => {
            owned_indices = sort_track_indices(items, config.sort, config.dir, "");
            &owned_indices
        }
    };

    let mut rows = Column::with_capacity(visible.len() + 2)
        .width(Length::Fill)
        .spacing(2.0);

    rows = rows.push(build_table_header(config, palette, &*callbacks.on_sort));
    rows = rows.push(Space::new().height(Length::Fixed(2.0)));

    for &orig_idx in visible {
        let Some(item) = items.get(orig_idx) else {
            continue;
        };

        let state = row_state(orig_idx, item);
        let track_num = config.numbered.then_some(orig_idx + 1);
        let opts = state.into_options(track_num, config);

        let play_msg = (callbacks.on_play)(orig_idx, item);
        let like_msg = (callbacks.on_toggle_like)(orig_idx, item);
        let menu_msg = (callbacks.on_menu)(orig_idx, item);

        rows = rows.push(build_track_row(
            item,
            opts,
            images,
            palette,
            play_msg,
            like_msg,
            &*callbacks.on_artist,
            &*callbacks.on_album,
            menu_msg,
        ));
    }

    rows.into()
}

// ---------------------------------------------------------------------------
// Internal Header & Row Builders
// ---------------------------------------------------------------------------

fn build_table_header<'a, M: Clone + 'a>(
    config: TrackTableConfig,
    palette: Palette,
    on_sort: &dyn Fn(TrackSort) -> M,
) -> Element<'a, M> {
    let mut header_row = Row::new()
        .padding(Padding::from([0.0, ROW_PAD_X]))
        .spacing(COL_GAP)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fixed(TRACK_HEADER_HEIGHT));

    // 1. Optional '#' index column
    if config.numbered {
        let show_chevron =
            config.sortable && config.sort == TrackSort::Default && config.dir == SortDir::Desc;
        let index_cell: Element<'a, M> = if config.sortable {
            let mut inner = Row::new().spacing(2.0).align_y(Vertical::Center);
            inner = inner.push(
                text("#")
                    .size(11.5)
                    .font(HEADER_FONT)
                    .wrapping(text::Wrapping::None),
            );
            if show_chevron {
                inner = inner.push(icons::chevron_down(11.0, palette.accent));
            }
            let btn = button(inner)
                .padding(Padding::from([2.0, 4.0]))
                .style(header_sort_button_style(palette, show_chevron))
                .on_press(on_sort(TrackSort::Default));
            container(btn)
                .width(Length::Fixed(COL_INDEX_W))
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .into()
        } else {
            container(header_label("#", palette.ink3))
                .width(Length::Fixed(COL_INDEX_W))
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .into()
        };
        header_row = header_row.push(index_cell);
    }

    // 2. Title (and Artist sort trigger when sortable)
    let title_cell: Element<'a, M> = if config.sortable {
        let title_btn = sort_header_button(
            "Title",
            TrackSort::Title,
            config.sort,
            config.dir,
            palette,
            on_sort,
        );
        let artist_btn = sort_header_button(
            "Artist",
            TrackSort::Artist,
            config.sort,
            config.dir,
            palette,
            on_sort,
        );
        let sep = text("·")
            .size(11.5)
            .color(palette.ink3.scale_alpha(0.55))
            .wrapping(text::Wrapping::None);

        let group = Row::new()
            .spacing(4.0)
            .align_y(Vertical::Center)
            .push(title_btn)
            .push(sep)
            .push(artist_btn);

        container(group)
            .width(Length::FillPortion(COL_TITLE_PORTION))
            .align_x(Horizontal::Left)
            .align_y(Vertical::Center)
            .clip(true)
            .into()
    } else {
        container(header_label("Title", palette.ink3))
            .width(Length::FillPortion(COL_TITLE_PORTION))
            .align_x(Horizontal::Left)
            .align_y(Vertical::Center)
            .clip(true)
            .into()
    };
    header_row = header_row.push(title_cell);

    // 3. Optional Album column
    if config.show_album {
        let album_cell: Element<'a, M> = if config.sortable {
            let btn = sort_header_button(
                "Album",
                TrackSort::Album,
                config.sort,
                config.dir,
                palette,
                on_sort,
            );
            container(btn)
                .width(Length::FillPortion(COL_ALBUM_PORTION))
                .align_x(Horizontal::Left)
                .align_y(Vertical::Center)
                .clip(true)
                .into()
        } else {
            container(header_label("Album", palette.ink3))
                .width(Length::FillPortion(COL_ALBUM_PORTION))
                .align_x(Horizontal::Left)
                .align_y(Vertical::Center)
                .clip(true)
                .into()
        };
        header_row = header_row.push(album_cell);
    }

    // 4. Optional Plays column
    if config.show_plays {
        let plays_cell = container(header_label("Plays", palette.ink3))
            .width(Length::Fixed(COL_PLAYS_W))
            .align_x(Horizontal::Right)
            .align_y(Vertical::Center)
            .clip(true);
        header_row = header_row.push(plays_cell);
    }

    // 5. Reserved Like action column
    header_row = header_row.push(
        Space::new()
            .width(Length::Fixed(COL_LIKE_W))
            .height(Length::Fixed(1.0)),
    );

    // 6. Length / Duration column
    let duration_cell: Element<'a, M> = if config.sortable {
        let btn = sort_header_button(
            "Length",
            TrackSort::Duration,
            config.sort,
            config.dir,
            palette,
            on_sort,
        );
        container(btn)
            .width(Length::Fixed(COL_DURATION_W))
            .align_x(Horizontal::Right)
            .align_y(Vertical::Center)
            .clip(true)
            .into()
    } else {
        container(header_label("Length", palette.ink3))
            .width(Length::Fixed(COL_DURATION_W))
            .align_x(Horizontal::Right)
            .align_y(Vertical::Center)
            .clip(true)
            .into()
    };
    header_row = header_row.push(duration_cell);

    // 7. Reserved context menu column
    header_row = header_row.push(
        Space::new()
            .width(Length::Fixed(COL_MENU_W))
            .height(Length::Fixed(1.0)),
    );

    let divider = rule::horizontal(1.0).style(move |_theme: &Theme| rule::Style {
        color: palette.border,
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    });

    Column::new()
        .width(Length::Fill)
        .push(header_row)
        .push(divider)
        .into()
}

fn header_label<'a>(label: &'a str, color: Color) -> text::Text<'a, Theme, iced::Renderer> {
    text(label)
        .size(11.5)
        .font(HEADER_FONT)
        .color(color)
        .wrapping(text::Wrapping::None)
}

fn sort_header_button<'a, M: Clone + 'a>(
    label: &'a str,
    column: TrackSort,
    active_sort: TrackSort,
    active_dir: SortDir,
    palette: Palette,
    on_sort: &dyn Fn(TrackSort) -> M,
) -> Element<'a, M> {
    let is_active = active_sort == column;

    let mut content = Row::new().spacing(3.0).align_y(Vertical::Center);
    content = content.push(
        text(label)
            .size(11.5)
            .font(HEADER_FONT)
            .wrapping(text::Wrapping::None),
    );

    if is_active {
        let chevron = match active_dir {
            SortDir::Asc => icons::chevron_up(12.0, palette.accent),
            SortDir::Desc => icons::chevron_down(12.0, palette.accent),
        };
        content = content.push(chevron);
    }

    button(content)
        .padding(Padding::from([2.0, 4.0]))
        .style(header_sort_button_style(palette, is_active))
        .on_press(on_sort(column))
        .into()
}

#[allow(clippy::too_many_arguments)]
fn build_track_row<'a, M: Clone + 'a>(
    item: &'a Item,
    opts: TrackRowOptions,
    images: &'a ImageCache,
    palette: Palette,
    on_play: M,
    on_toggle_like: Option<M>,
    on_artist: &dyn Fn(&BrowseTarget) -> M,
    on_album: &dyn Fn(&BrowseTarget) -> M,
    on_menu: M,
) -> Element<'a, M> {
    let rest = build_row_content(
        item,
        opts,
        images,
        palette,
        on_toggle_like.clone(),
        on_artist,
        on_album,
        on_menu.clone(),
        false,
    );
    let hovered = build_row_content(
        item,
        opts,
        images,
        palette,
        on_toggle_like,
        on_artist,
        on_album,
        on_menu.clone(),
        true,
    );

    Element::new(TrackRowFrame {
        rest,
        hovered,
        height: TRACK_ROW_HEIGHT,
        palette,
        is_current: opts.is_current,
        is_selected: opts.is_selected,
        unavailable: item.unavailable,
        on_play: (!item.unavailable).then_some(on_play),
        on_menu: Some(on_menu),
    })
}

#[allow(clippy::too_many_arguments)]
fn build_row_content<'a, M: Clone + 'a>(
    item: &'a Item,
    opts: TrackRowOptions,
    images: &'a ImageCache,
    palette: Palette,
    on_toggle_like: Option<M>,
    on_artist: &dyn Fn(&BrowseTarget) -> M,
    on_album: &dyn Fn(&BrowseTarget) -> M,
    on_menu: M,
    is_hovered: bool,
) -> Element<'a, M> {
    let mut row = Row::new()
        .padding(Padding::from([0.0, ROW_PAD_X]))
        .spacing(COL_GAP)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fixed(TRACK_ROW_HEIGHT));

    // 1. Optional '#' index / playing_bars / hover play-pause slot
    if let Some(track_num) = opts.index {
        let leading: Element<'a, M> = if is_hovered && !item.unavailable {
            if opts.is_current && opts.is_playing {
                icons::pause(14.0, palette.accent).into()
            } else {
                let color = if opts.is_current {
                    palette.accent
                } else {
                    palette.ink
                };
                icons::play_optical(14.0, color)
            }
        } else if opts.is_current {
            let bars: Element<'a, M> =
                playing_bars(opts.phase, opts.is_playing, palette.accent, 14.0);
            bars
        } else {
            let num_color = if item.unavailable {
                palette.ink3.scale_alpha(0.45)
            } else {
                palette.ink3
            };
            text(track_num.to_string())
                .size(12.5)
                .font(Font::MONOSPACE)
                .color(num_color)
                .wrapping(text::Wrapping::None)
                .into()
        };

        row = row.push(
            container(leading)
                .width(Length::Fixed(COL_INDEX_W))
                .height(Length::Fixed(COL_INDEX_W))
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center),
        );
    }

    // 2. Title column (optional 40x40 rounded cover + title/badges + clickable artist links)
    let mut title_col = Row::new()
        .spacing(12.0)
        .align_y(Vertical::Center)
        .width(Length::FillPortion(COL_TITLE_PORTION))
        .height(Length::Fill)
        .clip(true);

    if opts.show_cover {
        title_col = title_col.push(build_cover_slot(item, opts, images, palette, is_hovered));
    }

    title_col = title_col.push(build_title_and_artists(item, opts, palette, on_artist));
    row = row.push(title_col);

    // 3. Optional clickable Album column
    if opts.show_album {
        row = row.push(build_album_cell(item, palette, on_album));
    }

    // 4. Optional Plays column
    if opts.show_plays {
        let plays_color = if item.unavailable {
            palette.ink3.scale_alpha(0.45)
        } else {
            palette.ink3
        };
        let plays_text = text(item.plays.as_deref().unwrap_or(""))
            .size(12.5)
            .color(plays_color)
            .wrapping(text::Wrapping::None);
        row = row.push(
            container(plays_text)
                .width(Length::Fixed(COL_PLAYS_W))
                .align_x(Horizontal::Right)
                .align_y(Vertical::Center)
                .clip(true),
        );
    }

    // 5. Like toggle column (fixed width reserved even when hidden at rest)
    row = row.push(build_like_cell(
        item,
        opts,
        palette,
        on_toggle_like,
        is_hovered,
    ));

    // 6. Tabular Duration column
    let dur_color = if item.unavailable {
        palette.ink3.scale_alpha(0.45)
    } else {
        palette.ink3
    };
    let dur_text = text(item.duration.as_deref().unwrap_or(""))
        .size(12.0)
        .font(Font::MONOSPACE)
        .color(dur_color)
        .wrapping(text::Wrapping::None);
    row = row.push(
        container(dur_text)
            .width(Length::Fixed(COL_DURATION_W))
            .align_x(Horizontal::Right)
            .align_y(Vertical::Center)
            .clip(true),
    );

    // 7. Context menu ('...') button
    let menu_icon_color = if is_hovered {
        palette.ink2
    } else {
        palette.ink3.scale_alpha(0.42)
    };
    let menu_btn = button(
        container(icons::more(15.0, menu_icon_color))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center),
    )
    .width(Length::Fixed(ACTION_BTN_SIZE))
    .height(Length::Fixed(ACTION_BTN_SIZE))
    .padding(Padding::ZERO)
    .style(row_icon_button_style(palette, false))
    .on_press(on_menu);

    row = row.push(
        container(menu_btn)
            .width(Length::Fixed(COL_MENU_W))
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center),
    );

    row.into()
}

fn build_cover_slot<'a, M: 'a>(
    item: &'a Item,
    opts: TrackRowOptions,
    images: &'a ImageCache,
    palette: Palette,
    is_hovered: bool,
) -> Element<'a, M> {
    let thumb_url = best_thumbnail(&item.thumbs, 120);
    let base_cover: Element<'a, M> =
        cover(thumb_url, COVER_SIZE, COVER_RADIUS, false, images, palette);

    if item.unavailable {
        let veil = container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fixed(COVER_SIZE))
            .height(Length::Fixed(COVER_SIZE))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.ground.scale_alpha(0.50))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: COVER_RADIUS.into(),
                },
                ..container::Style::default()
            });
        return Stack::new()
            .width(Length::Fixed(COVER_SIZE))
            .height(Length::Fixed(COVER_SIZE))
            .push(base_cover)
            .push(veil)
            .into();
    }

    // When the row is unnumbered, the cover hosts the hover play/pause overlay
    // and resting playing_bars indicator so there is still immediate feedback.
    if opts.index.is_none() {
        if is_hovered {
            let overlay_icon: Element<'a, M> = if opts.is_current && opts.is_playing {
                icons::pause(16.0, Color::WHITE).into()
            } else {
                icons::play_optical(16.0, Color::WHITE)
            };
            let scrim = cover_scrim(overlay_icon, 0.56);
            return Stack::new()
                .width(Length::Fixed(COVER_SIZE))
                .height(Length::Fixed(COVER_SIZE))
                .push(base_cover)
                .push(scrim)
                .into();
        }
        if opts.is_current {
            let bars: Element<'a, M> =
                playing_bars(opts.phase, opts.is_playing, palette.accent, 14.0);
            let scrim = cover_scrim(bars, 0.50);
            return Stack::new()
                .width(Length::Fixed(COVER_SIZE))
                .height(Length::Fixed(COVER_SIZE))
                .push(base_cover)
                .push(scrim)
                .into();
        }
    }

    base_cover
}

fn cover_scrim<'a, M: 'a>(content: Element<'a, M>, alpha: f32) -> Element<'a, M> {
    container(content)
        .width(Length::Fixed(COVER_SIZE))
        .height(Length::Fixed(COVER_SIZE))
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, alpha))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: COVER_RADIUS.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn build_title_and_artists<'a, M: Clone + 'a>(
    item: &'a Item,
    opts: TrackRowOptions,
    palette: Palette,
    on_artist: &dyn Fn(&BrowseTarget) -> M,
) -> Element<'a, M> {
    let title_color = if item.unavailable {
        palette.ink3.scale_alpha(0.55)
    } else if opts.is_current {
        palette.accent
    } else {
        palette.ink
    };
    let title_font = if opts.is_current {
        TITLE_CURRENT_FONT
    } else {
        TITLE_FONT
    };

    let has_artists = !item.artists.is_empty();

    // Line 1: Track title (+ trailing download progress pill, and inline E/downloaded
    // badges when no artist subtitle line is rendered so single-line titles stay centered).
    let mut title_line = Row::new()
        .spacing(6.0)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .clip(true);

    let title_text = text(&item.title)
        .size(14.0)
        .font(title_font)
        .color(title_color)
        .wrapping(text::Wrapping::None);

    title_line = title_line.push(
        container(title_text)
            .width(Length::Fill)
            .align_y(Vertical::Center)
            .clip(true),
    );

    if !has_artists {
        if item.explicit {
            title_line = title_line.push(explicit_badge(palette, item.unavailable));
        }
        if opts.is_downloaded && !opts.is_downloading {
            title_line = title_line.push(downloaded_badge(palette, item.unavailable));
        }
    }

    if opts.is_downloading {
        title_line = title_line.push(downloading_pill(palette, opts.download_progress));
    }

    let mut stack_col = Column::new()
        .spacing(2.0)
        .width(Length::Fill)
        .clip(true)
        .push(title_line);

    // Line 2: Explicit badge + downloaded badge + clickable artist links
    if has_artists {
        let mut sub_line = Row::new()
            .spacing(5.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .clip(true);

        if item.explicit {
            sub_line = sub_line.push(explicit_badge(palette, item.unavailable));
        }

        if opts.is_downloaded && !opts.is_downloading {
            sub_line = sub_line.push(downloaded_badge(palette, item.unavailable));
        }

        let artist_base_color = if item.unavailable {
            palette.ink3.scale_alpha(0.45)
        } else {
            palette.ink2
        };

        let mut artists_row = Row::new().spacing(0.0).align_y(Vertical::Center);
        for (idx, artist) in item.artists.iter().enumerate() {
            if idx > 0 {
                artists_row = artists_row.push(
                    text(", ")
                        .size(12.5)
                        .color(artist_base_color)
                        .wrapping(text::Wrapping::None),
                );
            }

            if !item.unavailable
                && let Some(target) = artist.browse.as_ref()
            {
                let link_btn = button(text(&artist.text).size(12.5).wrapping(text::Wrapping::None))
                    .padding(Padding::ZERO)
                    .style(inline_link_button_style(palette))
                    .on_press(on_artist(target));
                artists_row = artists_row.push(link_btn);
            } else {
                artists_row = artists_row.push(
                    text(&artist.text)
                        .size(12.5)
                        .color(artist_base_color)
                        .wrapping(text::Wrapping::None),
                );
            }
        }

        sub_line = sub_line.push(
            container(artists_row)
                .width(Length::Fill)
                .align_y(Vertical::Center)
                .clip(true),
        );

        stack_col = stack_col.push(sub_line);
    }

    container(stack_col)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Vertical::Center)
        .clip(true)
        .into()
}

fn explicit_badge<'a, M: 'a>(palette: Palette, unavailable: bool) -> Element<'a, M> {
    let bg_alpha = if palette.dark { 0.13 } else { 0.10 };
    let text_color = if unavailable {
        palette.ink3.scale_alpha(0.45)
    } else {
        palette.ink2
    };
    let bg = palette.ink.scale_alpha(if unavailable {
        bg_alpha * 0.5
    } else {
        bg_alpha
    });

    container(
        text("E")
            .size(9.5)
            .font(BADGE_FONT)
            .color(text_color)
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([1.0, 4.0]))
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 3.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn downloaded_badge<'a, M: 'a>(palette: Palette, unavailable: bool) -> Element<'a, M> {
    let color = if unavailable {
        palette.success.scale_alpha(0.45)
    } else {
        palette.success
    };
    container(icons::circle_arrow_down(12.5, color))
        .align_y(Vertical::Center)
        .into()
}

fn downloading_pill<'a, M: 'a>(palette: Palette, progress: Option<u8>) -> Element<'a, M> {
    let label = match progress {
        Some(pct) => format!("{}%", pct.min(100)),
        None => "...".to_string(),
    };
    let fill = palette
        .accent
        .scale_alpha(if palette.dark { 0.16 } else { 0.13 });
    let rim = palette.accent.scale_alpha(0.36);

    container(
        text(label)
            .size(10.0)
            .font(TITLE_CURRENT_FONT)
            .color(palette.accent)
            .wrapping(text::Wrapping::None),
    )
    .padding(Padding::from([1.0, 6.0]))
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(fill)),
        border: Border {
            color: rim,
            width: 1.0,
            radius: 999.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn build_album_cell<'a, M: Clone + 'a>(
    item: &'a Item,
    palette: Palette,
    on_album: &dyn Fn(&BrowseTarget) -> M,
) -> Element<'a, M> {
    let content: Element<'a, M> = match item.album.as_ref() {
        Some(album) if !album.text.is_empty() => {
            if !item.unavailable
                && let Some(target) = album.browse.as_ref()
            {
                button(text(&album.text).size(13.0).wrapping(text::Wrapping::None))
                    .padding(Padding::ZERO)
                    .style(inline_link_button_style(palette))
                    .on_press(on_album(target))
                    .into()
            } else {
                let color = if item.unavailable {
                    palette.ink3.scale_alpha(0.45)
                } else {
                    palette.ink2
                };
                text(&album.text)
                    .size(13.0)
                    .color(color)
                    .wrapping(text::Wrapping::None)
                    .into()
            }
        }
        _ => Space::new()
            .width(Length::Shrink)
            .height(Length::Fixed(1.0))
            .into(),
    };

    container(content)
        .width(Length::FillPortion(COL_ALBUM_PORTION))
        .height(Length::Fill)
        .align_x(Horizontal::Left)
        .align_y(Vertical::Center)
        .clip(true)
        .into()
}

fn build_like_cell<'a, M: Clone + 'a>(
    item: &'a Item,
    opts: TrackRowOptions,
    palette: Palette,
    on_toggle_like: Option<M>,
    is_hovered: bool,
) -> Element<'a, M> {
    let inner: Element<'a, M> = if opts.is_liked {
        let color = if item.unavailable {
            palette.accent.scale_alpha(0.45)
        } else {
            palette.accent
        };
        let glyph = container(icons::heart(15.0, color))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center);

        if !item.unavailable
            && let Some(msg) = on_toggle_like
        {
            button(glyph)
                .width(Length::Fixed(ACTION_BTN_SIZE))
                .height(Length::Fixed(ACTION_BTN_SIZE))
                .padding(Padding::ZERO)
                .style(row_icon_button_style(palette, true))
                .on_press(msg)
                .into()
        } else {
            container(glyph)
                .width(Length::Fixed(ACTION_BTN_SIZE))
                .height(Length::Fixed(ACTION_BTN_SIZE))
                .into()
        }
    } else if is_hovered
        && !item.unavailable
        && let Some(msg) = on_toggle_like
    {
        let glyph = container(icons::heart(15.0, palette.ink2))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center);

        button(glyph)
            .width(Length::Fixed(ACTION_BTN_SIZE))
            .height(Length::Fixed(ACTION_BTN_SIZE))
            .padding(Padding::ZERO)
            .style(row_icon_button_style(palette, false))
            .on_press(msg)
            .into()
    } else {
        Space::new()
            .width(Length::Fixed(ACTION_BTN_SIZE))
            .height(Length::Fixed(ACTION_BTN_SIZE))
            .into()
    };

    container(inner)
        .width(Length::Fixed(COL_LIKE_W))
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .into()
}

// ---------------------------------------------------------------------------
// Custom Zero-Jitter Interactive Row Frame
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
struct TrackRowFrameState {
    is_hovered: bool,
    is_pressed: bool,
}

/// Interactive row surface that detects full-row hover without external state,
/// cleanly swaps resting vs. hovered visual layers with zero overlap or layout
/// shift, forwards clicks on nested links/buttons without triggering row play,
/// plays on row click (unless unavailable), and triggers context menu on
/// right-click.
struct TrackRowFrame<'a, M> {
    rest: Element<'a, M>,
    hovered: Element<'a, M>,
    height: f32,
    palette: Palette,
    is_current: bool,
    is_selected: bool,
    unavailable: bool,
    on_play: Option<M>,
    on_menu: Option<M>,
}

impl<'a, M> Widget<M, Theme, iced::Renderer> for TrackRowFrame<'a, M>
where
    M: Clone + 'a,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<TrackRowFrameState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(TrackRowFrameState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.rest), Tree::new(&self.hovered)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.rest, &self.hovered]);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(self.height))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let row_limits = limits
            .width(Length::Fill)
            .height(Length::Fixed(self.height));
        let rest_node =
            self.rest
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, &row_limits);
        let hovered_node =
            self.hovered
                .as_widget_mut()
                .layout(&mut tree.children[1], renderer, &row_limits);
        let size = row_limits.resolve(Length::Fill, Length::Fixed(self.height), rest_node.size());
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
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let is_hovered = cursor.is_over(bounds);

        let (was_hovered, was_pressed) = {
            let state = tree.state.downcast_mut::<TrackRowFrameState>();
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
                let state = tree.state.downcast_mut::<TrackRowFrameState>();
                state.is_pressed = false;
                shell.request_redraw();
            }
            return;
        }

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. }) => {
                if !self.unavailable && self.on_play.is_some() && is_hovered {
                    let state = tree.state.downcast_mut::<TrackRowFrameState>();
                    state.is_pressed = true;
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. }) => {
                let state = tree.state.downcast_mut::<TrackRowFrameState>();
                if state.is_pressed {
                    state.is_pressed = false;
                    shell.request_redraw();
                    if is_hovered
                        && !self.unavailable
                        && let Some(msg) = self.on_play.as_ref()
                    {
                        shell.publish(msg.clone());
                    }
                    shell.capture_event();
                }
            }
            Event::Touch(touch::Event::FingerLost { .. }) => {
                let state = tree.state.downcast_mut::<TrackRowFrameState>();
                if state.is_pressed {
                    state.is_pressed = false;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                if is_hovered && let Some(msg) = self.on_menu.as_ref() {
                    shell.publish(msg.clone());
                    shell.capture_event();
                }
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
        } else if is_hovered && !self.unavailable && self.on_play.is_some() {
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
        let state = tree.state.downcast_ref::<TrackRowFrameState>();
        let is_hovered = cursor.is_over(bounds);
        let is_pressed = state.is_pressed && !self.unavailable && self.on_play.is_some();

        let (bg, border_color) = row_surface_colors(
            self.palette,
            self.is_current,
            self.is_selected,
            self.unavailable,
            is_hovered,
            is_pressed,
        );

        if bg.a > 0.0 || border_color.a > 0.0 {
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border {
                        color: border_color,
                        width: if border_color.a > 0.0 { 1.0 } else { 0.0 },
                        radius: ROW_RADIUS.into(),
                    },
                    shadow: Shadow::default(),
                    ..Quad::default()
                },
                Background::Color(bg),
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
    ) -> Option<overlay::Element<'b, M, Theme, iced::Renderer>> {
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
// Palette-Aware Component Styles
// ---------------------------------------------------------------------------

fn row_surface_colors(
    palette: Palette,
    is_current: bool,
    is_selected: bool,
    unavailable: bool,
    is_hovered: bool,
    is_pressed: bool,
) -> (Color, Color) {
    if unavailable {
        let bg = if is_selected {
            palette.accent.scale_alpha(0.08)
        } else if is_hovered {
            palette
                .ink
                .scale_alpha(if palette.dark { 0.025 } else { 0.02 })
        } else {
            Color::TRANSPARENT
        };
        let border = if is_selected {
            palette.accent.scale_alpha(0.25)
        } else {
            Color::TRANSPARENT
        };
        return (bg, border);
    }

    if is_pressed {
        let bg = if is_selected || is_current {
            palette
                .accent
                .scale_alpha(if palette.dark { 0.22 } else { 0.18 })
        } else {
            palette
                .ink
                .scale_alpha(if palette.dark { 0.11 } else { 0.09 })
        };
        let border = if is_selected {
            palette.accent.scale_alpha(0.45)
        } else {
            Color::TRANSPARENT
        };
        return (bg, border);
    }

    if is_hovered {
        if is_selected {
            return (
                palette
                    .accent
                    .scale_alpha(if palette.dark { 0.18 } else { 0.14 }),
                palette.accent.scale_alpha(0.42),
            );
        }
        if is_current {
            return (
                palette
                    .accent
                    .scale_alpha(if palette.dark { 0.13 } else { 0.10 }),
                Color::TRANSPARENT,
            );
        }
        return (
            palette
                .ink
                .scale_alpha(if palette.dark { 0.065 } else { 0.05 }),
            Color::TRANSPARENT,
        );
    }

    if is_selected {
        (
            palette
                .accent
                .scale_alpha(if palette.dark { 0.14 } else { 0.11 }),
            palette.accent.scale_alpha(0.35),
        )
    } else if is_current {
        (
            palette
                .accent
                .scale_alpha(if palette.dark { 0.075 } else { 0.06 }),
            Color::TRANSPARENT,
        )
    } else {
        (Color::TRANSPARENT, Color::TRANSPARENT)
    }
}

fn inline_link_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 4.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink2,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: None,
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: None,
                text_color: p.accent,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: p.ink3.scale_alpha(0.50),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn row_icon_button_style(
    p: Palette,
    active_accent: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_alpha = if p.dark { 0.11 } else { 0.08 };
    let press_alpha = if p.dark { 0.18 } else { 0.14 };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        if active_accent {
            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(p.accent.scale_alpha(if p.dark {
                        0.14
                    } else {
                        0.12
                    }))),
                    text_color: p.accent,
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(p.accent.scale_alpha(if p.dark {
                        0.24
                    } else {
                        0.20
                    }))),
                    text_color: p.accent_hover,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(p.accent.scale_alpha(if p.dark {
                        0.30
                    } else {
                        0.25
                    }))),
                    text_color: p.accent,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: None,
                    text_color: p.accent.scale_alpha(0.40),
                    border,
                    ..button::Style::default()
                },
            }
        } else {
            match status {
                button::Status::Active => button::Style {
                    background: None,
                    text_color: p.ink2,
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(hover_alpha))),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(press_alpha))),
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
}

fn header_sort_button_style(
    p: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_alpha = if p.dark { 0.08 } else { 0.06 };
    let press_alpha = if p.dark { 0.14 } else { 0.10 };

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 6.0.into(),
        };
        let rest_text = if active { p.accent } else { p.ink3 };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: rest_text,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(hover_alpha))),
                text_color: if active { p.accent_hover } else { p.ink },
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.ink.scale_alpha(press_alpha))),
                text_color: if active { p.accent } else { p.ink },
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: p.ink3.scale_alpha(0.50),
                border,
                ..button::Style::default()
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use ytmusic_core::{ItemKind, Link};

    fn make_track(
        key: &str,
        title: &str,
        artists: &[&str],
        album: Option<&str>,
        duration: Option<&str>,
    ) -> Item {
        Item {
            key: key.to_string(),
            kind: ItemKind::Song,
            title: title.to_string(),
            artists: artists
                .iter()
                .map(|name| Link {
                    text: (*name).to_string(),
                    browse: None,
                })
                .collect(),
            album: album.map(|name| Link {
                text: name.to_string(),
                browse: None,
            }),
            details: Vec::new(),
            thumbs: Vec::new(),
            duration: duration.map(ToString::to_string),
            plays: None,
            explicit: false,
            unavailable: false,
            video_id: Some(key.to_string()),
            playlist_id: None,
            set_video_id: None,
            play: None,
            shuffle: None,
            radio: None,
            browse: None,
            like_status: None,
            in_library: None,
            library_tokens: None,
        }
    }

    fn sample_tracks() -> Vec<Item> {
        vec![
            make_track("t0", "Zebra", &["Beta Band"], Some("Mirage"), Some("4:10")),
            make_track(
                "t1",
                "Café Del Mar",
                &["Álvaro Soler"],
                Some("Été"),
                Some("3:05"),
            ),
            make_track(
                "t2",
                "Alpha",
                &["Daft Punk", "Pharrell Williams"],
                None,
                Some("12:00"),
            ),
            make_track("t3", "ambient", &[], Some("Aurora"), None),
        ]
    }

    #[test]
    fn sort_default_preserves_and_reverses_order() {
        let items = sample_tracks();
        assert_eq!(
            sort_track_indices(&items, TrackSort::Default, SortDir::Asc, ""),
            vec![0, 1, 2, 3]
        );
        assert_eq!(
            sort_track_indices(&items, TrackSort::Default, SortDir::Desc, ""),
            vec![3, 2, 1, 0]
        );
    }

    #[test]
    fn sort_by_title_artist_album_and_duration() {
        let items = sample_tracks();

        // Title (case- and diacritic-folded): Alpha (2), ambient (3), cafe del mar (1), Zebra (0)
        assert_eq!(
            sort_track_indices(&items, TrackSort::Title, SortDir::Asc, ""),
            vec![2, 3, 1, 0]
        );
        assert_eq!(
            sort_track_indices(&items, TrackSort::Title, SortDir::Desc, ""),
            vec![0, 1, 3, 2]
        );

        // Artist (missing artist sorts last in both directions):
        // Alvaro Soler (1), Beta Band (0), Daft Punk (2), <none> (3)
        assert_eq!(
            sort_track_indices(&items, TrackSort::Artist, SortDir::Asc, ""),
            vec![1, 0, 2, 3]
        );
        assert_eq!(
            sort_track_indices(&items, TrackSort::Artist, SortDir::Desc, ""),
            vec![2, 0, 1, 3]
        );

        // Album (missing album sorts last in both directions):
        // Aurora (3), ete (1), Mirage (0), <none> (2)
        assert_eq!(
            sort_track_indices(&items, TrackSort::Album, SortDir::Asc, ""),
            vec![3, 1, 0, 2]
        );
        assert_eq!(
            sort_track_indices(&items, TrackSort::Album, SortDir::Desc, ""),
            vec![0, 1, 3, 2]
        );

        // Duration (numeric seconds; missing duration sorts last):
        // 3:05 (1), 4:10 (0), 12:00 (2), None (3)
        assert_eq!(
            sort_track_indices(&items, TrackSort::Duration, SortDir::Asc, ""),
            vec![1, 0, 2, 3]
        );
        assert_eq!(
            sort_track_indices(&items, TrackSort::Duration, SortDir::Desc, ""),
            vec![2, 0, 1, 3]
        );
    }

    #[test]
    fn filter_handles_diacritics_fields_and_multi_word_queries() {
        let items = sample_tracks();

        // Diacritic folding on title
        assert_eq!(
            sort_track_indices(&items, TrackSort::Default, SortDir::Asc, "cafe"),
            vec![1]
        );
        // Diacritic folding on artist
        assert_eq!(
            sort_track_indices(&items, TrackSort::Default, SortDir::Asc, "alvaro"),
            vec![1]
        );
        // Diacritic folding on album
        assert_eq!(
            sort_track_indices(&items, TrackSort::Default, SortDir::Asc, "ete"),
            vec![1]
        );
        // Cross-field multi-word query (artist + title)
        assert_eq!(
            sort_track_indices(&items, TrackSort::Default, SortDir::Asc, "pharrell alpha"),
            vec![2]
        );
        // Non-matching query returns empty
        assert!(
            sort_track_indices(&items, TrackSort::Default, SortDir::Asc, "nonexistent").is_empty()
        );
    }

    #[test]
    fn sort_dir_and_next_state_transitions() {
        assert_eq!(SortDir::Asc.toggle(), SortDir::Desc);
        assert_eq!(SortDir::Desc.toggle(), SortDir::Asc);

        assert_eq!(
            TrackSort::next_state(TrackSort::Default, SortDir::Asc, TrackSort::Title),
            (TrackSort::Title, SortDir::Asc)
        );
        assert_eq!(
            TrackSort::next_state(TrackSort::Title, SortDir::Asc, TrackSort::Title),
            (TrackSort::Title, SortDir::Desc)
        );
        assert_eq!(
            TrackSort::next_state(TrackSort::Title, SortDir::Desc, TrackSort::Duration),
            (TrackSort::Duration, SortDir::Asc)
        );
    }
}

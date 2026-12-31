//! Unified track row and sortable track table widgets for `ytmusic-ui`.
//!
//! Shared across collection (album, playlist, podcast), search, library,
//! artist, and offline downloads views so every tracklist has pixel-locked
//! columns, zero-jitter hover transitions, and consistent keyboard/pointer
//! affordances.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::rc::Rc;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{Column, Row, Space, Stack, button, container, rule, text};
use iced::{Background, Border, Color, Element, Length, Padding, Theme};
use ytmusic_core::{
    BrowseTarget, DownloadJobStatus, Item, LikeStatus, Trend, best_thumbnail, fold_search,
    parse_duration_str,
};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::UiState;
use crate::theme::{FONT_BOLD, FONT_SEMIBOLD, Palette};
use crate::widgets::ahead::Hints;
use crate::widgets::clip_text::clip_text;
use crate::widgets::drag::{Drags, draggable, song_id};
use crate::widgets::hover_row::{Frame, hover_row};
use crate::widgets::links::{links, said_below};
use crate::widgets::long_list::long_list;
use crate::widgets::media::cover;
use crate::widgets::playing_bars::playing_bars;
use crate::widgets::tip::tip;
use crate::widgets::waiting::spinner;

// ---------------------------------------------------------------------------
// Shared Column Geometry (Header <-> Row Alignment Contract)
// ---------------------------------------------------------------------------

/// Fixed track row height in logical pixels (invariant across hover states).
pub const TRACK_ROW_HEIGHT: f32 = 56.0;

/// Fixed table header bar height in logical pixels.
pub const TRACK_HEADER_HEIGHT: f32 = 36.0;
const HEAD_LINE: f32 = 1.0;
const TABLE_HEAD_GAP: f32 = 4.0;

const ROW_PADDING: Padding = Padding {
    top: 0.0,
    right: 6.0,
    bottom: 0.0,
    left: 14.0,
};
const ROW_RADIUS: f32 = 11.0;
const COL_GAP: f32 = 14.0;
const END_COL_GAP: f32 = 2.0;

const COL_INDEX_W: f32 = 36.0;
const COL_TITLE_PORTION: u16 = 5;
const COL_ALBUM_PORTION: u16 = 3;
const COL_PLAYS_LEAST_W: f32 = 96.0;
const COL_DURATION_W: f32 = 52.0;
const ACTION_BTN_SIZE: f32 = 36.0;

/// Of the line with the artists, also when only a mark is on it.
const ARTISTS_HEIGHT: f32 = 20.0;
const COVER_SIZE: f32 = 44.0;
const COVER_RADIUS: f32 = 7.0;

/// Narrower tables leave out the album, and then the plays.
const ALBUM_FROM_W: f32 = 700.0;
const PLAYS_FROM_W: f32 = 440.0;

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
    /// The first click sorts by a column, the second turns the order around and
    /// the third goes back to the order of the list.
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
            match current_dir {
                SortDir::Asc => (current, SortDir::Desc),
                SortDir::Desc => (Self::Default, SortDir::Asc),
            }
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

pub fn item_matches_filter(item: &Item, folded_query: &str) -> bool {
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

/// How a row looks: its place, its columns and what is going on with its song.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackRowOptions {
    /// The number in the first column.
    pub index: usize,
    pub columns: TrackTableConfig,
    pub now: TrackRowState,
}

/// Whether a song is on this computer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kept {
    #[default]
    No,
    Yes,
    OnItsWay,
    Failed,
}

/// What is going on with the song of a row.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TrackRowState {
    pub is_current: bool,
    pub is_playing: bool,
    pub kept: Kept,
    pub is_liked: bool,
    pub is_selected: bool,
    /// They are what the whole list is by.
    pub hides_artists: bool,
}

impl TrackRowState {
    pub fn of(state: &UiState, item: &Item) -> Self {
        let listed = item.like_status.unwrap_or(LikeStatus::Unknown);
        let is_selected = state.selection.has(item);
        let Some(id) = song_id(item) else {
            return Self {
                is_liked: listed == LikeStatus::Like,
                is_selected,
                ..Self::default()
            };
        };
        let is_current = state.is_track_current(id);
        let job = state.downloads.jobs.iter().find(|job| job.video_id == id);
        let kept = match job.map(|job| job.status) {
            _ if state.is_track_downloaded(id) => Kept::Yes,
            Some(DownloadJobStatus::Failed) => Kept::Failed,
            Some(DownloadJobStatus::Queued | DownloadJobStatus::Downloading) => Kept::OnItsWay,
            _ => Kept::No,
        };
        Self {
            is_current,
            is_playing: is_current && state.is_playing(),
            kept,
            is_liked: state.effective_like(id, listed) == LikeStatus::Like,
            is_selected,
            hides_artists: false,
        }
    }
}

/// Column layout and sort configuration shared between [`track_table_header`] and [`track_table`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackTableConfig {
    /// Albums leave it out.
    pub show_cover: bool,
    pub show_album: bool,
    pub show_plays: bool,
    pub show_time: bool,
    pub plays_width: f32,
    pub sortable: bool,
    pub sort: TrackSort,
    pub dir: SortDir,
}

impl Default for TrackTableConfig {
    fn default() -> Self {
        Self {
            show_cover: true,
            show_album: true,
            show_plays: false,
            show_time: true,
            plays_width: COL_PLAYS_LEAST_W,
            sortable: false,
            sort: TrackSort::Default,
            dir: SortDir::Asc,
        }
    }
}

impl TrackTableConfig {
    /// The columns that these songs fill, and that a table this wide has space for.
    pub fn fitting<'i>(items: impl Iterator<Item = &'i Item> + Clone, width: f32) -> Self {
        let filled = |text: Option<&str>| text.is_some_and(|text| !text.trim().is_empty());
        let any = |has: fn(&Item) -> Option<&str>| items.clone().any(|item| filled(has(item)));
        let show_album = width > ALBUM_FROM_W
            && any(|item| item.album.as_ref().map(|album| album.text.as_str()));
        let show_plays = width > PLAYS_FROM_W && any(|item| item.plays.as_deref());
        let columns = Self {
            show_album,
            show_plays,
            show_time: any(|item| item.duration.as_deref()),
            ..Self::default()
        };

        // The rest is shared 5 to 3 to 1 by the title, the album and the plays
        let mut parts = f32::from(COL_TITLE_PORTION) + 1.0;
        let mut taken = ROW_PADDING.x() + COL_INDEX_W + columns.end_width() + COL_GAP * 3.0;
        if show_album {
            parts += f32::from(COL_ALBUM_PORTION);
            taken += COL_GAP;
        }
        let share = if width > ALBUM_FROM_W {
            (width - taken) / parts
        } else {
            0.0
        };
        Self {
            plays_width: share.max(COL_PLAYS_LEAST_W),
            ..columns
        }
    }

    /// The like button, the length and the menu button.
    fn end_width(&self) -> f32 {
        let time = if self.show_time {
            COL_DURATION_W + END_COL_GAP
        } else {
            0.0
        };
        ACTION_BTN_SIZE * 2.0 + END_COL_GAP + time
    }
}

pub type TrackItemCallback<'a, M> = Box<dyn Fn(usize, &Item) -> M + 'a>;
pub type TrackLikeCallback<'a, M> = Box<dyn Fn(usize, &Item) -> Option<M> + 'a>;

/// Message builders for every interactive control in a [`track_table`].
pub struct TrackRowCallbacks<'a, M> {
    pub on_play: TrackItemCallback<'a, M>,
    pub on_toggle_like: TrackLikeCallback<'a, M>,
    pub on_artist: Rc<dyn Fn(&BrowseTarget) -> M + 'a>,
    pub on_album: Rc<dyn Fn(&BrowseTarget) -> M + 'a>,
    pub on_menu: TrackItemCallback<'a, M>,
    pub on_sort: Box<dyn Fn(TrackSort) -> M + 'a>,
    /// Lets the keyboard go through the table.
    pub with_keys: Option<WithKeys<'a, M>>,
}

/// The rows of a table as they are shown.
pub struct SongRows<'a, M> {
    pub count: usize,
    /// What is above the first one.
    pub head: f32,
    pub item: Rc<dyn Fn(usize) -> &'a Item + 'a>,
    pub play: Box<dyn Fn(usize) -> M + 'a>,
}

pub type WithKeys<'a, M> = Box<dyn FnOnce(SongRows<'a, M>, Element<'a, M>) -> Element<'a, M> + 'a>;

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
            on_artist: Rc::new(on_artist),
            on_album: Rc::new(on_album),
            on_menu: Box::new(on_menu),
            on_sort: Box::new(on_sort),
            with_keys: None,
        }
    }

    #[must_use]
    pub fn with_keys(
        mut self,
        with_keys: impl FnOnce(SongRows<'a, M>, Element<'a, M>) -> Element<'a, M> + 'a,
    ) -> Self {
        self.with_keys = Some(Box::new(with_keys));
        self
    }
}

/// What can be done with one row. The messages for a click are only made when there is one, as they carry
/// the whole song.
pub struct TrackRowActions<'a, M> {
    pub play: Box<dyn Fn() -> M + 'a>,
    pub like: Option<M>,
    pub artist: Rc<dyn Fn(&BrowseTarget) -> M + 'a>,
    pub album: Rc<dyn Fn(&BrowseTarget) -> M + 'a>,
    pub menu: Rc<dyn Fn() -> M + 'a>,
}

// ---------------------------------------------------------------------------
// Public Widget Constructors
// ---------------------------------------------------------------------------

/// Renders a single fixed-height (`56px`) borderless interactive track row with
/// zero-jitter hover play/pause swap, download indicators, inline artist/album
/// navigation, like toggle, clean duration, and context menu trigger (button +
/// right-click).
pub fn track_row<'a, M: Clone + Hints + Drags + 'a>(
    item: &'a Item,
    opts: TrackRowOptions,
    images: &'a ImageCache,
    palette: Palette,
    actions: TrackRowActions<'a, M>,
) -> Element<'a, M> {
    as_row(item, opts, palette, actions, move |does, is_lit| {
        build_row_content(item, opts, images, palette, does, is_lit)
    })
}

/// A song with only its cover, its title and who plays it, as `small` in `TrackRow.vue`.
pub fn small_row<'a, M: Clone + Hints + Drags + 'a>(
    item: &'a Item,
    now: TrackRowState,
    images: &'a ImageCache,
    palette: Palette,
    actions: TrackRowActions<'a, M>,
) -> Element<'a, M> {
    let opts = TrackRowOptions {
        index: 0,
        columns: TrackTableConfig::default(),
        now,
    };
    as_row(item, opts, palette, actions, move |does, is_lit| {
        let sleeve = build_cover_slot(item, images, palette);
        let sleeve = if (is_lit || now.is_current) && !item.unavailable {
            let sign: Element<'a, M> = if is_lit {
                icons::play_or_pause(now.is_playing, 18.0, Color::WHITE)
            } else {
                playing_bars(now.is_playing, Color::WHITE, 14.0)
            };
            let over = container(sign).center(COVER_SIZE).style(|_: &Theme| {
                container::background(Color::BLACK.scale_alpha(0.55))
                    .border(iced::border::rounded(COVER_RADIUS))
            });
            let sleeve = Stack::new().push(sleeve).push(over);
            tip(sleeve, play_label(item, now), palette)
        } else {
            sleeve
        };
        let like = (is_lit || now.is_liked)
            .then(|| build_like_cell(item, opts, palette, does.like.clone(), is_lit));
        let menu = is_lit.then(|| build_menu_cell(palette, &does.menu, true));
        let words = build_title_and_artists(item, opts, palette, &*does.artist);
        let end = Row::new().push(like).push(menu).spacing(END_COL_GAP);
        let row = Row::new()
            .push(Row::new().push(sleeve).push(words).spacing(12.0))
            .push(end)
            .spacing(8.0);
        row.align_y(Vertical::Center)
            .padding(Padding::ZERO.left(6.0).right(4.0))
            .height(TRACK_ROW_HEIGHT)
            .into()
    })
}

/// Lights up under the pointer, plays on a click, has a menu and can be dragged.
fn as_row<'a, M: Clone + Hints + Drags + 'a>(
    item: &'a Item,
    opts: TrackRowOptions,
    palette: Palette,
    actions: TrackRowActions<'a, M>,
    content: impl Fn(&RowDoes<'a, M>, bool) -> Element<'a, M> + 'a,
) -> Element<'a, M> {
    let TrackRowActions {
        play,
        like,
        artist,
        album,
        menu,
    } = actions;
    let unavailable = item.unavailable;
    let on_play: Option<Box<dyn Fn() -> M + 'a>> = if unavailable { None } else { Some(play) };
    let on_menu = Rc::clone(&menu);
    let does = RowDoes {
        like,
        artist,
        album,
        menu,
    };
    let row = hover_row(
        Frame {
            height: TRACK_ROW_HEIGHT,
            radius: ROW_RADIUS,
            surface: Box::new(move |hovered, pressed| {
                row_surface_color(palette, opts.now.is_selected, unavailable, hovered, pressed)
            }),
            on_play,
            on_menu: Some(Box::new(move || on_menu())),
        },
        move |hovered| content(&does, hovered || opts.now.is_selected),
    );
    draggable(row, item)
}

/// What the parts of a row do.
struct RowDoes<'a, M> {
    like: Option<M>,
    artist: Rc<dyn Fn(&BrowseTarget) -> M + 'a>,
    album: Rc<dyn Fn(&BrowseTarget) -> M + 'a>,
    menu: Rc<dyn Fn() -> M + 'a>,
}

fn play_label(item: &Item, now: TrackRowState) -> String {
    if now.is_playing {
        "Pause".to_owned()
    } else {
        format!("Play {}", item.title)
    }
}

/// Renders the sortable column header bar matching the exact column geometry of [`track_row`].
pub fn track_table_header<'a, M: Clone + Hints + 'a>(
    config: TrackTableConfig,
    palette: Palette,
    on_sort: impl Fn(TrackSort) -> M + 'a,
) -> Element<'a, M> {
    build_table_header(config, palette, &on_sort)
}

/// The place of a table that is still loading, with the same rows as [`track_table`].
pub fn skeleton_table<'a, M: 'a>(
    count: usize,
    with_covers: bool,
    palette: Palette,
) -> Element<'a, M> {
    let block = |width: Length, height: f32, radius: f32, alpha: f32| {
        container(Space::new())
            .width(width)
            .height(Length::Fixed(height))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(alpha))),
                border: iced::border::rounded(radius),
                ..container::Style::default()
            })
    };
    let rows = (0..count).map(|place| {
        let title = [230.0, 290.0, 190.0, 260.0][place % 4];
        let artist = [120.0, 150.0, 100.0, 130.0][place % 4];
        let mut row = Row::new()
            .padding(ROW_PADDING)
            .spacing(COL_GAP)
            .align_y(Vertical::Center)
            .height(Length::Fixed(TRACK_ROW_HEIGHT))
            .push(Space::new().width(Length::Fixed(COL_INDEX_W)));
        if with_covers {
            row = row.push(block(COVER_SIZE.into(), COVER_SIZE, COVER_RADIUS, 0.07));
        }
        row.push(
            Column::new()
                .spacing(7.0)
                .width(Length::Fill)
                .push(block(Length::Fixed(title), 13.0, 4.0, 0.08))
                .push(block(Length::Fixed(artist), 10.0, 4.0, 0.05)),
        )
        .into()
    });
    Column::with_children(rows)
        .width(Length::Fill)
        .padding(Padding {
            top: TRACK_HEADER_HEIGHT + 5.0,
            ..Padding::ZERO
        })
        .into()
}

/// Renders a unified track table, with column headers if it can be sorted.
///
/// When `indices` is `Some(slice)`, rows are rendered in that exact index order
/// (for views that pre-filter via [`sort_track_indices`]). When `indices` is `None`,
/// indices are sorted automatically according to `config.sort` and `config.dir`.
pub fn track_table<'a, M: Clone + Hints + Drags + 'a>(
    items: &'a [Item],
    indices: Option<&[usize]>,
    config: TrackTableConfig,
    images: &'a ImageCache,
    palette: Palette,
    row_state: impl Fn(usize, &Item) -> TrackRowState + 'a,
    mut callbacks: TrackRowCallbacks<'a, M>,
) -> Element<'a, M> {
    let mut visible = match indices {
        Some(slice) => slice.to_vec(),
        None => sort_track_indices(items, config.sort, config.dir, ""),
    };
    visible.retain(|&index| index < items.len());

    let mut rows = Column::new().width(Length::Fill);
    let mut head = 0.0;
    if config.sortable {
        rows = rows.push(build_table_header(config, palette, &*callbacks.on_sort));
        rows = rows.push(Space::new().height(Length::Fixed(TABLE_HEAD_GAP)));
        head = TRACK_HEADER_HEIGHT + HEAD_LINE + TABLE_HEAD_GAP;
    }
    want_covers(visible.iter().map(|&index| &items[index]), config, images);
    let with_keys = callbacks.with_keys.take();
    let callbacks = Rc::new(callbacks);
    let visible: Rc<[usize]> = visible.into();
    let (shown, played) = (Rc::clone(&visible), Rc::clone(&callbacks));
    let song_rows = SongRows {
        count: visible.len(),
        head,
        item: Rc::new({
            let shown = Rc::clone(&shown);
            move |place| &items[shown[place]]
        }),
        play: Box::new(move |place| (played.on_play)(shown[place], &items[shown[place]])),
    };
    rows = rows.push(track_rows(visible.len(), images, move |place| {
        let index = visible[place];
        let item = &items[index];
        let opts = TrackRowOptions {
            index: track_number(place, index, config),
            columns: config,
            now: row_state(index, item),
        };
        let (played, menu) = (Rc::clone(&callbacks), Rc::clone(&callbacks));
        track_row(
            item,
            opts,
            images,
            palette,
            TrackRowActions {
                play: Box::new(move || (played.on_play)(index, item)),
                like: (callbacks.on_toggle_like)(index, item),
                artist: Rc::clone(&callbacks.on_artist),
                album: Rc::clone(&callbacks.on_album),
                menu: Rc::new(move || (menu.on_menu)(index, item)),
            },
        )
    }));

    match with_keys {
        Some(with_keys) => with_keys(song_rows, rows.into()),
        None => rows.into(),
    }
}

/// The rows of a table, each made by [`track_row`].
pub fn track_rows<'a, M: 'a>(
    count: usize,
    images: &'a ImageCache,
    row: impl Fn(usize) -> Element<'a, M> + 'a,
) -> Element<'a, M> {
    long_list(count, TRACK_ROW_HEIGHT, 0.0, images, row)
}

/// Asks for the covers of all rows, so that they are there before anyone scrolls to them.
pub fn want_covers<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    config: TrackTableConfig,
    images: &ImageCache,
) {
    if config.show_cover {
        for url in items.into_iter().filter_map(cover_url) {
            images.get(url);
        }
    }
}

fn cover_url(item: &Item) -> Option<&str> {
    best_thumbnail(&item.thumbs, 120)
}

/// The tracks of an album keep their numbers when they are sorted.
#[must_use]
pub const fn track_number(place: usize, index: usize, config: TrackTableConfig) -> usize {
    if config.show_cover {
        place + 1
    } else {
        index + 1
    }
}

// ---------------------------------------------------------------------------
// Internal Header & Row Builders
// ---------------------------------------------------------------------------

fn build_table_header<'a, M: Clone + Hints + 'a>(
    config: TrackTableConfig,
    palette: Palette,
    on_sort: &dyn Fn(TrackSort) -> M,
) -> Element<'a, M> {
    let mut header_row = Row::new()
        .padding(ROW_PADDING)
        .spacing(COL_GAP)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fixed(TRACK_HEADER_HEIGHT));

    // 1. Number column
    header_row = header_row.push(
        container(header_label(
            if config.show_cover { "" } else { "#" },
            palette.ink2,
        ))
        .width(Length::Fixed(COL_INDEX_W))
        .align_x(Horizontal::Center),
    );

    // 2. Title column
    let title_cell: Element<'a, M> = if config.sortable {
        let btn = sort_header_button(
            "Title",
            TrackSort::Title,
            config.sort,
            config.dir,
            false,
            palette,
            on_sort,
        );
        container(btn)
            .width(Length::FillPortion(COL_TITLE_PORTION))
            .height(Length::Fill)
            .align_x(Horizontal::Left)
            .align_y(Vertical::Center)
            .clip(true)
            .into()
    } else {
        container(header_label("Title", palette.ink2))
            .width(Length::FillPortion(COL_TITLE_PORTION))
            .height(Length::Fill)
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
                false,
                palette,
                on_sort,
            );
            container(btn)
                .width(Length::FillPortion(COL_ALBUM_PORTION))
                .height(Length::Fill)
                .align_x(Horizontal::Left)
                .align_y(Vertical::Center)
                .clip(true)
                .into()
        } else {
            container(header_label("Album", palette.ink2))
                .width(Length::FillPortion(COL_ALBUM_PORTION))
                .height(Length::Fill)
                .align_x(Horizontal::Left)
                .align_y(Vertical::Center)
                .clip(true)
                .into()
        };
        header_row = header_row.push(album_cell);
    }

    // 4. Optional Plays column
    if config.show_plays {
        let plays_cell = container(header_label("Plays", palette.ink2))
            .width(Length::Fixed(config.plays_width))
            .height(Length::Fill)
            .align_x(Horizontal::Right)
            .align_y(Vertical::Center)
            .clip(true);
        header_row = header_row.push(plays_cell);
    }

    // 5. The length above the lengths, with nothing above the buttons
    let end: Element<'a, M> = if config.show_time {
        let label = if config.sortable {
            sort_header_button(
                "Length",
                TrackSort::Duration,
                config.sort,
                config.dir,
                true,
                palette,
                on_sort,
            )
        } else {
            header_label("Length", palette.ink2).into()
        };
        container(label)
            .height(Length::Fill)
            .align_x(Horizontal::Right)
            .align_y(Vertical::Center)
            .into()
    } else {
        Space::new().into()
    };
    header_row = header_row.push(
        container(end)
            .width(Length::Fixed(config.end_width()))
            .align_x(Horizontal::Right)
            .padding(Padding::ZERO.right(ACTION_BTN_SIZE + END_COL_GAP)),
    );

    let hairline = rule::horizontal(HEAD_LINE).style(move |_theme: &Theme| rule::Style {
        color: palette.ink.scale_alpha(0.12),
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    });

    Column::new()
        .width(Length::Fill)
        .push(header_row)
        .push(hairline)
        .into()
}

fn header_label<'a>(label: &'a str, color: Color) -> text::Text<'a, Theme, iced::Renderer> {
    text(label)
        .size(13.0)
        .color(color)
        .wrapping(text::Wrapping::None)
}

fn sort_header_button<'a, M: Clone + Hints + 'a>(
    label: &'a str,
    column: TrackSort,
    active_sort: TrackSort,
    active_dir: SortDir,
    caret_leading: bool,
    palette: Palette,
    on_sort: &dyn Fn(TrackSort) -> M,
) -> Element<'a, M> {
    let is_active = active_sort == column;

    let mut content = Row::new().spacing(5.0).align_y(Vertical::Center);
    let label_el = text(label).size(13.0).wrapping(text::Wrapping::None);

    if is_active && caret_leading {
        let chevron = match active_dir {
            SortDir::Asc => icons::CARET_UP.fill().size(12.0),
            SortDir::Desc => icons::CARET_DOWN.fill().size(12.0),
        };
        content = content.push(chevron).push(label_el);
    } else {
        content = content.push(label_el);
        if is_active {
            let chevron = match active_dir {
                SortDir::Asc => icons::CARET_UP.fill().size(12.0),
                SortDir::Desc => icons::CARET_DOWN.fill().size(12.0),
            };
            content = content.push(chevron);
        }
    }

    button(
        container(content)
            .height(Length::Fill)
            .align_y(Vertical::Center),
    )
    .height(Length::Fill)
    .padding(Padding::ZERO)
    .style(header_sort_button_style(palette, is_active))
    .on_press(on_sort(column))
    .into()
}

fn build_row_content<'a, M: Clone + Hints + 'a>(
    item: &'a Item,
    opts: TrackRowOptions,
    images: &'a ImageCache,
    palette: Palette,
    does: &RowDoes<'a, M>,
    show_hover: bool,
) -> Element<'a, M> {
    let mut row = Row::new()
        .padding(ROW_PADDING)
        .spacing(COL_GAP)
        .align_y(Vertical::Center)
        .width(Length::Fill)
        .height(Length::Fixed(TRACK_ROW_HEIGHT));

    // 1. Number, or what a click does, or that it is playing
    let leading: Element<'a, M> = if show_hover && !item.unavailable {
        icons::play_or_pause(
            opts.now.is_current && opts.now.is_playing,
            16.0,
            palette.ink,
        )
    } else if opts.now.is_current {
        playing_bars(opts.now.is_playing, palette.accent, 14.0)
    } else {
        place_of(item, opts.index, palette)
    };

    let leading = container(leading)
        .width(Length::Fixed(COL_INDEX_W))
        .height(Length::Fixed(COL_INDEX_W))
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center);
    row = row.push(if show_hover && !item.unavailable {
        tip(leading, play_label(item, opts.now), palette)
    } else {
        leading.into()
    });

    // 2. Title column (cover, title and artists)
    let mut title_col = Row::new()
        .spacing(12.0)
        .align_y(Vertical::Center)
        .width(Length::FillPortion(COL_TITLE_PORTION))
        .height(Length::Fill)
        .clip(true);

    if opts.columns.show_cover {
        title_col = title_col.push(build_cover_slot(item, images, palette));
    }

    title_col = title_col.push(build_title_and_artists(item, opts, palette, &*does.artist));
    row = row.push(title_col);

    // 3. Optional clickable Album column
    if opts.columns.show_album {
        row = row.push(build_album_cell(item, palette, &*does.album));
    }

    // 4. Optional Plays column
    if opts.columns.show_plays {
        let plays_color = if item.unavailable {
            palette.ink2.scale_alpha(0.45)
        } else {
            palette.ink2
        };
        let plays_text = clip_text(item.plays.as_deref().unwrap_or("")).color(plays_color);
        row = row.push(
            container(plays_text)
                .width(Length::Fixed(opts.columns.plays_width))
                .height(Length::Fill)
                .align_x(Horizontal::Right)
                .align_y(Vertical::Center)
                .clip(true),
        );
    }

    // 5. End cluster: Like (hidden at rest unless liked) + Duration + More (hidden at rest)
    let dur_color = if item.unavailable {
        palette.ink2.scale_alpha(0.45)
    } else {
        palette.ink2
    };
    let dur_text = text(length_of(item))
        .size(14.0)
        .color(dur_color)
        .wrapping(text::Wrapping::None);
    let duration_cell = container(dur_text)
        .width(Length::Fixed(COL_DURATION_W))
        .height(Length::Fill)
        .align_x(Horizontal::Right)
        .align_y(Vertical::Center)
        .clip(true);

    let end_cluster = Row::new()
        .spacing(END_COL_GAP)
        .align_y(Vertical::Center)
        .height(Length::Fill)
        .push(build_like_cell(
            item,
            opts,
            palette,
            does.like.clone(),
            show_hover,
        ))
        .push(opts.columns.show_time.then_some(duration_cell))
        .push(build_menu_cell(palette, &does.menu, show_hover));

    row = row.push(end_cluster);

    row.into()
}

/// Its place in the list or the chart, and which way it goes there.
fn place_of<'a, M: 'a>(item: &'a Item, index: usize, palette: Palette) -> Element<'a, M> {
    let color = if item.unavailable {
        palette.ink3.scale_alpha(0.45)
    } else {
        palette.ink3
    };
    let number = match item.number.as_deref() {
        Some(number) => text(number),
        None => text(index.to_string()),
    };
    let number = number
        .size(15.0)
        .color(color)
        .wrapping(text::Wrapping::None);
    let trend = item.trend.map(|trend| match trend {
        Trend::Up => icons::CARET_UP,
        Trend::Down => icons::CARET_DOWN,
    });
    let trend = trend.map(|icon| icon.fill().at(10.0, color));
    let place = Row::new().push(number).push(trend).spacing(2.0);
    place.align_y(Vertical::Center).into()
}

/// Episodes say how long they are in words, which are too long for the column.
fn length_of(item: &Item) -> Cow<'_, str> {
    let length = item.duration.as_deref().unwrap_or_default();
    if length.contains(':') || !length.contains(' ') {
        return Cow::Borrowed(length);
    }
    let mut short = String::new();
    for word in length.split_whitespace() {
        // "hr", "hrs", "mins" and so on go to the number before them
        if short.ends_with(|last: char| last.is_ascii_digit()) {
            short.extend(word.chars().take(1));
        } else {
            if !short.is_empty() {
                short.push(' ');
            }
            short.push_str(word);
        }
    }
    Cow::Owned(short)
}

fn build_cover_slot<'a, M: 'a>(
    item: &'a Item,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, M> {
    let base_cover: Element<'a, M> = cover(
        cover_url(item),
        COVER_SIZE,
        COVER_RADIUS,
        false,
        images,
        palette,
    );

    if item.unavailable {
        let veil = container(Space::new().width(Length::Fill).height(Length::Fill))
            .width(Length::Fixed(COVER_SIZE))
            .height(Length::Fixed(COVER_SIZE))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.ground.scale_alpha(0.55))),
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

    base_cover
}

fn build_title_and_artists<'a, M: Clone + Hints + 'a>(
    item: &'a Item,
    opts: TrackRowOptions,
    palette: Palette,
    on_artist: &dyn Fn(&BrowseTarget) -> M,
) -> Element<'a, M> {
    let title_color = if item.unavailable {
        palette.ink.scale_alpha(0.45)
    } else if opts.now.is_current {
        palette.accent
    } else {
        palette.ink
    };

    let title_line = container(
        clip_text(&item.title)
            .size(15.0)
            .font(FONT_SEMIBOLD)
            .color(title_color),
    )
    .width(Length::Fill)
    .clip(true);

    let mark =
        |icon: icons::Icon, color: Color, name| tip(icon.fill().at(14.0, color), name, palette);
    let kept: Option<Element<'a, M>> = match opts.now.kept {
        Kept::No => None,
        Kept::Yes => Some(mark(icons::ARROW_CIRCLE_DOWN, palette.accent, "Downloaded")),
        Kept::OnItsWay => Some(tip(spinner(14.0, palette.accent), "Downloading", palette)),
        Kept::Failed => Some(mark(
            icons::WARNING_CIRCLE,
            palette.danger,
            "Could not be downloaded. The menu can try it again.",
        )),
    };
    let shows_artists = !opts.now.hides_artists && said_below(item).next().is_some();
    let mut stack_col = Column::new()
        .width(Length::Fill)
        .clip(true)
        .push(title_line);

    // Line 2: marks and links to the artists
    if shows_artists || item.explicit || kept.is_some() {
        let explicit = item.explicit.then(|| {
            tip(
                explicit_badge(palette, item.unavailable),
                "Explicit",
                palette,
            )
        });
        let mut sub_line = Row::new()
            .spacing(5.0)
            .align_y(Vertical::Center)
            .width(Length::Fill)
            .height(ARTISTS_HEIGHT)
            .clip(true)
            .push(kept)
            .push(explicit);

        let artist_base_color = if item.unavailable {
            palette.ink2.scale_alpha(0.45)
        } else {
            palette.ink2
        };

        let artists = said_below(item).filter(|_| shows_artists);
        sub_line =
            sub_line.push(links(artist_base_color, palette.ink).names(artists, |to| on_artist(to)));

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
    let text_color = if unavailable {
        palette.ink.scale_alpha(0.45)
    } else {
        palette.ink
    };
    let bg = palette
        .ink
        .scale_alpha(if unavailable { 0.12 } else { 0.26 });

    container(
        text("E")
            .size(10.0)
            .font(FONT_BOLD)
            .line_height(1.0_f32)
            .color(text_color)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fixed(14.0))
    .height(Length::Fixed(14.0))
    .align_x(Horizontal::Center)
    .align_y(Vertical::Center)
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 2.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn build_album_cell<'a, M: Clone + Hints + 'a>(
    item: &'a Item,
    palette: Palette,
    on_album: &dyn Fn(&BrowseTarget) -> M,
) -> Element<'a, M> {
    let content: Element<'a, M> = match item.album.as_ref() {
        Some(album) if !album.text.is_empty() => {
            let color = if item.unavailable {
                palette.ink2.scale_alpha(0.45)
            } else {
                palette.ink2
            };
            links(color, palette.ink)
                .names([album], |to| on_album(to))
                .into()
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

fn build_like_cell<'a, M: Clone + Hints + 'a>(
    item: &'a Item,
    opts: TrackRowOptions,
    palette: Palette,
    on_toggle_like: Option<M>,
    show_hover: bool,
) -> Element<'a, M> {
    let inner: Element<'a, M> = if opts.now.is_liked {
        if !item.unavailable
            && let Some(msg) = on_toggle_like
        {
            let glyph = container(icons::HEART.fill().size(18.0))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center);

            let unlike = button(glyph)
                .width(Length::Fixed(ACTION_BTN_SIZE))
                .height(Length::Fixed(ACTION_BTN_SIZE))
                .padding(Padding::ZERO)
                .style(row_icon_button_style(palette, true))
                .on_press(msg);
            tip(unlike, "Remove like", palette)
        } else {
            let color = if item.unavailable {
                palette.accent.scale_alpha(0.45)
            } else {
                palette.accent
            };
            container(icons::HEART.fill().at(18.0, color))
                .width(Length::Fixed(ACTION_BTN_SIZE))
                .height(Length::Fixed(ACTION_BTN_SIZE))
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .into()
        }
    } else if show_hover
        && !item.unavailable
        && let Some(msg) = on_toggle_like
    {
        let glyph = container(icons::HEART.size(18.0))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center);

        let like = button(glyph)
            .width(Length::Fixed(ACTION_BTN_SIZE))
            .height(Length::Fixed(ACTION_BTN_SIZE))
            .padding(Padding::ZERO)
            .style(row_icon_button_style(palette, false))
            .on_press(msg);
        tip(like, "Like", palette)
    } else {
        Space::new()
            .width(Length::Fixed(ACTION_BTN_SIZE))
            .height(Length::Fixed(ACTION_BTN_SIZE))
            .into()
    };

    container(inner)
        .width(Length::Fixed(ACTION_BTN_SIZE))
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .into()
}

fn build_menu_cell<'a, M: Clone + Hints + 'a>(
    palette: Palette,
    on_menu: &Rc<dyn Fn() -> M + 'a>,
    show_hover: bool,
) -> Element<'a, M> {
    let inner: Element<'a, M> = if show_hover {
        let glyph = container(icons::DOTS_THREE.bold().size(20.0))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center);

        let on_menu = Rc::clone(on_menu);
        let more = button(glyph)
            .width(Length::Fixed(ACTION_BTN_SIZE))
            .height(Length::Fixed(ACTION_BTN_SIZE))
            .padding(Padding::ZERO)
            .style(row_icon_button_style(palette, false))
            .on_press_with(move || on_menu());
        tip(more, "More", palette)
    } else {
        Space::new()
            .width(Length::Fixed(ACTION_BTN_SIZE))
            .height(Length::Fixed(ACTION_BTN_SIZE))
            .into()
    };

    container(inner)
        .width(Length::Fixed(ACTION_BTN_SIZE))
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .into()
}

// ---------------------------------------------------------------------------
// Palette-Aware Component Styles (Strictly Borderless Surface Language)
// ---------------------------------------------------------------------------

fn row_surface_color(
    palette: Palette,
    is_selected: bool,
    unavailable: bool,
    is_hovered: bool,
    is_pressed: bool,
) -> Option<Color> {
    if unavailable {
        return if is_selected {
            Some(palette.ink.scale_alpha(0.08))
        } else if is_hovered {
            Some(palette.ink.scale_alpha(0.04))
        } else {
            None
        };
    }

    if is_selected || is_pressed {
        Some(palette.ink.scale_alpha(0.15))
    } else if is_hovered {
        Some(palette.ink.scale_alpha(0.09))
    } else {
        None
    }
}

fn row_icon_button_style(
    p: Palette,
    active_accent: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 999.0.into(),
        };

        if active_accent {
            match status {
                button::Status::Active => button::Style {
                    background: None,
                    text_color: p.accent,
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.09))),
                    text_color: p.accent_hover,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.15))),
                    text_color: p.accent,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: None,
                    text_color: p.accent.scale_alpha(0.32),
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
                    text_color: p.ink2.scale_alpha(0.32),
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
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        };
        let rest_text = if active { p.ink } else { p.ink2 };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: rest_text,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered | button::Status::Pressed => button::Style {
                background: None,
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
            duration: duration.map(ToString::to_string),
            video_id: Some(key.to_string()),
            ..Item::default()
        }
    }

    #[test]
    fn a_length_in_words_is_shortened() {
        let short = |length| length_of(&make_track("a", "A", &[], None, Some(length))).into_owned();
        assert_eq!(short("3:51"), "3:51");
        assert_eq!(short("1 hr 16 mins"), "1h 16m");
        assert_eq!(short("2 hrs 1 min"), "2h 1m");
        assert_eq!(short("45 min"), "45m");
        assert_eq!(short("12 min left"), "12m left");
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
            TrackSort::next_state(TrackSort::Title, SortDir::Desc, TrackSort::Title),
            (TrackSort::Default, SortDir::Asc)
        );
        assert_eq!(
            TrackSort::next_state(TrackSort::Title, SortDir::Desc, TrackSort::Duration),
            (TrackSort::Duration, SortDir::Asc)
        );
    }

    #[test]
    fn narrow_tables_leave_out_the_album_and_then_the_plays() {
        let mut items = sample_tracks();
        let shown = |items: &[Item], width: f32| {
            let columns = TrackTableConfig::fitting(items.iter(), width);
            (columns.show_album, columns.show_plays, columns.show_time)
        };
        assert_eq!(shown(&items, 1000.0), (true, false, true));
        for item in &mut items {
            item.plays = Some("4.4B plays".to_owned());
            item.duration = None;
        }
        assert_eq!(shown(&items, 1000.0), (true, true, false));
        assert_eq!(shown(&items, 700.0), (false, true, false));
        assert_eq!(shown(&items, 440.0), (false, false, false));

        // 20 of padding, 36 and 74 at the ends and four gaps leave 1314 for nine parts
        let wide = TrackTableConfig::fitting(items.iter(), 1500.0);
        assert!((wide.plays_width - 146.0).abs() < 0.1);
        let narrow = TrackTableConfig::fitting(items.iter(), 800.0);
        assert!((narrow.plays_width - COL_PLAYS_LEAST_W).abs() < f32::EPSILON);
    }

    #[test]
    fn borderless_row_surface_tints_match_spec() {
        let palette = Palette::default();

        assert!((TRACK_ROW_HEIGHT - 56.0).abs() < f32::EPSILON);
        assert!((TRACK_HEADER_HEIGHT - 36.0).abs() < f32::EPSILON);

        // Resting row is completely transparent
        assert!(row_surface_color(palette, false, false, false, false).is_none());

        // Hovered row uses 9% ink tint
        let hovered =
            row_surface_color(palette, false, false, true, false).expect("hovered row tint");
        assert!((hovered.a - 0.09).abs() < 1e-4);

        // Selected or pressed row uses 15% ink tint
        let selected =
            row_surface_color(palette, true, false, false, false).expect("selected row tint");
        assert!((selected.a - 0.15).abs() < 1e-4);

        let pressed =
            row_surface_color(palette, false, false, true, true).expect("pressed row tint");
        assert!((pressed.a - 0.15).abs() < 1e-4);

        // Unavailable resting row stays transparent
        assert!(row_surface_color(palette, false, true, false, false).is_none());
    }
}

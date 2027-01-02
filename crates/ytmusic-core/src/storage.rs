use crate::equaliser::builtin_eq_presets;
use crate::error::{CoreError, CoreResult};
use crate::types::{
    BarPoint, BrowseTarget, DownloadedCollection, DownloadedTrack, EQ_FREQUENCIES, EqPreset,
    ItemKind, Link, ListeningSummary, Lyrics, Page, PinnedItem, Place, PlayRecord, RankedItem,
    StatsRange,
};
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, Timelike, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

/// Minimum playback duration (in seconds) required before a play is recorded in history.
pub const MIN_RECORDED_PLAY_SECONDS: u32 = 20;
/// The oldest one goes when there are more.
const MOST_PINS: i64 = 16;

/// Maximum number of cached browse/catalog pages retained in SQLite (LRU eviction).
pub const MAX_CACHED_PAGES: usize = 120;

/// Maximum number of recent search queries retained in history.
pub const MAX_SEARCH_HISTORY: usize = 40;

const TOP_RANKED_LIMIT: usize = 10;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS plays (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    at_ms       INTEGER NOT NULL,
    video_id    TEXT    NOT NULL,
    title       TEXT    NOT NULL,
    artists     TEXT    NOT NULL,
    album       TEXT,
    thumb       TEXT,
    seconds     INTEGER NOT NULL,
    is_podcast  INTEGER NOT NULL DEFAULT 0,
    playlist_id TEXT,
    channel_id  TEXT
);
CREATE INDEX IF NOT EXISTS idx_plays_at_ms ON plays(at_ms);
CREATE INDEX IF NOT EXISTS idx_plays_video_id ON plays(video_id);
CREATE INDEX IF NOT EXISTS idx_plays_podcast_at ON plays(is_podcast, at_ms);

CREATE TABLE IF NOT EXISTS last_place (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    video_id      TEXT    NOT NULL,
    position_secs REAL    NOT NULL,
    duration_secs REAL    NOT NULL
);

CREATE TABLE IF NOT EXISTS lyrics_cache (
    video_id      TEXT    PRIMARY KEY,
    lyrics_json   TEXT,
    offset_secs   REAL    NOT NULL DEFAULT 0.0,
    updated_at_ms INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS page_cache (
    cache_key      TEXT    PRIMARY KEY,
    page_json      TEXT    NOT NULL,
    saved_at_ms    INTEGER NOT NULL,
    accessed_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_page_cache_accessed ON page_cache(accessed_at_ms ASC);

CREATE TABLE IF NOT EXISTS pins (
    id          TEXT    PRIMARY KEY,
    kind        TEXT    NOT NULL,
    title       TEXT    NOT NULL,
    subtitle    TEXT    NOT NULL,
    thumb       TEXT,
    browse      TEXT    NOT NULL,
    playlist_id TEXT,
    position    INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pins_position ON pins(position ASC);

CREATE TABLE IF NOT EXISTS search_history (
    query_key    TEXT    PRIMARY KEY,
    query        TEXT    NOT NULL,
    last_used_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_search_history_used ON search_history(last_used_ms DESC);

CREATE TABLE IF NOT EXISTS eq_presets (
    id            TEXT    PRIMARY KEY,
    name          TEXT    NOT NULL,
    gains_json    TEXT    NOT NULL,
    updated_at_ms INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS downloaded_tracks (
    video_id         TEXT    PRIMARY KEY,
    title            TEXT    NOT NULL,
    artists_json     TEXT    NOT NULL,
    album_json       TEXT,
    duration_seconds INTEGER NOT NULL,
    duration_text    TEXT    NOT NULL,
    file             TEXT    NOT NULL,
    cover            TEXT,
    size_bytes       INTEGER NOT NULL,
    format           TEXT    NOT NULL,
    bitrate_kbps     INTEGER,
    added_at_ms      INTEGER NOT NULL,
    collection_ids   TEXT    NOT NULL
);

CREATE TABLE IF NOT EXISTS downloaded_collections (
    id            TEXT    PRIMARY KEY,
    playlist_id   TEXT,
    kind          TEXT    NOT NULL,
    title         TEXT    NOT NULL,
    subtitle      TEXT    NOT NULL,
    cover         TEXT,
    track_ids     TEXT    NOT NULL,
    added_at_ms   INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
"#;

/// Thread-safe SQLite persistence layer for listening history, caches, pins, EQ presets, and downloads.
#[derive(Clone)]
pub struct Storage {
    conn: Arc<Mutex<Connection>>,
}

impl fmt::Debug for Storage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Storage").finish_non_exhaustive()
    }
}

impl Storage {
    /// Opens (or creates) a persistent SQLite database at `path`, configuring WAL mode and schema migrations.
    pub fn open(path: &Path) -> CoreResult<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init_connection(conn)
    }

    /// Opens an isolated in-memory SQLite database with full schema migrations applied.
    pub fn open_in_memory() -> CoreResult<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn)
    }

    fn init_connection(conn: Connection) -> CoreResult<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn lock(&self) -> CoreResult<MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| CoreError::Other("storage database lock poisoned".into()))
    }

    // -----------------------------------------------------------------------
    // Listening History (`plays`)
    // -----------------------------------------------------------------------

    /// Records a completed or partial play if it reached at least `MIN_RECORDED_PLAY_SECONDS` (20s).
    /// Returns its row, which is 0 for a play that does not count.
    pub fn record_play(&self, record: &PlayRecord) -> CoreResult<i64> {
        if record.seconds < MIN_RECORDED_PLAY_SECONDS {
            return Ok(0);
        }

        let artists_json = serde_json::to_string(&record.artists)?;
        let album_json = record
            .album
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let is_podcast: i64 = i64::from(record.is_podcast);

        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO plays (
                at_ms, video_id, title, artists, album, thumb,
                seconds, is_podcast, playlist_id, channel_id
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                record.at_ms,
                record.video_id,
                record.title,
                artists_json,
                album_json,
                record.thumb,
                i64::from(record.seconds),
                is_podcast,
                record.playlist_id,
                record.channel_id,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// A play goes on, and has been heard for so many seconds.
    pub fn lengthen_play(&self, row: i64, seconds: u32) -> CoreResult<()> {
        self.lock()?.execute(
            "UPDATE plays SET seconds = ?2 WHERE rowid = ?1",
            params![row, i64::from(seconds)],
        )?;
        Ok(())
    }

    /// Only the place of the last track is kept.
    pub fn keep_place(&self, place: &Place) -> CoreResult<()> {
        self.lock()?.execute(
            "INSERT OR REPLACE INTO last_place (id, video_id, position_secs, duration_secs)
             VALUES (1, ?1, ?2, ?3)",
            params![place.video_id, place.position_secs, place.duration_secs],
        )?;
        Ok(())
    }

    pub fn last_place(&self) -> CoreResult<Option<Place>> {
        let conn = self.lock()?;
        let place = conn.query_row(
            "SELECT video_id, position_secs, duration_secs FROM last_place",
            [],
            |row| {
                Ok(Place {
                    video_id: row.get(0)?,
                    position_secs: row.get(1)?,
                    duration_secs: row.get(2)?,
                })
            },
        );
        Ok(place.optional()?)
    }

    /// The lists and albums that were played last, the newest first. Radios are none of them.
    pub fn lately(&self) -> CoreResult<Vec<String>> {
        let conn = self.lock()?;
        let mut lists = conn.prepare(
            "SELECT playlist_id FROM plays
             WHERE playlist_id <> '' AND playlist_id NOT LIKE 'RD%'
             GROUP BY playlist_id ORDER BY MAX(at_ms) DESC LIMIT 24",
        )?;
        let lists = lists.query_map([], |row| row.get(0))?;
        Ok(lists.collect::<Result<_, _>>()?)
    }

    /// Computes listening statistics, time-series bars, 24-hour time-of-day buckets, and top
    /// tracks/artists/albums for `range`.
    ///
    /// Both headline totals and chart buckets share the exact same UTC calendar window boundary
    /// so `bars.iter().map(|b| b.seconds).sum::<u64>()` and
    /// `hour_bars.iter().map(|b| b.seconds).sum::<u64>()` always equal `total_seconds`.
    pub fn listening_summary(
        &self,
        range: StatsRange,
        include_podcasts: bool,
        now_ms: i64,
    ) -> CoreResult<ListeningSummary> {
        let now_dt = millis_to_utc(now_ms);
        let today = now_dt.date_naive();
        let window = compute_range_window(range, today);

        let (has_any_plays, has_podcasts, hidden_podcasts, earlier_seconds, rows) = {
            let conn = self.lock()?;

            let has_any_plays: bool =
                conn.query_row("SELECT EXISTS(SELECT 1 FROM plays LIMIT 1)", [], |r| {
                    r.get::<_, i64>(0)
                })? != 0;

            let has_podcasts: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM plays WHERE is_podcast = 1 LIMIT 1)",
                [],
                |r| r.get::<_, i64>(0),
            )? != 0;

            let (start_ms, end_ms) = window.bounds().unwrap_or((i64::MIN, i64::MAX));
            let hidden_podcasts: u64 = if include_podcasts {
                0
            } else {
                conn.query_row(
                    "SELECT COUNT(*) FROM plays
                     WHERE is_podcast = 1 AND at_ms >= ?1 AND at_ms < ?2",
                    params![start_ms, end_ms],
                    |r| r.get::<_, i64>(0),
                )?
                .unsigned_abs()
            };

            let earlier_seconds: u64 = match window.bounds_before() {
                Some((start_ms, end_ms)) => conn
                    .query_row(
                        "SELECT COALESCE(SUM(seconds), 0) FROM plays
                         WHERE at_ms >= ?1 AND at_ms < ?2 AND (?3 OR is_podcast = 0)",
                        params![start_ms, end_ms, include_podcasts],
                        |r| r.get::<_, i64>(0),
                    )?
                    .unsigned_abs(),
                None => 0,
            };

            let rows = load_play_rows(&conn, window.bounds(), include_podcasts)?;
            (
                has_any_plays,
                has_podcasts,
                hidden_podcasts,
                earlier_seconds,
                rows,
            )
        };

        let mut total_seconds: u64 = 0;
        let mut total_plays: u64 = 0;

        let mut bucket_seconds: HashMap<i64, u64> = HashMap::new();
        let mut hour_seconds: [u64; 24] = [0; 24];
        let mut min_play_ym: Option<i32> = None;
        let mut max_play_ym: Option<i32> = None;

        let mut tracks: HashMap<String, TrackAccumulator> = HashMap::new();
        let mut artists: HashMap<String, ArtistAccumulator> = HashMap::new();
        let mut albums: HashMap<String, AlbumAccumulator> = HashMap::new();

        for row in rows {
            let secs = u64::from(row.seconds);
            total_seconds = total_seconds.saturating_add(secs);
            total_plays = total_plays.saturating_add(1);

            let dt = millis_to_utc(row.at_ms);
            let date = dt.date_naive();
            let local_hour = (dt.with_timezone(&Local).hour() as usize).min(23);
            hour_seconds[local_hour] = hour_seconds[local_hour].saturating_add(secs);

            match window {
                RangeWindow::Daily { start_date, .. } => {
                    let day_offset = (date - start_date).num_days();
                    *bucket_seconds.entry(day_offset).or_insert(0) += secs;
                }
                RangeWindow::Monthly { start_ym, .. } => {
                    let ym = ym_index(date.year(), date.month());
                    let offset = i64::from(ym - start_ym);
                    *bucket_seconds.entry(offset).or_insert(0) += secs;
                }
                RangeWindow::AllTime => {
                    let ym = ym_index(date.year(), date.month());
                    min_play_ym = Some(min_play_ym.map_or(ym, |prev| prev.min(ym)));
                    max_play_ym = Some(max_play_ym.map_or(ym, |prev| prev.max(ym)));
                    *bucket_seconds.entry(i64::from(ym)).or_insert(0) += secs;
                }
            }

            // Track aggregation
            tracks
                .entry(row.video_id.clone())
                .and_modify(|acc| acc.add(&row, secs))
                .or_insert_with(|| TrackAccumulator::new(&row, secs));

            // Artist aggregation (deduplicated per play record)
            let mut seen_artists: HashSet<String> = HashSet::new();
            for artist in &row.artists {
                let Some(artist_key) = normalize_artist_key(artist) else {
                    continue;
                };
                if !seen_artists.insert(artist_key.clone()) {
                    continue;
                }
                artists
                    .entry(artist_key)
                    .and_modify(|acc| acc.add(artist, &row, secs))
                    .or_insert_with(|| ArtistAccumulator::new(artist, &row, secs));
            }

            // Album aggregation
            if let Some(album) = &row.album
                && let Some(album_key) = normalize_album_key(album, &row.artists)
            {
                albums
                    .entry(album_key)
                    .and_modify(|acc| acc.add(album, &row, secs))
                    .or_insert_with(|| AlbumAccumulator::new(album, &row, secs));
            }
        }

        let bars = build_bars(
            window,
            range,
            today,
            min_play_ym,
            max_play_ym,
            &bucket_seconds,
        );
        let hour_bars = build_hour_bars(&hour_seconds);

        let unique_tracks = tracks.len();
        let unique_artists = artists.len();

        let top_tracks = rank_and_take(
            tracks
                .into_iter()
                .map(|(video_id, acc)| (acc.last_at_ms, acc.into_ranked(video_id)))
                .collect(),
            |item| (u64::from(item.plays), item.seconds),
            TOP_RANKED_LIMIT,
        );

        let top_artists = rank_and_take(
            artists
                .into_iter()
                .map(|(key, acc)| (acc.last_at_ms, acc.into_ranked(key)))
                .collect(),
            |item| (item.seconds, u64::from(item.plays)),
            TOP_RANKED_LIMIT,
        );

        let top_albums = rank_and_take(
            albums
                .into_iter()
                .map(|(key, acc)| (acc.last_at_ms, acc.into_ranked(key)))
                .collect(),
            |item| (item.seconds, u64::from(item.plays)),
            TOP_RANKED_LIMIT,
        );

        Ok(ListeningSummary {
            total_seconds,
            total_plays,
            unique_tracks,
            unique_artists,
            has_any_plays,
            has_podcasts,
            hidden_podcasts,
            earlier_seconds,
            bars,
            hour_bars,
            top_tracks,
            top_artists,
            top_albums,
        })
    }

    // -----------------------------------------------------------------------
    // Lyrics Cache (`lyrics_cache`)
    // -----------------------------------------------------------------------

    /// Returns cached lyrics, their persisted sync offset (in seconds) and when they were saved
    /// (`updated_at_ms`) for `video_id`, if present.
    pub fn get_cached_lyrics(&self, video_id: &str) -> CoreResult<Option<(Lyrics, f64, i64)>> {
        let row: Option<(Option<String>, f64, i64)> = {
            let conn = self.lock()?;
            conn.query_row(
                "SELECT lyrics_json, offset_secs, updated_at_ms FROM lyrics_cache WHERE video_id = ?1",
                params![video_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
        };

        match row {
            Some((Some(raw), offset_secs, saved_at_ms)) => {
                let lyrics: Lyrics = serde_json::from_str(&raw)?;
                Ok(Some((lyrics, sanitize_offset(offset_secs), saved_at_ms)))
            }
            _ => Ok(None),
        }
    }

    /// Upserts cached lyrics for `video_id` while preserving any previously saved `offset_secs`.
    pub fn save_cached_lyrics(&self, video_id: &str, lyrics: &Lyrics) -> CoreResult<()> {
        let lyrics_json = serde_json::to_string(lyrics)?;
        let now_ms = current_epoch_ms();
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO lyrics_cache (video_id, lyrics_json, offset_secs, updated_at_ms)
             VALUES (?1, ?2, 0.0, ?3)
             ON CONFLICT(video_id) DO UPDATE SET
                 lyrics_json = excluded.lyrics_json,
                 updated_at_ms = excluded.updated_at_ms",
            params![video_id, lyrics_json, now_ms],
        )?;
        Ok(())
    }

    /// Saves a manual lyrics timing offset (in seconds) for `video_id`, preserving cached lyrics if any.
    pub fn set_lyrics_offset(&self, video_id: &str, offset_secs: f64) -> CoreResult<()> {
        let clean_offset = sanitize_offset(offset_secs);
        let now_ms = current_epoch_ms();
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO lyrics_cache (video_id, lyrics_json, offset_secs, updated_at_ms)
             VALUES (?1, NULL, ?2, ?3)
             ON CONFLICT(video_id) DO UPDATE SET
                 offset_secs = excluded.offset_secs,
                 updated_at_ms = excluded.updated_at_ms",
            params![video_id, clean_offset, now_ms],
        )?;
        Ok(())
    }

    /// Returns the persisted lyrics timing offset (in seconds) for `video_id`, defaulting to `0.0`.
    pub fn get_lyrics_offset(&self, video_id: &str) -> CoreResult<f64> {
        let conn = self.lock()?;
        let offset: Option<f64> = conn
            .query_row(
                "SELECT offset_secs FROM lyrics_cache WHERE video_id = ?1",
                params![video_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(offset.map_or(0.0, sanitize_offset))
    }

    // -----------------------------------------------------------------------
    // Page Cache (`page_cache` — Atomic LRU)
    // -----------------------------------------------------------------------

    /// Loads a cached page and its `saved_at_ms`, bumping `accessed_at_ms` for LRU recency.
    pub fn get_cached_page(&self, key: &str) -> CoreResult<Option<(Page, i64)>> {
        let row: Option<(String, i64)> = {
            let mut conn = self.lock()?;
            let tx = conn.transaction()?;
            let found: Option<(String, i64)> = tx
                .query_row(
                    "SELECT page_json, saved_at_ms FROM page_cache WHERE cache_key = ?1",
                    params![key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;

            if found.is_some() {
                tx.execute(
                    "UPDATE page_cache
                     SET accessed_at_ms = COALESCE((SELECT MAX(accessed_at_ms) FROM page_cache), 0) + 1
                     WHERE cache_key = ?1",
                    params![key],
                )?;
            }
            tx.commit()?;
            found
        };

        match row {
            Some((raw, saved_at_ms)) => {
                let page: Page = serde_json::from_str(&raw)?;
                // Earlier versions kept the answers that had no page in them. A search may find nothing
                let is_page = !key.starts_with("browse:") || page != Page::default();
                Ok(is_page.then_some((page, saved_at_ms)))
            }
            None => Ok(None),
        }
    }

    /// Atomically upserts a cached page and evicts least-recently-accessed entries beyond `MAX_CACHED_PAGES`.
    pub fn save_cached_page(&self, key: &str, page: &Page, now_ms: i64) -> CoreResult<()> {
        let page_json = serde_json::to_string(page)?;
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO page_cache (cache_key, page_json, saved_at_ms, accessed_at_ms)
             VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT(cache_key) DO UPDATE SET
                 page_json = excluded.page_json,
                 saved_at_ms = excluded.saved_at_ms,
                 accessed_at_ms = excluded.accessed_at_ms",
            params![key, page_json, now_ms],
        )?;
        tx.execute(
            "DELETE FROM page_cache
             WHERE cache_key IN (
                 SELECT cache_key FROM page_cache
                 ORDER BY accessed_at_ms DESC, rowid DESC
                 LIMIT -1 OFFSET ?1
             )",
            params![MAX_CACHED_PAGES as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Clears all cached catalog pages (e.g. on account sign-in or sign-out).
    pub fn clear_page_cache(&self) -> CoreResult<()> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM page_cache", [])?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Sidebar Pins (`pins`)
    // -----------------------------------------------------------------------

    /// Lists all sidebar pins ordered by `position ASC`.
    pub fn list_pins(&self) -> CoreResult<Vec<PinnedItem>> {
        let raw_rows: Vec<RawPinRow> = {
            let conn = self.lock()?;
            let mut stmt = conn.prepare(
                "SELECT id, kind, title, subtitle, thumb, browse, playlist_id
                 FROM pins
                 ORDER BY position ASC, rowid ASC",
            )?;
            let mapped = stmt.query_map([], |r| {
                Ok(RawPinRow {
                    id: r.get(0)?,
                    kind_json: r.get(1)?,
                    title: r.get(2)?,
                    subtitle: r.get(3)?,
                    thumb: r.get(4)?,
                    browse_json: r.get(5)?,
                    playlist_id: r.get(6)?,
                })
            })?;
            mapped.collect::<Result<Vec<_>, _>>()?
        };

        let mut pins = Vec::with_capacity(raw_rows.len());
        for raw in raw_rows {
            let kind: ItemKind = serde_json::from_str(&raw.kind_json)?;
            let browse: BrowseTarget = serde_json::from_str(&raw.browse_json)?;
            pins.push(PinnedItem {
                id: raw.id,
                kind,
                title: raw.title,
                subtitle: raw.subtitle,
                thumb: raw.thumb,
                browse,
                playlist_id: raw.playlist_id,
            });
        }
        Ok(pins)
    }

    /// A new pin goes on top, and one that is known stays where it is.
    pub fn add_pin(&self, pin: &PinnedItem) -> CoreResult<()> {
        let kind_json = serde_json::to_string(&pin.kind)?;
        let browse_json = serde_json::to_string(&pin.browse)?;
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO pins (id, kind, title, subtitle, thumb, browse, playlist_id, position)
             VALUES (
                 ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                 COALESCE((SELECT MIN(position) - 1 FROM pins), 0)
             )
             ON CONFLICT(id) DO UPDATE SET
                 kind = excluded.kind,
                 title = excluded.title,
                 subtitle = excluded.subtitle,
                 thumb = excluded.thumb,
                 browse = excluded.browse,
                 playlist_id = excluded.playlist_id",
            params![
                pin.id,
                kind_json,
                pin.title,
                pin.subtitle,
                pin.thumb,
                browse_json,
                pin.playlist_id,
            ],
        )?;
        tx.execute(
            "DELETE FROM pins WHERE id NOT IN (
                 SELECT id FROM pins ORDER BY position ASC, rowid ASC LIMIT ?1
             )",
            params![MOST_PINS],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Removes a pin by `id`, returning `true` if a row was deleted.
    pub fn remove_pin(&self, id: &str) -> CoreResult<bool> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let removed = tx.execute("DELETE FROM pins WHERE id = ?1", params![id])?;
        if removed > 0 {
            let ids: Vec<String> = {
                let mut stmt =
                    tx.prepare("SELECT id FROM pins ORDER BY position ASC, rowid ASC")?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            for (idx, pin_id) in ids.iter().enumerate() {
                tx.execute(
                    "UPDATE pins SET position = ?1 WHERE id = ?2",
                    params![idx as i64, pin_id],
                )?;
            }
        }
        tx.commit()?;
        Ok(removed > 0)
    }

    /// Returns `true` if an item with `id` is currently pinned.
    pub fn is_pinned(&self, id: &str) -> CoreResult<bool> {
        let conn = self.lock()?;
        let exists: i64 = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pins WHERE id = ?1)",
            params![id],
            |r| r.get(0),
        )?;
        Ok(exists != 0)
    }

    // -----------------------------------------------------------------------
    // Search History (`search_history`)
    // -----------------------------------------------------------------------

    /// Lists up to `limit` most recent search queries, ordered newest first.
    pub fn list_search_history(&self, limit: usize) -> CoreResult<Vec<String>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT query FROM search_history
             ORDER BY last_used_ms DESC, rowid DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Records a search query (trimmed; empty ignored), deduplicating case-insensitively and capping at 40 entries.
    pub fn record_search(&self, query: &str, now_ms: i64) -> CoreResult<()> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let key = trimmed.to_lowercase();

        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO search_history (query_key, query, last_used_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(query_key) DO UPDATE SET
                 query = excluded.query,
                 last_used_ms = excluded.last_used_ms",
            params![key, trimmed, now_ms],
        )?;
        tx.execute(
            "DELETE FROM search_history
             WHERE query_key IN (
                 SELECT query_key FROM search_history
                 ORDER BY last_used_ms DESC, rowid DESC
                 LIMIT -1 OFFSET ?1
             )",
            params![MAX_SEARCH_HISTORY as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Removes a single search query from history (matched trimmed and case-insensitively).
    pub fn remove_search(&self, query: &str) -> CoreResult<()> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let key = trimmed.to_lowercase();
        let conn = self.lock()?;
        conn.execute(
            "DELETE FROM search_history WHERE query_key = ?1",
            params![key],
        )?;
        Ok(())
    }

    /// Removes all entries from search history.
    pub fn clear_search_history(&self) -> CoreResult<()> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM search_history", [])?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // EQ Presets (`eq_presets` + Built-ins)
    // -----------------------------------------------------------------------

    /// Lists all built-in EQ presets followed by any user-defined custom presets stored in SQLite.
    pub fn list_eq_presets(&self) -> CoreResult<Vec<EqPreset>> {
        let custom_rows: Vec<(String, String, String)> = {
            let conn = self.lock()?;
            let mut stmt =
                conn.prepare("SELECT id, name, gains_json FROM eq_presets ORDER BY rowid ASC")?;
            let mapped = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            mapped.collect::<Result<Vec<_>, _>>()?
        };

        let mut presets = builtin_eq_presets();
        for (id, name, gains_json) in custom_rows {
            let gains: [f32; EQ_FREQUENCIES.len()] = serde_json::from_str(&gains_json)?;
            presets.push(EqPreset {
                id,
                name,
                gains,
                custom: true,
            });
        }
        Ok(presets)
    }

    /// Saves or updates a user-defined custom EQ preset in SQLite.
    pub fn save_custom_eq_preset(&self, preset: &EqPreset) -> CoreResult<()> {
        if preset.id.trim().is_empty() {
            return Err(CoreError::Config(
                "custom EQ preset id must not be empty".into(),
            ));
        }
        if builtin_eq_presets().iter().any(|b| b.id == preset.id) {
            return Err(CoreError::Config(format!(
                "cannot overwrite built-in EQ preset '{}'",
                preset.id
            )));
        }

        let clean_gains: [f32; EQ_FREQUENCIES.len()] =
            std::array::from_fn(|i| sanitize_gain(preset.gains[i]));
        let gains_json = serde_json::to_string(&clean_gains)?;
        let now_ms = current_epoch_ms();

        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO eq_presets (id, name, gains_json, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name,
                 gains_json = excluded.gains_json,
                 updated_at_ms = excluded.updated_at_ms",
            params![preset.id, preset.name, gains_json, now_ms],
        )?;
        Ok(())
    }

    /// Deletes a user-defined custom EQ preset by `id`. Built-in presets are unaffected.
    pub fn delete_custom_eq_preset(&self, id: &str) -> CoreResult<()> {
        let conn = self.lock()?;
        conn.execute("DELETE FROM eq_presets WHERE id = ?1", params![id])?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Downloads Persistence (`downloaded_tracks` & `downloaded_collections`)
    // -----------------------------------------------------------------------

    /// Loads all persisted downloaded tracks and collections from SQLite.
    pub fn load_downloads(
        &self,
    ) -> CoreResult<(
        HashMap<String, DownloadedTrack>,
        HashMap<String, DownloadedCollection>,
    )> {
        let (raw_tracks, raw_collections) = {
            let conn = self.lock()?;

            let mut track_stmt = conn.prepare(
                "SELECT video_id, title, artists_json, album_json, duration_seconds,
                        duration_text, file, cover, size_bytes, format, bitrate_kbps,
                        added_at_ms, collection_ids
                 FROM downloaded_tracks",
            )?;
            let raw_tracks = track_stmt
                .query_map([], |r| {
                    Ok(RawDownloadedTrack {
                        video_id: r.get(0)?,
                        title: r.get(1)?,
                        artists_json: r.get(2)?,
                        album_json: r.get(3)?,
                        duration_seconds: r.get(4)?,
                        duration_text: r.get(5)?,
                        file: r.get(6)?,
                        cover: r.get(7)?,
                        size_bytes: r.get(8)?,
                        format: r.get(9)?,
                        bitrate_kbps: r.get(10)?,
                        added_at_ms: r.get(11)?,
                        collection_ids_json: r.get(12)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;

            let mut col_stmt = conn.prepare(
                "SELECT id, playlist_id, kind, title, subtitle, cover,
                        track_ids, added_at_ms, updated_at_ms
                 FROM downloaded_collections",
            )?;
            let raw_collections = col_stmt
                .query_map([], |r| {
                    Ok(RawDownloadedCollection {
                        id: r.get(0)?,
                        playlist_id: r.get(1)?,
                        kind_json: r.get(2)?,
                        title: r.get(3)?,
                        subtitle: r.get(4)?,
                        cover: r.get(5)?,
                        track_ids_json: r.get(6)?,
                        added_at_ms: r.get(7)?,
                        updated_at_ms: r.get(8)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;

            (raw_tracks, raw_collections)
        };

        let mut tracks = HashMap::with_capacity(raw_tracks.len());
        for raw in raw_tracks {
            let artists: Vec<Link> = serde_json::from_str(&raw.artists_json)?;
            let album: Option<Link> = raw
                .album_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?;
            let collection_ids: Vec<String> = serde_json::from_str(&raw.collection_ids_json)?;

            let track = DownloadedTrack {
                video_id: raw.video_id.clone(),
                title: raw.title,
                artists,
                album,
                duration_seconds: u32::try_from(raw.duration_seconds).unwrap_or(0),
                duration_text: raw.duration_text,
                file: raw.file,
                cover: raw.cover,
                size_bytes: u64::try_from(raw.size_bytes).unwrap_or(0),
                format: raw.format,
                bitrate_kbps: raw.bitrate_kbps.and_then(|v| u32::try_from(v).ok()),
                added_at_ms: raw.added_at_ms,
                collection_ids,
            };
            tracks.insert(raw.video_id, track);
        }

        let mut collections = HashMap::with_capacity(raw_collections.len());
        for raw in raw_collections {
            let kind: ItemKind = serde_json::from_str(&raw.kind_json)?;
            let track_ids: Vec<String> = serde_json::from_str(&raw.track_ids_json)?;

            let col = DownloadedCollection {
                id: raw.id.clone(),
                playlist_id: raw.playlist_id,
                kind,
                title: raw.title,
                subtitle: raw.subtitle,
                cover: raw.cover,
                track_ids,
                added_at_ms: raw.added_at_ms,
                updated_at_ms: raw.updated_at_ms,
            };
            collections.insert(raw.id, col);
        }

        Ok((tracks, collections))
    }

    /// Inserts or updates a downloaded track record.
    pub fn upsert_downloaded_track(&self, track: &DownloadedTrack) -> CoreResult<()> {
        let artists_json = serde_json::to_string(&track.artists)?;
        let album_json = track
            .album
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let collection_ids_json = serde_json::to_string(&track.collection_ids)?;
        let size_bytes = track.size_bytes.min(i64::MAX as u64) as i64;
        let bitrate_kbps = track.bitrate_kbps.map(i64::from);

        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO downloaded_tracks (
                video_id, title, artists_json, album_json, duration_seconds,
                duration_text, file, cover, size_bytes, format, bitrate_kbps,
                added_at_ms, collection_ids
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(video_id) DO UPDATE SET
                title = excluded.title,
                artists_json = excluded.artists_json,
                album_json = excluded.album_json,
                duration_seconds = excluded.duration_seconds,
                duration_text = excluded.duration_text,
                file = excluded.file,
                cover = excluded.cover,
                size_bytes = excluded.size_bytes,
                format = excluded.format,
                bitrate_kbps = excluded.bitrate_kbps,
                added_at_ms = excluded.added_at_ms,
                collection_ids = excluded.collection_ids",
            params![
                track.video_id,
                track.title,
                artists_json,
                album_json,
                i64::from(track.duration_seconds),
                track.duration_text,
                track.file,
                track.cover,
                size_bytes,
                track.format,
                bitrate_kbps,
                track.added_at_ms,
                collection_ids_json,
            ],
        )?;
        Ok(())
    }

    /// Removes a downloaded track record by `video_id`.
    pub fn delete_downloaded_track(&self, video_id: &str) -> CoreResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "DELETE FROM downloaded_tracks WHERE video_id = ?1",
            params![video_id],
        )?;
        Ok(())
    }

    /// Inserts or updates a downloaded collection record.
    pub fn upsert_downloaded_collection(&self, col: &DownloadedCollection) -> CoreResult<()> {
        let kind_json = serde_json::to_string(&col.kind)?;
        let track_ids_json = serde_json::to_string(&col.track_ids)?;

        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO downloaded_collections (
                id, playlist_id, kind, title, subtitle, cover,
                track_ids, added_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                playlist_id = excluded.playlist_id,
                kind = excluded.kind,
                title = excluded.title,
                subtitle = excluded.subtitle,
                cover = excluded.cover,
                track_ids = excluded.track_ids,
                added_at_ms = excluded.added_at_ms,
                updated_at_ms = excluded.updated_at_ms",
            params![
                col.id,
                col.playlist_id,
                kind_json,
                col.title,
                col.subtitle,
                col.cover,
                track_ids_json,
                col.added_at_ms,
                col.updated_at_ms,
            ],
        )?;
        Ok(())
    }

    /// Removes a downloaded collection record by `id`.
    pub fn delete_downloaded_collection(&self, id: &str) -> CoreResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "DELETE FROM downloaded_collections WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Internal Helpers
// ---------------------------------------------------------------------------

struct RawPinRow {
    id: String,
    kind_json: String,
    title: String,
    subtitle: String,
    thumb: Option<String>,
    browse_json: String,
    playlist_id: Option<String>,
}

struct RawPlayRow {
    at_ms: i64,
    video_id: String,
    title: String,
    artists_json: String,
    album_json: Option<String>,
    thumb: Option<String>,
    seconds: i64,
}

struct RawDownloadedTrack {
    video_id: String,
    title: String,
    artists_json: String,
    album_json: Option<String>,
    duration_seconds: i64,
    duration_text: String,
    file: String,
    cover: Option<String>,
    size_bytes: i64,
    format: String,
    bitrate_kbps: Option<i64>,
    added_at_ms: i64,
    collection_ids_json: String,
}

struct RawDownloadedCollection {
    id: String,
    playlist_id: Option<String>,
    kind_json: String,
    title: String,
    subtitle: String,
    cover: Option<String>,
    track_ids_json: String,
    added_at_ms: i64,
    updated_at_ms: i64,
}

struct LoadedPlayRow {
    at_ms: i64,
    video_id: String,
    title: String,
    artists: Vec<Link>,
    album: Option<Link>,
    thumb: Option<String>,
    seconds: u32,
}

#[derive(Debug, Clone, Copy)]
enum RangeWindow {
    Daily {
        start_date: NaiveDate,
        days: usize,
        start_ms: i64,
        end_ms: i64,
    },
    Monthly {
        start_ym: i32,
        months: usize,
        start_ms: i64,
        end_ms: i64,
    },
    AllTime,
}

impl RangeWindow {
    fn bounds(self) -> Option<(i64, i64)> {
        match self {
            Self::Daily {
                start_ms, end_ms, ..
            }
            | Self::Monthly {
                start_ms, end_ms, ..
            } => Some((start_ms, end_ms)),
            Self::AllTime => None,
        }
    }

    /// The stretch of the same length right before this one.
    fn bounds_before(self) -> Option<(i64, i64)> {
        match self {
            Self::Daily {
                start_ms, end_ms, ..
            } => Some((2 * start_ms - end_ms, start_ms)),
            Self::Monthly {
                start_ym,
                months,
                start_ms,
                ..
            } => Some((ym_start_utc_ms(start_ym - months as i32), start_ms)),
            Self::AllTime => None,
        }
    }
}

fn load_play_rows(
    conn: &Connection,
    bounds: Option<(i64, i64)>,
    include_podcasts: bool,
) -> CoreResult<Vec<LoadedPlayRow>> {
    let raw_rows: Vec<RawPlayRow> = match (bounds, include_podcasts) {
        (Some((start_ms, end_ms)), true) => {
            let mut stmt = conn.prepare(
                "SELECT at_ms, video_id, title, artists, album, thumb, seconds
                 FROM plays
                 WHERE at_ms >= ?1 AND at_ms < ?2
                 ORDER BY at_ms ASC, id ASC",
            )?;
            let mapped = stmt.query_map(params![start_ms, end_ms], map_raw_play_row)?;
            mapped.collect::<Result<Vec<_>, _>>()?
        }
        (Some((start_ms, end_ms)), false) => {
            let mut stmt = conn.prepare(
                "SELECT at_ms, video_id, title, artists, album, thumb, seconds
                 FROM plays
                 WHERE is_podcast = 0 AND at_ms >= ?1 AND at_ms < ?2
                 ORDER BY at_ms ASC, id ASC",
            )?;
            let mapped = stmt.query_map(params![start_ms, end_ms], map_raw_play_row)?;
            mapped.collect::<Result<Vec<_>, _>>()?
        }
        (None, true) => {
            let mut stmt = conn.prepare(
                "SELECT at_ms, video_id, title, artists, album, thumb, seconds
                 FROM plays
                 ORDER BY at_ms ASC, id ASC",
            )?;
            let mapped = stmt.query_map([], map_raw_play_row)?;
            mapped.collect::<Result<Vec<_>, _>>()?
        }
        (None, false) => {
            let mut stmt = conn.prepare(
                "SELECT at_ms, video_id, title, artists, album, thumb, seconds
                 FROM plays
                 WHERE is_podcast = 0
                 ORDER BY at_ms ASC, id ASC",
            )?;
            let mapped = stmt.query_map([], map_raw_play_row)?;
            mapped.collect::<Result<Vec<_>, _>>()?
        }
    };

    let mut parsed = Vec::with_capacity(raw_rows.len());
    for raw in raw_rows {
        // A play still counts when its artists or its album cannot be read
        let artists: Vec<Link> = serde_json::from_str(&raw.artists_json).unwrap_or_default();
        let album: Option<Link> = raw
            .album_json
            .as_deref()
            .and_then(|album| serde_json::from_str(album).ok());
        parsed.push(LoadedPlayRow {
            at_ms: raw.at_ms,
            video_id: raw.video_id,
            title: raw.title,
            artists,
            album,
            thumb: raw.thumb,
            seconds: u32::try_from(raw.seconds).unwrap_or(0),
        });
    }
    Ok(parsed)
}

fn map_raw_play_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawPlayRow> {
    Ok(RawPlayRow {
        at_ms: row.get(0)?,
        video_id: row.get(1)?,
        title: row.get(2)?,
        artists_json: row.get(3)?,
        album_json: row.get(4)?,
        thumb: row.get(5)?,
        seconds: row.get(6)?,
    })
}

fn compute_range_window(range: StatsRange, today: NaiveDate) -> RangeWindow {
    match range {
        StatsRange::Week => {
            let start_date = today - Duration::days(6);
            let end_date = today + Duration::days(1);
            RangeWindow::Daily {
                start_date,
                days: 7,
                start_ms: date_start_utc_ms(start_date),
                end_ms: date_start_utc_ms(end_date),
            }
        }
        StatsRange::Month => {
            let start_date = today - Duration::days(29);
            let end_date = today + Duration::days(1);
            RangeWindow::Daily {
                start_date,
                days: 30,
                start_ms: date_start_utc_ms(start_date),
                end_ms: date_start_utc_ms(end_date),
            }
        }
        StatsRange::Year => {
            let end_ym = ym_index(today.year(), today.month());
            let start_ym = end_ym - 11;
            RangeWindow::Monthly {
                start_ym,
                months: 12,
                start_ms: ym_start_utc_ms(start_ym),
                end_ms: ym_start_utc_ms(end_ym + 1),
            }
        }
        StatsRange::All => RangeWindow::AllTime,
    }
}

fn build_bars(
    window: RangeWindow,
    range: StatsRange,
    today: NaiveDate,
    min_play_ym: Option<i32>,
    max_play_ym: Option<i32>,
    bucket_seconds: &HashMap<i64, u64>,
) -> Vec<BarPoint> {
    match window {
        RangeWindow::Daily {
            start_date, days, ..
        } => {
            let mut bars = Vec::with_capacity(days);
            for i in 0..days {
                let date = start_date + Duration::days(i as i64);
                let seconds = bucket_seconds.get(&(i as i64)).copied().unwrap_or(0);
                let key = date.format("%Y-%m-%d").to_string();
                let label = match range {
                    StatsRange::Week => date.format("%a").to_string(),
                    _ if i % 5 == 4 => date.format("%-d").to_string(),
                    _ => String::new(),
                };
                let tooltip = date.format("%A %-d %B").to_string();
                bars.push(BarPoint {
                    key,
                    label,
                    tooltip,
                    seconds,
                });
            }
            bars
        }
        RangeWindow::Monthly {
            start_ym, months, ..
        } => {
            let mut bars = Vec::with_capacity(months);
            for i in 0..months {
                let ym = start_ym + i as i32;
                let (year, month) = from_ym_index(ym);
                let seconds = bucket_seconds.get(&(i as i64)).copied().unwrap_or(0);
                let key = format!("{year:04}-{month:02}");
                let label = short_month_name(month).to_string();
                let tooltip = format!("{} {year}", full_month_name(month));
                bars.push(BarPoint {
                    key,
                    label,
                    tooltip,
                    seconds,
                });
            }
            bars
        }
        RangeWindow::AllTime => {
            let Some(first_ym) = min_play_ym else {
                return Vec::new();
            };
            let current_ym = ym_index(today.year(), today.month());
            let last_ym = max_play_ym.map_or(current_ym, |m| m.max(current_ym));
            let count = (last_ym - first_ym + 1).max(0) as usize;
            let spans_multiple_years = from_ym_index(first_ym).0 != from_ym_index(last_ym).0;

            let mut bars = Vec::with_capacity(count);
            for offset in 0..count {
                let ym = first_ym + offset as i32;
                let (year, month) = from_ym_index(ym);
                let seconds = bucket_seconds.get(&i64::from(ym)).copied().unwrap_or(0);
                let key = format!("{year:04}-{month:02}");
                let label = if spans_multiple_years && (offset == 0 || month == 1) {
                    format!("{} '{:02}", short_month_name(month), year.rem_euclid(100))
                } else {
                    short_month_name(month).to_string()
                };
                let tooltip = format!("{} {year}", full_month_name(month));
                bars.push(BarPoint {
                    key,
                    label,
                    tooltip,
                    seconds,
                });
            }
            bars
        }
    }
}

fn build_hour_bars(hour_seconds: &[u64; 24]) -> Vec<BarPoint> {
    hour_seconds
        .iter()
        .enumerate()
        .map(|(h, &seconds)| BarPoint {
            key: format!("{h:02}"),
            label: if h % 6 == 0 {
                format!("{h:02}:00")
            } else {
                String::new()
            },
            tooltip: format!("{h:02}:00 to {:02}:00", (h + 1) % 24),
            seconds,
        })
        .collect()
}

struct TrackAccumulator {
    title: String,
    artists: Vec<Link>,
    album: Option<Link>,
    thumb: Option<String>,
    plays: u32,
    seconds: u64,
    last_at_ms: i64,
}

impl TrackAccumulator {
    fn new(row: &LoadedPlayRow, secs: u64) -> Self {
        Self {
            title: row.title.clone(),
            artists: row.artists.clone(),
            album: row.album.clone(),
            thumb: row.thumb.clone(),
            plays: 1,
            seconds: secs,
            last_at_ms: row.at_ms,
        }
    }

    fn add(&mut self, row: &LoadedPlayRow, secs: u64) {
        self.plays = self.plays.saturating_add(1);
        self.seconds = self.seconds.saturating_add(secs);
        if row.at_ms >= self.last_at_ms {
            self.last_at_ms = row.at_ms;
            if !row.title.is_empty() {
                self.title = row.title.clone();
            }
            if !row.artists.is_empty() {
                self.artists = row.artists.clone();
            }
            if row.album.is_some() {
                self.album = row.album.clone();
            }
            if row.thumb.is_some() {
                self.thumb = row.thumb.clone();
            }
        } else if self.thumb.is_none() && row.thumb.is_some() {
            self.thumb = row.thumb.clone();
        }
    }

    fn into_ranked(self, video_id: String) -> RankedItem {
        let subtitle = join_artist_names(&self.artists);
        RankedItem {
            key: video_id.clone(),
            title: self.title,
            subtitle,
            thumb: self.thumb,
            plays: self.plays,
            seconds: self.seconds,
            video_id: Some(video_id),
            browse: None,
            artists: self.artists,
            album: self.album,
        }
    }
}

struct ArtistAccumulator {
    name: String,
    browse: Option<BrowseTarget>,
    thumb: Option<String>,
    track_ids: HashSet<String>,
    plays: u32,
    seconds: u64,
    last_at_ms: i64,
}

impl ArtistAccumulator {
    fn new(artist: &Link, row: &LoadedPlayRow, secs: u64) -> Self {
        let mut track_ids = HashSet::new();
        track_ids.insert(row.video_id.clone());
        Self {
            name: artist.text.clone(),
            browse: artist.browse.clone(),
            thumb: row.thumb.clone(),
            track_ids,
            plays: 1,
            seconds: secs,
            last_at_ms: row.at_ms,
        }
    }

    fn add(&mut self, artist: &Link, row: &LoadedPlayRow, secs: u64) {
        self.plays = self.plays.saturating_add(1);
        self.seconds = self.seconds.saturating_add(secs);
        self.track_ids.insert(row.video_id.clone());
        if row.at_ms >= self.last_at_ms {
            self.last_at_ms = row.at_ms;
            if !artist.text.trim().is_empty() {
                self.name = artist.text.clone();
            }
            if artist.browse.is_some() {
                self.browse = artist.browse.clone();
            }
            if row.thumb.is_some() {
                self.thumb = row.thumb.clone();
            }
        } else {
            if self.browse.is_none() && artist.browse.is_some() {
                self.browse = artist.browse.clone();
            }
            if self.thumb.is_none() && row.thumb.is_some() {
                self.thumb = row.thumb.clone();
            }
        }
    }

    fn into_ranked(self, key: String) -> RankedItem {
        let track_count = self.track_ids.len();
        let subtitle = if track_count == 1 {
            "1 track".to_string()
        } else {
            format!("{track_count} tracks")
        };
        let artist_link = Link {
            text: self.name.clone(),
            browse: self.browse.clone(),
        };
        RankedItem {
            key,
            title: self.name,
            subtitle,
            thumb: self.thumb,
            plays: self.plays,
            seconds: self.seconds,
            video_id: None,
            browse: self.browse,
            artists: vec![artist_link],
            album: None,
        }
    }
}

struct AlbumAccumulator {
    title: String,
    browse: Option<BrowseTarget>,
    artists: Vec<Link>,
    thumb: Option<String>,
    plays: u32,
    seconds: u64,
    last_at_ms: i64,
}

impl AlbumAccumulator {
    fn new(album: &Link, row: &LoadedPlayRow, secs: u64) -> Self {
        Self {
            title: album.text.clone(),
            browse: album.browse.clone(),
            artists: row.artists.clone(),
            thumb: row.thumb.clone(),
            plays: 1,
            seconds: secs,
            last_at_ms: row.at_ms,
        }
    }

    fn add(&mut self, album: &Link, row: &LoadedPlayRow, secs: u64) {
        self.plays = self.plays.saturating_add(1);
        self.seconds = self.seconds.saturating_add(secs);
        if row.at_ms >= self.last_at_ms {
            self.last_at_ms = row.at_ms;
            if !album.text.trim().is_empty() {
                self.title = album.text.clone();
            }
            if album.browse.is_some() {
                self.browse = album.browse.clone();
            }
            if !row.artists.is_empty() {
                self.artists = row.artists.clone();
            }
            if row.thumb.is_some() {
                self.thumb = row.thumb.clone();
            }
        } else {
            if self.browse.is_none() && album.browse.is_some() {
                self.browse = album.browse.clone();
            }
            if self.thumb.is_none() && row.thumb.is_some() {
                self.thumb = row.thumb.clone();
            }
        }
    }

    fn into_ranked(self, key: String) -> RankedItem {
        let subtitle = join_artist_names(&self.artists);
        let album_link = Link {
            text: self.title.clone(),
            browse: self.browse.clone(),
        };
        RankedItem {
            key,
            title: self.title,
            subtitle,
            thumb: self.thumb,
            plays: self.plays,
            seconds: self.seconds,
            video_id: None,
            browse: self.browse,
            artists: self.artists,
            album: Some(album_link),
        }
    }
}

/// The highest `score` first, then whatever was played last.
fn rank_and_take(
    mut items: Vec<(i64, RankedItem)>,
    score: impl Fn(&RankedItem) -> (u64, u64),
    limit: usize,
) -> Vec<RankedItem> {
    items.sort_by(|(a_recency, a), (b_recency, b)| {
        score(b)
            .cmp(&score(a))
            .then_with(|| b_recency.cmp(a_recency))
            .then_with(|| a.key.cmp(&b.key))
    });
    items.truncate(limit);
    items.into_iter().map(|(_, item)| item).collect()
}

fn normalize_artist_key(artist: &Link) -> Option<String> {
    if let Some(browse) = &artist.browse {
        let id = browse.id.trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    let name = artist.text.trim();
    if name.is_empty() {
        return None;
    }
    Some(format!("name:{}", name.to_lowercase()))
}

fn normalize_album_key(album: &Link, artists: &[Link]) -> Option<String> {
    if let Some(browse) = &album.browse {
        let id = browse.id.trim();
        if !id.is_empty() {
            return Some(id.to_string());
        }
    }
    let title = album.text.trim();
    if title.is_empty() {
        return None;
    }
    let primary_artist = artists
        .first()
        .map(|a| a.text.trim().to_lowercase())
        .unwrap_or_default();
    Some(format!("name:{}::{primary_artist}", title.to_lowercase()))
}

fn join_artist_names(artists: &[Link]) -> String {
    artists
        .iter()
        .map(|a| a.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn current_epoch_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn millis_to_utc(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap_or(DateTime::UNIX_EPOCH)
}

fn date_start_utc_ms(date: NaiveDate) -> i64 {
    date.and_hms_opt(0, 0, 0)
        .map(|dt| dt.and_utc().timestamp_millis())
        .unwrap_or(0)
}

fn ym_index(year: i32, month: u32) -> i32 {
    year * 12 + (month as i32 - 1)
}

fn from_ym_index(idx: i32) -> (i32, u32) {
    let year = idx.div_euclid(12);
    let month = (idx.rem_euclid(12) + 1) as u32;
    (year, month)
}

fn ym_start_utc_ms(ym: i32) -> i64 {
    let (year, month) = from_ym_index(ym);
    NaiveDate::from_ymd_opt(year, month, 1)
        .map(date_start_utc_ms)
        .unwrap_or(0)
}

fn short_month_name(month: u32) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "",
    }
}

fn full_month_name(month: u32) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    }
}

fn sanitize_offset(offset_secs: f64) -> f64 {
    if offset_secs.is_finite() {
        offset_secs
    } else {
        0.0
    }
}

fn sanitize_gain(gain_db: f32) -> f32 {
    if gain_db.is_finite() { gain_db } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Chip, Header, LyricLine, Section, SectionLayout};
    use chrono::TimeZone;

    fn utc_ms(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32, ms: u32) -> i64 {
        Utc.with_ymd_and_hms(year, month, day, hour, min, sec)
            .single()
            .expect("valid UTC timestamp")
            .timestamp_millis()
            + i64::from(ms)
    }

    fn artist_link(id: &str, name: &str) -> Link {
        Link {
            text: name.to_string(),
            browse: Some(BrowseTarget {
                id: id.to_string(),
                params: None,
                kind: Some(ItemKind::Artist),
            }),
        }
    }

    fn album_link(id: &str, title: &str) -> Link {
        Link {
            text: title.to_string(),
            browse: Some(BrowseTarget {
                id: id.to_string(),
                params: None,
                kind: Some(ItemKind::Album),
            }),
        }
    }

    fn make_play(
        at_ms: i64,
        video_id: &str,
        title: &str,
        artist: (&str, &str),
        album: Option<(&str, &str)>,
        seconds: u32,
        is_podcast: bool,
    ) -> PlayRecord {
        PlayRecord {
            at_ms,
            video_id: video_id.to_string(),
            title: title.to_string(),
            artists: vec![artist_link(artist.0, artist.1)],
            album: album.map(|(id, name)| album_link(id, name)),
            thumb: Some(format!("https://img.example/{video_id}.jpg")),
            seconds,
            is_podcast,
            playlist_id: None,
            channel_id: Some(artist.0.to_string()),
        }
    }

    fn sample_page(title: &str) -> Page {
        Page {
            header: Some(Header {
                kind: ItemKind::Playlist,
                title: title.to_string(),
                subtitle: Some("Subtitle".into()),
                description: None,
                by: vec![],
                by_thumbs: vec![],
                facts: vec!["10 songs".into()],
                thumbs: vec![],
                playlist_id: Some("PL123".into()),
                play: None,
                shuffle: None,
                radio: None,
                editable: false,
                saved: Some(true),
                channel: None,
            }),
            chips: vec![Chip {
                text: "Focus".into(),
                selected: true,
                browse: BrowseTarget {
                    id: "FEmusic_home".into(),
                    params: Some("p1".into()),
                    kind: Some(ItemKind::Mood),
                },
            }],
            sections: vec![Section {
                key: "sec-1".into(),
                title: Some("Featured".into()),
                strapline: None,
                text: None,
                layout: SectionLayout::Cards,
                items: vec![],
                more: None,
                continuation: None,
            }],
            continuation: Some("cont-token".into()),
        }
    }

    fn place(id: &str, position_secs: f64, duration_secs: f64) -> Place {
        Place {
            video_id: id.to_owned(),
            position_secs,
            duration_secs,
        }
    }

    fn sample_pin(id: &str, title: &str) -> PinnedItem {
        PinnedItem {
            id: id.to_string(),
            kind: ItemKind::Playlist,
            title: title.to_string(),
            subtitle: "Playlist".into(),
            thumb: Some(format!("https://img.example/{id}.png")),
            browse: BrowseTarget {
                id: format!("VL{id}"),
                params: None,
                kind: Some(ItemKind::Playlist),
            },
            playlist_id: Some(id.to_string()),
        }
    }

    #[test]
    fn storage_is_send_sync_clone() {
        fn assert_traits<T: Send + Sync + Clone>() {}
        assert_traits::<Storage>();
    }

    #[test]
    fn file_backed_storage_wal_and_idempotent_reopen() {
        let dir = std::env::temp_dir().join(format!(
            "ytmusic_storage_test_{}_{}",
            std::process::id(),
            current_epoch_ms()
        ));
        let db_path = dir.join("nested").join("ytmusic.sqlite");

        {
            let storage = Storage::open(&db_path).expect("open file-backed db");
            let mode: String = {
                let conn = storage.lock().unwrap();
                conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))
                    .unwrap()
            };
            assert_eq!(mode.to_lowercase(), "wal");
            storage.add_pin(&sample_pin("p1", "Saved Pin")).unwrap();
            assert_eq!(storage.last_place().unwrap(), None);
            storage.keep_place(&place("first", 30.0, 200.0)).unwrap();
            storage.keep_place(&place("last", 61.5, 200.0)).unwrap();
        }

        // Re-opening runs idempotent migrations and preserves existing rows.
        {
            let reopened = Storage::open(&db_path).expect("reopen file-backed db");
            let pins = reopened.list_pins().unwrap();
            assert_eq!(pins.len(), 1);
            assert_eq!(pins[0].id, "p1");
            let last = reopened.last_place().unwrap();
            assert_eq!(last, Some(place("last", 61.5, 200.0)));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_track_that_was_nearly_over_starts_anew() {
        assert_eq!(place("a", 61.5, 200.0).start_secs(), 61.5);
        assert_eq!(place("a", 190.0, 200.0).start_secs(), 190.0);
        assert_eq!(place("a", 190.5, 200.0).start_secs(), 0.0);
        // Nobody knows how long it is
        assert_eq!(place("a", 61.5, 0.0).start_secs(), 0.0);
    }

    #[test]
    fn top_ranked_respects_seconds_plays_recency_and_limit_ten() {
        let storage = Storage::open_in_memory().expect("open in-memory db");
        let now_ms = utc_ms(2026, 6, 15, 12, 0, 0, 0);

        // 12 tracks to verify top-10 truncation and tiebreaking:
        // t_tie_more_plays: 200s across 2 plays (older)
        // t_tie_recent: 200s across 1 play (newer)
        // t_tie_older: 200s across 1 play (older)
        storage
            .record_play(&make_play(
                utc_ms(2026, 6, 10, 10, 0, 0, 0),
                "t_tie_more_plays",
                "More Plays",
                ("a_mp", "Artist MP"),
                Some(("alb_mp", "Album MP")),
                100,
                false,
            ))
            .unwrap();
        storage
            .record_play(&make_play(
                utc_ms(2026, 6, 11, 10, 0, 0, 0),
                "t_tie_more_plays",
                "More Plays",
                ("a_mp", "Artist MP"),
                Some(("alb_mp", "Album MP")),
                100,
                false,
            ))
            .unwrap();
        storage
            .record_play(&make_play(
                utc_ms(2026, 6, 12, 10, 0, 0, 0),
                "t_tie_older",
                "Older Single",
                ("a_os", "Artist OS"),
                Some(("alb_os", "Album OS")),
                200,
                false,
            ))
            .unwrap();
        storage
            .record_play(&make_play(
                utc_ms(2026, 6, 14, 10, 0, 0, 0),
                "t_tie_recent",
                "Recent Single",
                ("a_rs", "Artist RS"),
                Some(("alb_rs", "Album RS")),
                200,
                false,
            ))
            .unwrap();

        for i in 0..9 {
            let vid = format!("t_extra_{i:02}");
            let aid = format!("a_extra_{i:02}");
            let albid = format!("alb_extra_{i:02}");
            storage
                .record_play(&make_play(
                    utc_ms(2026, 6, 13, 10, i, 0, 0),
                    &vid,
                    &vid,
                    (&aid, &aid),
                    Some((&albid, &albid)),
                    50 + i * 10,
                    false,
                ))
                .unwrap();
        }

        let summary = storage
            .listening_summary(StatsRange::Month, false, now_ms)
            .unwrap();
        assert_eq!(summary.unique_tracks, 12);
        assert_eq!(summary.top_tracks.len(), 10);
        assert_eq!(summary.top_artists.len(), 10);
        assert_eq!(summary.top_albums.len(), 10);
        assert_eq!(summary.hour_bars.len(), 24);
        assert_eq!(
            summary.hour_bars.iter().map(|b| b.seconds).sum::<u64>(),
            summary.total_seconds
        );

        // Among the 200s tracks: more plays first, then more recent, then older.
        assert_eq!(summary.top_tracks[0].key, "t_tie_more_plays");
        assert_eq!(summary.top_tracks[1].key, "t_tie_recent");
        assert_eq!(summary.top_tracks[2].key, "t_tie_older");
    }

    #[test]
    fn year_bar_sum_equals_headline_total_across_boundary_timestamps() {
        let storage = Storage::open_in_memory().expect("open in-memory db");

        // Reference date: 2026-06-15 12:00:00 UTC.
        // 12-month window covers 2025-07-01T00:00:00.000Z .. 2026-07-01T00:00:00.000Z.
        let now_ms = utc_ms(2026, 6, 15, 12, 0, 0, 0);

        // 1ms BEFORE the 12-month start boundary: MUST be excluded from BOTH totals and bars.
        let before_boundary = utc_ms(2025, 6, 30, 23, 59, 59, 999);
        // Exact start boundary of month 1 (2025-07): MUST be included in BOTH totals and bars[0].
        let exact_start = utc_ms(2025, 7, 1, 0, 0, 0, 0);
        // Mid-year plays across year transition.
        let dec_play = utc_ms(2025, 12, 31, 23, 59, 59, 0);
        let jan_play = utc_ms(2026, 1, 1, 0, 0, 0, 0);
        // Current month play.
        let jun_play = utc_ms(2026, 6, 15, 11, 30, 0, 0);
        // End of current month (still within 2026-06 bucket).
        let jun_end = utc_ms(2026, 6, 30, 23, 59, 59, 999);
        // 1st of next month (future relative to 12-month window): excluded from BOTH totals and bars.
        let after_boundary = utc_ms(2026, 7, 1, 0, 0, 0, 0);
        // Short play (< 20s): ignored by record_play.
        let short_play = utc_ms(2026, 6, 14, 10, 0, 0, 0);

        let plays = [
            make_play(
                before_boundary,
                "v_old",
                "Old Track",
                ("a1", "Alpha"),
                Some(("alb1", "Old Album")),
                500,
                false,
            ),
            make_play(
                exact_start,
                "v1",
                "Boundary Start",
                ("a1", "Alpha"),
                Some(("alb1", "Debut")),
                180,
                false,
            ),
            make_play(
                dec_play,
                "v2",
                "New Year Eve",
                ("a2", "Beta"),
                Some(("alb2", "Winter")),
                240,
                false,
            ),
            make_play(
                jan_play,
                "v1",
                "Boundary Start",
                ("a1", "Alpha"),
                Some(("alb1", "Debut")),
                120,
                false,
            ),
            make_play(
                jun_play,
                "v3",
                "June Song",
                ("a3", "Gamma"),
                None,
                300,
                false,
            ),
            make_play(jun_end, "v3", "June Song", ("a3", "Gamma"), None, 60, false),
            make_play(
                after_boundary,
                "v_future",
                "Future Track",
                ("a4", "Delta"),
                None,
                999,
                false,
            ),
            make_play(
                short_play,
                "v_short",
                "Skipped Track",
                ("a5", "Skip"),
                None,
                19,
                false,
            ),
        ];

        for play in &plays {
            storage.record_play(play).expect("record play");
        }

        let summary = storage
            .listening_summary(StatsRange::Year, false, now_ms)
            .expect("compute year summary");

        assert_eq!(summary.bars.len(), 12);
        assert_eq!(summary.bars[0].key, "2025-07");
        assert_eq!(summary.bars[5].key, "2025-12");
        assert_eq!(summary.bars[6].key, "2026-01");
        assert_eq!(summary.bars[11].key, "2026-06");

        assert_eq!(summary.bars[0].seconds, 180);
        assert_eq!(summary.bars[5].seconds, 240);
        assert_eq!(summary.bars[6].seconds, 120);
        assert_eq!(summary.bars[11].seconds, 360);

        let bar_sum: u64 = summary.bars.iter().map(|b| b.seconds).sum();
        assert_eq!(summary.total_seconds, 180 + 240 + 120 + 360);
        assert_eq!(bar_sum, summary.total_seconds);
        assert_eq!(summary.hour_bars.len(), 24);
        assert_eq!(
            summary.hour_bars.iter().map(|b| b.seconds).sum::<u64>(),
            summary.total_seconds
        );
        assert_eq!(summary.hour_bars[0].label, "00:00");
        assert_eq!(summary.hour_bars[1].label, "");
        assert_eq!(summary.hour_bars[6].label, "06:00");
        assert_eq!(summary.hour_bars[12].label, "12:00");
        assert_eq!(summary.hour_bars[18].label, "18:00");
        assert_eq!(summary.hour_bars[0].tooltip, "00:00 to 01:00");
        assert_eq!(summary.hour_bars[23].tooltip, "23:00 to 00:00");
        let jun_play_hour = millis_to_utc(jun_play).with_timezone(&Local).hour() as usize;
        assert!(summary.hour_bars[jun_play_hour].seconds >= 300);
        assert_eq!(summary.total_plays, 5);
        assert_eq!(summary.unique_tracks, 3);
        assert_eq!(summary.unique_artists, 3);
        assert!(summary.has_any_plays);
        assert!(!summary.has_podcasts);

        // v3 and v1 have two plays each, and v3 has more time (v3: 360s, v1: 300s, v2: 240s)
        assert_eq!(summary.top_tracks.len(), 3);
        assert_eq!(summary.top_tracks[0].key, "v3");
        assert_eq!(summary.top_tracks[0].seconds, 360);
        assert_eq!(summary.top_tracks[1].key, "v1");
        assert_eq!(summary.top_tracks[1].seconds, 300);
        assert_eq!(summary.top_tracks[1].plays, 2);
        assert_eq!(summary.top_tracks[2].key, "v2");

        // Week, Month, and All also preserve bar_sum == total_seconds and 24-hour buckets
        let week = storage
            .listening_summary(StatsRange::Week, false, now_ms)
            .expect("week summary");
        assert_eq!(week.bars.len(), 7);
        assert_eq!(
            week.bars.iter().map(|b| b.seconds).sum::<u64>(),
            week.total_seconds
        );
        assert_eq!(week.hour_bars.len(), 24);
        assert_eq!(
            week.hour_bars.iter().map(|b| b.seconds).sum::<u64>(),
            week.total_seconds
        );

        let month = storage
            .listening_summary(StatsRange::Month, false, now_ms)
            .expect("month summary");
        assert_eq!(month.bars.len(), 30);
        assert_eq!(
            month.bars.iter().map(|b| b.seconds).sum::<u64>(),
            month.total_seconds
        );
        assert_eq!(month.hour_bars.len(), 24);
        assert_eq!(
            month.hour_bars.iter().map(|b| b.seconds).sum::<u64>(),
            month.total_seconds
        );

        let all = storage
            .listening_summary(StatsRange::All, false, now_ms)
            .expect("all summary");
        assert_eq!(all.bars.first().unwrap().key, "2025-06");
        assert_eq!(all.bars.last().unwrap().key, "2026-07");
        assert_eq!(
            all.bars.iter().map(|b| b.seconds).sum::<u64>(),
            all.total_seconds
        );
        assert_eq!(all.hour_bars.len(), 24);
        assert_eq!(
            all.hour_bars.iter().map(|b| b.seconds).sum::<u64>(),
            all.total_seconds
        );
    }

    #[test]
    fn play_counts_even_if_its_artists_cannot_be_read() {
        let storage = Storage::open_in_memory().expect("open in-memory db");
        let now_ms = utc_ms(2026, 6, 15, 12, 0, 0, 0);
        let play = make_play(now_ms, "v", "Track", ("a", "Band"), None, 90, false);
        storage.record_play(&play).unwrap();
        storage
            .lock()
            .unwrap()
            .execute("UPDATE plays SET artists = 'nonsense', album = '{}'", [])
            .unwrap();
        let summary = storage
            .listening_summary(StatsRange::Week, false, now_ms)
            .unwrap();
        assert_eq!((summary.total_plays, summary.unique_artists), (1, 0));
    }

    #[test]
    fn lists_played_lately_come_once_and_newest_first() {
        let storage = Storage::open_in_memory().expect("open in-memory db");
        let plays = [
            (1, Some("PL_old")),
            (2, Some("OLAK_album")),
            (3, Some("PL_old")),
            (4, None),
            (5, Some("RDAMVM_radio")),
            (6, Some("PL_new")),
        ];
        for (at, list) in plays {
            let mut play = make_play(at, "v", "Track", ("a", "Band"), None, 60, false);
            play.playlist_id = list.map(str::to_owned);
            storage.record_play(&play).unwrap();
        }
        assert_eq!(
            storage.lately().unwrap(),
            ["PL_new", "PL_old", "OLAK_album"]
        );
    }

    #[test]
    fn tracks_go_by_plays_and_artists_by_time() {
        let storage = Storage::open_in_memory().expect("open in-memory db");
        let now_ms = utc_ms(2026, 6, 15, 12, 0, 0, 0);
        for (hour, id, artist, seconds) in [
            (1, "often", ("a", "Short"), 60),
            (2, "often", ("a", "Short"), 60),
            (3, "once", ("b", "Long"), 900),
        ] {
            let at = utc_ms(2026, 6, 15, hour, 0, 0, 0);
            storage
                .record_play(&make_play(at, id, id, artist, None, seconds, false))
                .unwrap();
        }
        let summary = storage
            .listening_summary(StatsRange::Week, false, now_ms)
            .unwrap();
        assert_eq!(summary.top_tracks[0].key, "often");
        assert_eq!(summary.top_artists[0].title, "Long");
    }

    #[test]
    fn stretch_before_is_compared_with_and_bars_are_named_once() {
        let storage = Storage::open_in_memory().expect("open in-memory db");
        let now_ms = utc_ms(2026, 6, 15, 12, 0, 0, 0);
        // The week goes from 9 to 15 June, the one before it from the 2nd
        for (day, seconds, podcast) in [
            (1, 1000, false),
            (2, 100, false),
            (8, 200, false),
            (8, 700, true),
            (9, 50, false),
        ] {
            let at = utc_ms(2026, 6, day, 12, 0, 0, 0);
            storage
                .record_play(&make_play(
                    at,
                    "v",
                    "Track",
                    ("a", "Band"),
                    None,
                    seconds,
                    podcast,
                ))
                .unwrap();
        }
        let week = |podcasts| {
            storage
                .listening_summary(StatsRange::Week, podcasts, now_ms)
                .unwrap()
        };
        assert_eq!(week(false).total_seconds, 50);
        assert_eq!(week(false).earlier_seconds, 300);
        assert_eq!(week(true).earlier_seconds, 1000);
        assert_eq!(week(false).bars[0].tooltip, "Tuesday 9 June");

        let month = storage
            .listening_summary(StatsRange::Month, false, now_ms)
            .unwrap();
        let labels: Vec<&str> = month.bars.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(labels[4], "21");
        assert_eq!(labels.iter().filter(|label| !label.is_empty()).count(), 6);
        let year = storage
            .listening_summary(StatsRange::Year, false, now_ms)
            .unwrap();
        assert_eq!(year.bars[11].tooltip, "June 2026");
    }

    #[test]
    fn podcast_filtering_and_flags() {
        let storage = Storage::open_in_memory().expect("open in-memory db");
        let now_ms = utc_ms(2026, 6, 15, 12, 0, 0, 0);

        // Old podcast outside the last 7 days, recent podcast inside last 7 days, and a music track.
        storage
            .record_play(&make_play(
                utc_ms(2025, 1, 10, 9, 0, 0, 0),
                "pod_old",
                "Old Episode",
                ("host1", "Host One"),
                None,
                1800,
                true,
            ))
            .unwrap();
        storage
            .record_play(&make_play(
                utc_ms(2026, 6, 14, 9, 0, 0, 0),
                "pod_recent",
                "Recent Episode",
                ("host2", "Host Two"),
                None,
                900,
                true,
            ))
            .unwrap();
        storage
            .record_play(&make_play(
                utc_ms(2026, 6, 15, 8, 0, 0, 0),
                "song_1",
                "Music Track",
                ("art1", "Band"),
                Some(("alb1", "LP")),
                210,
                false,
            ))
            .unwrap();

        let without_pods = storage
            .listening_summary(StatsRange::Week, false, now_ms)
            .unwrap();
        assert!(without_pods.has_any_plays);
        assert!(without_pods.has_podcasts);
        assert_eq!(without_pods.total_seconds, 210);
        assert_eq!(without_pods.total_plays, 1);
        assert_eq!(without_pods.unique_tracks, 1);
        assert_eq!(without_pods.top_tracks[0].key, "song_1");
        assert_eq!(
            without_pods.bars.iter().map(|b| b.seconds).sum::<u64>(),
            210
        );
        assert_eq!(without_pods.hour_bars.len(), 24);
        assert_eq!(
            without_pods
                .hour_bars
                .iter()
                .map(|b| b.seconds)
                .sum::<u64>(),
            210
        );

        let with_pods = storage
            .listening_summary(StatsRange::Week, true, now_ms)
            .unwrap();
        assert!(with_pods.has_any_plays);
        assert!(with_pods.has_podcasts);
        assert_eq!(with_pods.total_seconds, 1110);
        assert_eq!(with_pods.total_plays, 2);
        assert_eq!(with_pods.unique_tracks, 2);
        assert_eq!(with_pods.top_tracks[0].key, "pod_recent");
        assert_eq!(with_pods.bars.iter().map(|b| b.seconds).sum::<u64>(), 1110);
        assert_eq!(with_pods.hour_bars.len(), 24);
        assert_eq!(
            with_pods.hour_bars.iter().map(|b| b.seconds).sum::<u64>(),
            1110
        );

        assert_eq!(without_pods.hidden_podcasts, 1);
        assert_eq!(with_pods.hidden_podcasts, 0);

        // If only podcasts exist in range and include_podcasts == false, has_any_plays & has_podcasts remain true.
        let pod_only_db = Storage::open_in_memory().unwrap();
        pod_only_db
            .record_play(&make_play(
                utc_ms(2026, 6, 15, 10, 0, 0, 0),
                "pod_only",
                "Solo Episode",
                ("h", "Host"),
                None,
                600,
                true,
            ))
            .unwrap();
        let excluded = pod_only_db
            .listening_summary(StatsRange::All, false, now_ms)
            .unwrap();
        assert!(excluded.has_any_plays);
        assert!(excluded.has_podcasts);
        assert_eq!(excluded.total_seconds, 0);
        assert_eq!(excluded.total_plays, 0);
        assert!(excluded.bars.is_empty());
        assert_eq!(excluded.hour_bars.len(), 24);
        assert_eq!(excluded.hour_bars.iter().map(|b| b.seconds).sum::<u64>(), 0);
    }

    #[test]
    fn page_cache_atomic_lru_eviction_caps_at_max() {
        let storage = Storage::open_in_memory().expect("open in-memory db");

        // Fill cache to exact capacity: keys p_000 .. p_119 with ascending timestamps.
        for i in 0..MAX_CACHED_PAGES {
            let key = format!("p_{i:03}");
            storage
                .save_cached_page(&key, &sample_page(&key), 1_000 + i as i64)
                .unwrap();
        }

        // Touch the oldest entry p_000 so it becomes the most recently accessed.
        let (touched_page, saved_at) = storage
            .get_cached_page("p_000")
            .unwrap()
            .expect("p_000 should be cached");
        assert_eq!(touched_page.header.unwrap().title, "p_000");
        assert_eq!(saved_at, 1_000);

        // Insert 5 more pages; p_001..=p_005 should be evicted, while p_000 survives!
        for extra in 0..5 {
            let idx = MAX_CACHED_PAGES + extra;
            let key = format!("p_{idx:03}");
            storage
                .save_cached_page(&key, &sample_page(&key), 2_000 + extra as i64)
                .unwrap();
        }

        // Verify exact row count is capped at MAX_CACHED_PAGES.
        let count: i64 = {
            let conn = storage.lock().unwrap();
            conn.query_row("SELECT COUNT(*) FROM page_cache", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(count as usize, MAX_CACHED_PAGES);

        // p_000 survived because it was read; p_001..=p_005 were evicted; p_006 survived.
        assert!(storage.get_cached_page("p_000").unwrap().is_some());
        for evicted in 1..=5 {
            let key = format!("p_{evicted:03}");
            assert!(
                storage.get_cached_page(&key).unwrap().is_none(),
                "{key} should have been evicted"
            );
        }
        assert!(storage.get_cached_page("p_006").unwrap().is_some());

        // Clear removes everything.
        storage.clear_page_cache().unwrap();
        assert!(storage.get_cached_page("p_000").unwrap().is_none());
    }

    #[test]
    fn kept_answers_without_a_page_are_no_pages() {
        let storage = Storage::open_in_memory().expect("open in-memory db");
        let key = "browse:VLLRYR1:";
        storage.save_cached_page(key, &Page::default(), 1).unwrap();
        assert!(storage.get_cached_page(key).unwrap().is_none());

        let key = "search:nothing like this:";
        storage.save_cached_page(key, &Page::default(), 1).unwrap();
        assert!(storage.get_cached_page(key).unwrap().is_some());
    }

    #[test]
    fn lyrics_cache_preserves_offset_across_resave() {
        let storage = Storage::open_in_memory().expect("open in-memory db");

        // Default offset for unknown video_id is 0.0.
        assert_eq!(storage.get_lyrics_offset("vid1").unwrap(), 0.0);
        assert!(storage.get_cached_lyrics("vid1").unwrap().is_none());

        // Set offset even before lyrics are cached.
        storage.set_lyrics_offset("vid1", -1.25).unwrap();
        assert_eq!(storage.get_lyrics_offset("vid1").unwrap(), -1.25);
        assert!(storage.get_cached_lyrics("vid1").unwrap().is_none());

        // Saving lyrics MUST preserve the pre-existing offset.
        let first_lyrics = Lyrics {
            lines: vec![LyricLine {
                start_secs: 1.0,
                end_secs: 4.0,
                text: "First line".into(),
            }],
            plain: Some("First line".into()),
            source: Some("Provider A".into()),
            borrowed: false,
            unsure: false,
        };
        storage.save_cached_lyrics("vid1", &first_lyrics).unwrap();

        let (loaded, offset, _) = storage
            .get_cached_lyrics("vid1")
            .unwrap()
            .expect("lyrics should be cached");
        assert_eq!(loaded, first_lyrics);
        assert_eq!(offset, -1.25);

        // Update offset and then re-save updated lyrics; new offset must still be preserved.
        storage.set_lyrics_offset("vid1", 2.5).unwrap();
        let updated_lyrics = Lyrics {
            lines: vec![LyricLine {
                start_secs: 1.0,
                end_secs: 4.5,
                text: "Updated line".into(),
            }],
            plain: Some("Updated line".into()),
            source: Some("Provider B".into()),
            borrowed: true,
            unsure: false,
        };
        storage.save_cached_lyrics("vid1", &updated_lyrics).unwrap();

        let (reloaded, preserved_offset, _) = storage
            .get_cached_lyrics("vid1")
            .unwrap()
            .expect("updated lyrics should be cached");
        assert_eq!(reloaded, updated_lyrics);
        assert_eq!(preserved_offset, 2.5);
        assert_eq!(storage.get_lyrics_offset("vid1").unwrap(), 2.5);
    }

    #[test]
    fn pins_add_remove_and_search_and_eq_presets() {
        let storage = Storage::open_in_memory().expect("open in-memory db");

        let pin_a = sample_pin("a", "Playlist A");
        let pin_b = sample_pin("b", "Playlist B");
        let pin_c = sample_pin("c", "Playlist C");
        storage.add_pin(&pin_a).unwrap();
        storage.add_pin(&pin_b).unwrap();
        storage.add_pin(&pin_c).unwrap();
        assert!(storage.is_pinned("b").unwrap());
        assert!(!storage.is_pinned("missing").unwrap());

        let order = || {
            let pins = storage.list_pins().unwrap();
            pins.into_iter().map(|pin| pin.id).collect::<Vec<_>>()
        };
        assert_eq!(order(), ["c", "b", "a"]);
        // One that is known is renamed where it is
        let renamed = sample_pin("a", "Playlist A (Renamed)");
        storage.add_pin(&renamed).unwrap();
        assert_eq!(order(), ["c", "b", "a"]);
        assert_eq!(storage.list_pins().unwrap()[2].title, renamed.title);

        for place in 0..14 {
            let id = format!("more-{place}");
            storage.add_pin(&sample_pin(&id, "One more")).unwrap();
        }
        assert_eq!(order().len(), 16);
        assert_eq!(order()[14..], ["c", "b"]);
        storage.add_pin(&renamed).unwrap();
        for place in 0..14 {
            storage.remove_pin(&format!("more-{place}")).unwrap();
        }
        assert_eq!(order(), ["a", "c"]);
        storage.add_pin(&pin_b).unwrap();

        assert!(storage.remove_pin("a").unwrap());
        assert!(!storage.remove_pin("a").unwrap());
        assert!(!storage.is_pinned("a").unwrap());
        assert_eq!(
            storage
                .list_pins()
                .unwrap()
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["b", "c"]
        );

        // Search history: trim, ignore empty, cap at 40, remove & clear.
        storage.record_search("   ", 1).unwrap();
        for i in 0..45 {
            storage
                .record_search(&format!("  query {i}  "), 100 + i)
                .unwrap();
        }
        let history = storage.list_search_history(50).unwrap();
        assert_eq!(history.len(), MAX_SEARCH_HISTORY);
        assert_eq!(history[0], "query 44");
        assert_eq!(history[39], "query 5");

        storage.remove_search("QUERY 44").unwrap();
        assert_eq!(storage.list_search_history(1).unwrap(), vec!["query 43"]);
        storage.clear_search_history().unwrap();
        assert!(storage.list_search_history(10).unwrap().is_empty());

        // EQ presets: 8 built-ins + custom CRUD.
        let builtins = builtin_eq_presets();
        assert_eq!(builtins.len(), 8);
        assert_eq!(
            builtins.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            vec![
                "Flat",
                "Bass",
                "Treble",
                "Vocals",
                "Electronic",
                "Rock",
                "Acoustic",
                "Small speakers"
            ]
        );
        assert!(builtins.iter().all(|p| !p.custom));

        let custom = EqPreset {
            id: "studio_warm".into(),
            name: "Studio Warm".into(),
            gains: [2.0, 1.5, 1.0, 0.5, 0.0, 0.0, -0.5, -1.0, -1.0, -1.5],
            custom: true,
        };
        storage.save_custom_eq_preset(&custom).unwrap();
        let all_presets = storage.list_eq_presets().unwrap();
        assert_eq!(all_presets.len(), 9);
        assert_eq!(all_presets[8], custom);

        storage.delete_custom_eq_preset("studio_warm").unwrap();
        assert_eq!(storage.list_eq_presets().unwrap().len(), 8);
    }

    #[test]
    fn downloads_track_and_collection_roundtrip() {
        let storage = Storage::open_in_memory().expect("open in-memory db");

        let track = DownloadedTrack {
            video_id: "dQw4w9WgXcQ".into(),
            title: "Offline Anthem".into(),
            artists: vec![artist_link("UC123", "Sample Artist")],
            album: Some(album_link("MPREb_123", "Sample Album")),
            duration_seconds: 213,
            duration_text: "3:33".into(),
            file: "/music/dQw4w9WgXcQ.opus".into(),
            cover: Some("/covers/dQw4w9WgXcQ.jpg".into()),
            size_bytes: 4_194_304,
            format: "opus".into(),
            bitrate_kbps: Some(160),
            added_at_ms: 1_750_000_000_000,
            collection_ids: vec!["PL_OFFLINE".into()],
        };

        let collection = DownloadedCollection {
            id: "PL_OFFLINE".into(),
            playlist_id: Some("PL_OFFLINE".into()),
            kind: ItemKind::Playlist,
            title: "Flight Mix".into(),
            subtitle: "1 track".into(),
            cover: Some("/covers/pl_offline.jpg".into()),
            track_ids: vec!["dQw4w9WgXcQ".into()],
            added_at_ms: 1_750_000_000_000,
            updated_at_ms: 1_750_000_010_000,
        };

        storage.upsert_downloaded_track(&track).unwrap();
        storage.upsert_downloaded_collection(&collection).unwrap();

        let (tracks, collections) = storage.load_downloads().unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(collections.len(), 1);
        assert_eq!(tracks.get("dQw4w9WgXcQ"), Some(&track));
        assert_eq!(collections.get("PL_OFFLINE"), Some(&collection));

        // Upsert updates existing rows cleanly.
        let mut updated_track = track.clone();
        updated_track.bitrate_kbps = Some(256);
        updated_track.collection_ids.push("ALB_EXTRA".into());
        storage.upsert_downloaded_track(&updated_track).unwrap();

        let (tracks_after, _) = storage.load_downloads().unwrap();
        assert_eq!(tracks_after.get("dQw4w9WgXcQ"), Some(&updated_track));

        // Delete removes rows cleanly.
        storage.delete_downloaded_track("dQw4w9WgXcQ").unwrap();
        storage.delete_downloaded_collection("PL_OFFLINE").unwrap();
        let (tracks_empty, cols_empty) = storage.load_downloads().unwrap();
        assert!(tracks_empty.is_empty());
        assert!(cols_empty.is_empty());
    }
}

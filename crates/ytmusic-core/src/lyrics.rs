//! Clean-room lyrics timestamp alignment, SponsorBlock `music_offtopic` lookup,
//! manual sync controls, and music-video-to-studio-song matching.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;

use crate::types::{Item, ItemKind, LyricLine, Segment};

/// Minimum allowed manual lyrics sync offset in seconds (delays lyrics by 15s).
pub const MIN_SYNC_OFFSET_SECS: f64 = -15.0;
/// Maximum allowed manual lyrics sync offset in seconds (advances lyrics by 15s).
pub const MAX_SYNC_OFFSET_SECS: f64 = 15.0;
/// Wide manual line-up sync bounds for music videos with long non-music intros/outros (±3 min).
pub const MIN_LINE_UP_OFFSET_SECS: f64 = -180.0;
/// Wide manual line-up sync bounds for music videos with long non-music intros/outros (±3 min).
pub const MAX_LINE_UP_OFFSET_SECS: f64 = 180.0;
/// Human reaction time subtracted when clicking "I hear this line now" (300 ms).
const LINE_UP_REACTION_SECS: f64 = 0.3;
/// Maximum difference between a music video and its studio song (with no SponsorBlock skips)
/// to treat them as identically timed.
const EXACT_LENGTH_MATCH_SECS: f64 = 3.0;

/// SponsorBlock API endpoint for skip segment queries.
const SPONSORBLOCK_API_URL: &str = "https://sponsor.ajay.app/api/skipSegments";
/// Short timeout so optional SponsorBlock lookups never stall lyrics display.
const SPONSORBLOCK_TIMEOUT: Duration = Duration::from_secs(4);

/// Minimum non-skipped video duration (seconds) to emit as a shared music segment.
const MIN_MUSIC_SEGMENT_SECS: f64 = 0.5;
/// Maximum seconds by which unskipped video music may exceed the studio track duration.
const MAX_VIDEO_LONGER_SECS: f64 = 3.0;
/// Maximum seconds by which unskipped video music may fall short of the studio track
/// duration (music videos often fade out or cut a few seconds early).
const MAX_VIDEO_SHORTER_SECS: f64 = 5.0;

/// Tiny floating-point tolerance (1 ns) for boundary comparisons in [`active_line_index`]
/// so exact `position_secs + line_up_offset(...)` aligns cleanly despite IEEE-754 rounding.
const TIME_EPSILON_SECS: f64 = 1e-9;

/// Result of a SponsorBlock `music_offtopic` segment lookup.
///
/// Callers must only treat [`SponsorBlockResult::NoneFound`] as a cacheable negative
/// result. [`SponsorBlockResult::TransientError`] indicates a network failure, timeout,
/// rate limit, server error, or unparseable response and must never be permanently cached.
#[derive(Debug, Clone, PartialEq)]
pub enum SponsorBlockResult {
    /// Non-empty list of sorted `(start_secs, end_secs)` non-music skip intervals.
    Segments(Vec<(f64, f64)>),
    /// Confirmed absence of `music_offtopic` segments (HTTP 404 or valid empty array).
    NoneFound,
    /// Temporary lookup failure (network error, timeout, 429, 5xx, malformed body).
    TransientError(String),
}

// ---------------------------------------------------------------------------
// Timestamp Alignment: Studio Song -> Music Video
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct NormalizedSegment {
    song_start: f64,
    song_end: f64,
    video_start: f64,
    video_end: f64,
    offset: f64,
}

/// Maps studio-song lyric timestamps onto music-video timestamps using shared `Segment`s.
///
/// Each [`Segment`] relates a range in studio-song time
/// (`primary_start_ms..primary_start_ms + duration_ms`) to the matching range in
/// music-video time (`counterpart_start_ms..counterpart_start_ms + duration_ms`).
///
/// Mapping behavior across regions:
/// - **Inside a segment**: applies the segment's linear offset (`video_start - song_start`).
/// - **Before the first segment**: extrapolates linearly with the first segment's offset,
///   clamped to `>= 0.0`.
/// - **In a gap between segments**: linearly interpolates across the gap between adjacent
///   segment endpoints (clamping to the cut point if the video cut out that song span).
/// - **After the last segment**: extrapolates linearly with the last segment's offset.
///
/// Output timestamps are always finite, non-negative, monotonically non-decreasing in
/// `start_secs`, and satisfy `end_secs >= start_secs`.
pub fn place_lines(lines: &[LyricLine], segments: &[Segment]) -> Vec<LyricLine> {
    if lines.is_empty() {
        return Vec::new();
    }

    let mut norm: Vec<NormalizedSegment> = segments
        .iter()
        .filter(|seg| seg.duration_ms > 0)
        .map(|seg| {
            let song_start = seg.primary_start_ms as f64 / 1000.0;
            let dur = seg.duration_ms as f64 / 1000.0;
            let video_start = seg.counterpart_start_ms as f64 / 1000.0;
            NormalizedSegment {
                song_start,
                song_end: song_start + dur,
                video_start,
                video_end: video_start + dur,
                offset: video_start - song_start,
            }
        })
        .collect();

    norm.sort_by(|a, b| {
        a.song_start
            .total_cmp(&b.song_start)
            .then_with(|| a.video_start.total_cmp(&b.video_start))
            .then_with(|| a.song_end.total_cmp(&b.song_end))
    });

    let mut placed = Vec::with_capacity(lines.len());
    let mut prev_start = 0.0_f64;

    for line in lines {
        let raw_start = if line.start_secs.is_finite() {
            line.start_secs
        } else {
            0.0
        };
        let raw_end = if line.end_secs.is_finite() {
            line.end_secs
        } else {
            raw_start
        };

        let mapped_start = map_song_timestamp(raw_start, &norm, false);
        let mapped_end = if raw_end > raw_start {
            map_song_timestamp(raw_end, &norm, true)
        } else {
            mapped_start
        };

        let start_secs = mapped_start.max(0.0).max(prev_start);
        let end_secs = mapped_end.max(start_secs);
        prev_start = start_secs;

        placed.push(LyricLine {
            start_secs,
            end_secs,
            text: line.text.clone(),
        });
    }

    placed
}

fn map_song_timestamp(t: f64, segments: &[NormalizedSegment], is_end: bool) -> f64 {
    if segments.is_empty() {
        return t.max(0.0);
    }

    let first = &segments[0];
    if (!is_end && t < first.song_start) || (is_end && t <= first.song_start) {
        return (t + first.offset).max(0.0);
    }

    let idx = if is_end {
        segments
            .iter()
            .rposition(|seg| seg.song_start < t)
            .unwrap_or(0)
    } else {
        segments
            .iter()
            .rposition(|seg| seg.song_start <= t)
            .unwrap_or(0)
    };

    let seg = &segments[idx];
    if t <= seg.song_end {
        return (t + seg.offset).max(0.0);
    }

    if let Some(next) = segments.get(idx + 1) {
        let song_gap = next.song_start - seg.song_end;
        if song_gap > 0.0 {
            let frac = ((t - seg.song_end) / song_gap).clamp(0.0, 1.0);
            let video_gap = (next.video_start - seg.video_end).max(0.0);
            return (seg.video_end + frac * video_gap).max(0.0);
        }
    }

    (t + seg.offset).max(0.0)
}

// ---------------------------------------------------------------------------
// SponsorBlock `music_offtopic` -> Shared Segments
// ---------------------------------------------------------------------------

/// Converts SponsorBlock `music_offtopic` skip intervals `(start_secs, end_secs)` on a
/// music video into shared [`Segment`]s mapping studio-song time (`primary_start_ms`) to
/// music-video time (`counterpart_start_ms`).
///
/// Unsorted and overlapping skip intervals are normalized automatically. Returns an empty
/// `Vec` if `skips` is empty, durations are invalid, or the remaining unskipped music
/// duration does not plausibly match `song_duration_secs` (outside `[-5s, +3s]`), so
/// callers can fall back to marking borrowed lyrics as `unsure = true`.
pub fn parts_between(
    skips: &[(f64, f64)],
    song_duration_secs: f64,
    video_duration_secs: f64,
) -> Vec<Segment> {
    if skips.is_empty()
        || !song_duration_secs.is_finite()
        || !video_duration_secs.is_finite()
        || song_duration_secs <= 0.0
        || video_duration_secs <= 0.0
    {
        return Vec::new();
    }

    let mut ordered: Vec<(f64, f64)> = skips
        .iter()
        .filter_map(|&(start, end)| {
            if !start.is_finite() || !end.is_finite() {
                return None;
            }
            let s = start.clamp(0.0, video_duration_secs);
            let e = end.clamp(0.0, video_duration_secs);
            (e > s).then_some((s, e))
        })
        .collect();

    if ordered.is_empty() {
        return Vec::new();
    }

    ordered.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));

    let mut segments = Vec::new();
    let mut video_cursor = 0.0_f64;
    let mut song_cursor = 0.0_f64;

    for (from, to) in ordered
        .into_iter()
        .chain(std::iter::once((video_duration_secs, video_duration_secs)))
    {
        let span = from - video_cursor;
        if span > MIN_MUSIC_SEGMENT_SECS {
            segments.push(Segment {
                primary_start_ms: secs_to_ms(song_cursor),
                counterpart_start_ms: secs_to_ms(video_cursor),
                duration_ms: secs_to_ms(span),
            });
            song_cursor += span;
        }
        video_cursor = video_cursor.max(to);
    }

    let delta = song_cursor - song_duration_secs;
    if (-MAX_VIDEO_SHORTER_SECS..=MAX_VIDEO_LONGER_SECS).contains(&delta) {
        segments
    } else {
        Vec::new()
    }
}

/// Resolved studio-song → music-video timestamp alignment returned by [`resolve_video_alignment`].
#[derive(Debug, Clone, PartialEq)]
pub struct SharedAlignment {
    /// Ordered song→video segments (`primary_start_ms` = song, `counterpart_start_ms` = video).
    /// Empty means 1:1 identity timing (e.g. a visualizer/video matching the studio length).
    pub segments: Vec<Segment>,
    /// `true` when alignment was derived from SponsorBlock `music_offtopic` skip segments.
    pub aligned_by_sponsorblock: bool,
}

/// Determines the best studio-song → music-video timestamp alignment from YouTube's
/// `segmentMap`, SponsorBlock `music_offtopic` skips, and track durations:
///
/// 1. Full-coverage YouTube `segmentMap` (`last_song_end > song_duration_secs - 15s`).
/// 2. SponsorBlock `music_offtopic` `parts_between` (when unskipped music matches studio length).
/// 3. Partial YouTube `segmentMap`, smoothly extending the final segment up to the next
///    SponsorBlock skip or end of video (YouTube often stops segment maps halfway through).
/// 4. Exact-length identity match (`sponsorblock_skips.is_empty()` and `|video - song| <= 3s`).
///
/// Returns `None` when none of those methods can confidently align the video, signaling
/// callers to present the borrowed lines with `unsure = true` for one-click line-up.
pub fn resolve_video_alignment(
    youtube_segments: &[Segment],
    sponsorblock_skips: &[(f64, f64)],
    song_duration_secs: f64,
    video_duration_secs: f64,
) -> Option<SharedAlignment> {
    let mut yt: Vec<Segment> = youtube_segments
        .iter()
        .filter(|s| s.duration_ms > 0)
        .cloned()
        .collect();
    yt.sort_by_key(|s| s.primary_start_ms);

    let last = yt.last().cloned();
    let is_whole = last.as_ref().is_some_and(|seg| {
        let end_secs = (seg.primary_start_ms + seg.duration_ms) as f64 / 1000.0;
        song_duration_secs > 0.0 && end_secs > song_duration_secs - 15.0
    });

    if !is_whole {
        let marked = parts_between(sponsorblock_skips, song_duration_secs, video_duration_secs);
        if !marked.is_empty() {
            return Some(SharedAlignment {
                segments: marked,
                aligned_by_sponsorblock: true,
            });
        }
    }

    if let Some(mut last_seg) = last {
        // YouTube's segmentMap often stops midway while the music continues uninterrupted.
        let last_video_start = last_seg.counterpart_start_ms as f64 / 1000.0;
        let last_len = last_seg.duration_ms as f64 / 1000.0;
        let last_video_end = last_video_start + last_len;

        let mut stop_at = if video_duration_secs.is_finite() && video_duration_secs > 0.0 {
            video_duration_secs
        } else {
            last_video_end
        };
        for &(from, _) in sponsorblock_skips {
            if from.is_finite() && from > last_video_end - 1.0 && from < stop_at {
                stop_at = from;
            }
        }
        let extended_len = (stop_at - last_video_start).max(last_len);
        last_seg.duration_ms = secs_to_ms(extended_len);
        if let Some(slot) = yt.last_mut() {
            *slot = last_seg;
        }
        return Some(SharedAlignment {
            segments: yt,
            aligned_by_sponsorblock: false,
        });
    }

    if sponsorblock_skips.is_empty()
        && song_duration_secs.is_finite()
        && video_duration_secs.is_finite()
        && song_duration_secs > 0.0
        && video_duration_secs > 0.0
        && (video_duration_secs - song_duration_secs).abs() <= EXACT_LENGTH_MATCH_SECS
    {
        return Some(SharedAlignment {
            segments: Vec::new(),
            aligned_by_sponsorblock: false,
        });
    }

    None
}

fn secs_to_ms(secs: f64) -> u64 {
    if !secs.is_finite() || secs <= 0.0 {
        0
    } else {
        (secs * 1000.0).round() as u64
    }
}

#[derive(Debug, Deserialize)]
struct SponsorBlockEntry {
    segment: [f64; 2],
    #[serde(rename = "actionType", default)]
    action_type: Option<String>,
}

/// Fetches SponsorBlock `music_offtopic` skip intervals for a YouTube video ID.
///
/// Enforces a 4-second timeout and strictly preserves caching semantics:
/// - Returns [`SponsorBlockResult::NoneFound`] **only** on HTTP 404 or a valid HTTP 200
///   JSON array containing no usable skip segments.
/// - Returns [`SponsorBlockResult::TransientError`] on network failures, timeouts, HTTP
///   429, HTTP 5xx, other unexpected status codes, or invalid JSON responses.
pub async fn fetch_sponsorblock_skips(
    client: &reqwest::Client,
    video_id: &str,
) -> SponsorBlockResult {
    fetch_sponsorblock_skips_from_url(client, SPONSORBLOCK_API_URL, video_id).await
}

async fn fetch_sponsorblock_skips_from_url(
    client: &reqwest::Client,
    endpoint_url: &str,
    video_id: &str,
) -> SponsorBlockResult {
    let trimmed = video_id.trim();
    if trimmed.is_empty() {
        return SponsorBlockResult::TransientError("video_id is empty".to_string());
    }

    let url = match url::Url::parse_with_params(
        endpoint_url,
        &[("videoID", trimmed), ("category", "music_offtopic")],
    ) {
        Ok(url) => url,
        Err(err) => {
            return SponsorBlockResult::TransientError(format!("invalid SponsorBlock URL: {err}"));
        }
    };

    let request = client.get(url).timeout(SPONSORBLOCK_TIMEOUT);

    let outcome = tokio::time::timeout(SPONSORBLOCK_TIMEOUT, async {
        let response = request.send().await?;
        let status = response.status().as_u16();
        let body = if status == 200 {
            response.text().await?
        } else {
            String::new()
        };
        Ok::<(u16, String), reqwest::Error>((status, body))
    })
    .await;

    match outcome {
        Ok(Ok((status, body))) => parse_sponsorblock_response(status, &body),
        Ok(Err(err)) => SponsorBlockResult::TransientError(format!("request failed: {err}")),
        Err(_) => SponsorBlockResult::TransientError(format!(
            "request timed out after {}s",
            SPONSORBLOCK_TIMEOUT.as_secs()
        )),
    }
}

fn parse_sponsorblock_response(status: u16, body: &str) -> SponsorBlockResult {
    match status {
        404 => SponsorBlockResult::NoneFound,
        200 => match serde_json::from_str::<Vec<SponsorBlockEntry>>(body) {
            Ok(entries) => {
                let mut intervals: Vec<(f64, f64)> = entries
                    .into_iter()
                    .filter(|entry| {
                        entry
                            .action_type
                            .as_deref()
                            .is_none_or(|kind| kind.eq_ignore_ascii_case("skip"))
                    })
                    .filter_map(|entry| {
                        let [start, end] = entry.segment;
                        if start.is_finite() && end.is_finite() && start >= 0.0 && end > start {
                            Some((start, end))
                        } else {
                            None
                        }
                    })
                    .collect();

                if intervals.is_empty() {
                    SponsorBlockResult::NoneFound
                } else {
                    intervals.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
                    SponsorBlockResult::Segments(intervals)
                }
            }
            Err(err) => {
                SponsorBlockResult::TransientError(format!("invalid SponsorBlock JSON: {err}"))
            }
        },
        other => SponsorBlockResult::TransientError(format!("SponsorBlock HTTP {other}")),
    }
}

// ---------------------------------------------------------------------------
// Active Line Lookup & Manual Sync Controls
// ---------------------------------------------------------------------------

/// Finds the index of the currently active lyric line at playback `position_secs`.
///
/// ## Offset Sign Convention
/// Effective lookup time is `t = position_secs + offset_secs`:
/// - **Positive `offset_secs`** advances lyrics (displays lines earlier than their nominal
///   timestamps — use when lyrics feel behind the vocals).
/// - **Negative `offset_secs`** delays lyrics (displays lines later than their nominal
///   timestamps — use when lyrics feel ahead of the vocals).
///
/// Assumes `lines` is ordered by non-decreasing `start_secs` and uses binary search.
/// Returns `None` when `lines` is empty, inputs are non-finite, or `t` precedes the first
/// line's `start_secs`.
pub fn active_line_index(
    lines: &[LyricLine],
    position_secs: f64,
    offset_secs: f64,
) -> Option<usize> {
    if lines.is_empty() || !position_secs.is_finite() || !offset_secs.is_finite() {
        return None;
    }

    let effective = position_secs + offset_secs;
    let cutoff = effective + TIME_EPSILON_SECS;
    let next = lines.partition_point(|line| line.start_secs <= cutoff);
    next.checked_sub(1)
}

/// Adjusts a manual sync offset by `delta_secs`, clamping to
/// `[MIN_SYNC_OFFSET_SECS, MAX_SYNC_OFFSET_SECS]` and rounding to 2 decimal places.
///
/// Positive deltas advance lyrics earlier; negative deltas delay lyrics later.
pub fn nudge_offset(current_offset: f64, delta_secs: f64) -> f64 {
    let base = if current_offset.is_finite() {
        current_offset
    } else {
        0.0
    };
    let delta = if delta_secs.is_finite() {
        delta_secs
    } else {
        0.0
    };

    let clamped = (base + delta).clamp(MIN_SYNC_OFFSET_SECS, MAX_SYNC_OFFSET_SECS);
    let rounded = (clamped * 100.0).round() / 100.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// Computes the exact sync offset so that a line starting at `line_start_secs` aligns
/// with `current_position_secs` (`current_position_secs + offset == line_start_secs`),
/// clamped to `[MIN_SYNC_OFFSET_SECS, MAX_SYNC_OFFSET_SECS]`.
pub fn line_up_offset(line_start_secs: f64, current_position_secs: f64) -> f64 {
    if !line_start_secs.is_finite() || !current_position_secs.is_finite() {
        return 0.0;
    }

    let offset =
        (line_start_secs - current_position_secs).clamp(MIN_SYNC_OFFSET_SECS, MAX_SYNC_OFFSET_SECS);
    if offset == 0.0 { 0.0 } else { offset }
}

/// Computes a wide-range manual sync offset (`[-180s, +180s]`) when the user clicks
/// "I hear this line now" on a music video (which may have a long non-music intro).
/// Subtracts a 300 ms human reaction delay from `current_position_secs` and rounds to 2 decimals.
pub fn line_up_video_offset(line_start_secs: f64, current_position_secs: f64) -> f64 {
    if !line_start_secs.is_finite() || !current_position_secs.is_finite() {
        return 0.0;
    }
    let heard_at = (current_position_secs - LINE_UP_REACTION_SECS).max(0.0);
    let clamped =
        (line_start_secs - heard_at).clamp(MIN_LINE_UP_OFFSET_SECS, MAX_LINE_UP_OFFSET_SECS);
    let rounded = (clamped * 100.0).round() / 100.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// Adjusts a manual sync offset by `delta_secs`, clamping to the wide video bounds
/// `[MIN_LINE_UP_OFFSET_SECS, MAX_LINE_UP_OFFSET_SECS]` so nudging after lining up a long
/// music-video intro never snaps back to ±15 s.
pub fn nudge_offset_wide(current_offset: f64, delta_secs: f64) -> f64 {
    let base = if current_offset.is_finite() {
        current_offset
    } else {
        0.0
    };
    let delta = if delta_secs.is_finite() {
        delta_secs
    } else {
        0.0
    };
    let clamped = (base + delta).clamp(MIN_LINE_UP_OFFSET_SECS, MAX_LINE_UP_OFFSET_SECS);
    let rounded = (clamped * 100.0).round() / 100.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

// ---------------------------------------------------------------------------
// Music-Video-to-Studio-Song Matching
// ---------------------------------------------------------------------------

/// Version modifiers that distinguish alternative recordings whose timing rarely matches
/// the standard studio release.
const SPECIFIC_VERSION_MODIFIERS: &[&str] = &[
    "karaoke",
    "remix",
    "cover",
    "instrumental",
    "live",
    "acoustic",
    "unplugged",
    "stripped",
    "orchestral",
    "mashup",
    "nightcore",
    "slowed",
    "sped",
    "reverb",
    "demo",
    "session",
    "concert",
    "performance",
    "tribute",
    "parody",
    "lullaby",
    "acapella",
    "acappella",
    "8d",
    "mix",
    "edit",
];

/// Generic version words (e.g. `(Taylor's Version)` vs original) that signal a distinct
/// recording when no specific modifier is shared.
const GENERIC_VERSION_MODIFIERS: &[&str] = &["version", "ver"];

/// Artist-name keywords that identify karaoke/tribute/cover uploaders when absent from
/// the target track's metadata.
const SPAM_ARTIST_MODIFIERS: &[&str] = &["karaoke", "tribute", "lullaby", "instrumental", "cover"];

fn bracketed_video_noise_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        const W: &str = r"(?:video\s+version|official|music|lyrics?|video|audio|visuali[sz]er|clip|m/?v|u?hd|hq|[48]k|explicit|clean|remaster(?:ed)?|upgrade|\d{4})";
        let pattern = format!(
            r"(?i)(?:\(\s*{W}(?:[\s\-–—/|,.+:]+{W})*\s*\)|\[\s*{W}(?:[\s\-–—/|,.+:]+{W})*\s*\])"
        );
        Regex::new(&pattern).expect("valid bracketed video noise regex")
    })
}

fn bracketed_guest_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:\(\s*(?:feat|ft|featuring|with)\b\.?[^)]*\)|\[\s*(?:feat|ft|featuring|with)\b\.?[^\]]*\])",
        )
        .expect("valid bracketed guest regex")
    })
}

fn bracketed_origin_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:\(\s*from\b[^)]*\)|\[\s*from\b[^\]]*\])")
            .expect("valid bracketed origin regex")
    })
}

fn trailing_guest_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\s+(?:(?:feat|ft)\.\s*\S.*|(?:feat|ft|featuring)\s+\S.*)$")
            .expect("valid trailing guest regex")
    })
}

fn trailing_video_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:[\s\-–—|/]+)(?:official\s+(?:music\s+|lyric\s+|lyrics\s+)?(?:video|audio|visuali[sz]er|clip|m/?v)|(?:music|lyric|lyrics)\s+video|official\s+audio|official\s+video)\s*$",
        )
        .expect("valid trailing video suffix regex")
    })
}

fn dash_split_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+[-–—]\s+").expect("valid dash split regex"))
}

fn artist_split_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\s*(?:,|&|/|;|\bx\b|\band\b|\bwith\b|\b(?:feat|ft)\.?\b|\bfeaturing\b)\s*")
            .expect("valid artist split regex")
    })
}

fn brackets_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\([^)]*\)|\[[^\]]*\]").expect("valid brackets regex"))
}

fn topic_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\s*[-–—]\s*topic\s*$").expect("valid topic suffix regex"))
}

/// Strips common music-video noise from a video title while preserving recording-version
/// markers (such as `(Acoustic)`, `(Live)`, or `(Remix)`).
///
/// Removes bracketed descriptors (`(Official Music Video)`, `[Official Video]`,
/// `(Official Audio)`, `[HD]`, `(Lyrics)`, `[4K Remastered]`, `(From ...)`), featured
/// artist tags (`(feat. ...)`, `ft. ...`), and trailing unbracketed video suffixes.
pub fn clean_video_title(title: &str) -> String {
    let mut s = title.to_string();

    // Strip bracketed video, guest, and soundtrack-origin tags first so unbracketed
    // suffixes exposed underneath are also caught cleanly.
    s = bracketed_video_noise_re().replace_all(&s, " ").into_owned();
    s = bracketed_guest_re().replace_all(&s, " ").into_owned();
    s = bracketed_origin_re().replace_all(&s, " ").into_owned();

    // Strip trailing video suffixes before and after stripping trailing guest credits
    // so both `"Song ft. X - Official Video"` and `"Song Official Video ft. X"` clean up.
    s = trailing_video_suffix_re().replace(&s, "").into_owned();
    s = trailing_guest_re().replace(&s, "").into_owned();
    s = trailing_video_suffix_re().replace(&s, "").into_owned();

    let cleaned = trim_edge_separators(&collapse_whitespace(&s));
    if cleaned.is_empty() {
        collapse_whitespace(title)
    } else {
        cleaned
    }
}

/// Builds a concise studio-song search query from a music video's `title` and `author`.
///
/// Cleans video-title noise, strips YouTube auto-generated `- Topic` channel suffixes,
/// and avoids duplicating the artist when it is already present in the cleaned title.
pub fn song_search_query(title: &str, author: &str) -> String {
    let clean_title = clean_video_title(title);
    let clean_author = clean_author_display(author);

    if clean_title.is_empty() {
        return clean_author;
    }
    if clean_author.is_empty() {
        return clean_title;
    }

    let title_tokens = normalize_tokens(&clean_title);
    let author_tokens = normalize_tokens(&clean_author);
    if !author_tokens.is_empty() && tokens_contain_all(&title_tokens, &author_tokens) {
        clean_title
    } else {
        format!("{clean_title} {clean_author}")
    }
}

/// Selects the best matching studio song `video_id` from search `candidates` for a
/// music video described by `target_title` and `target_author`.
///
/// Selection rules:
/// - Only considers available [`ItemKind::Song`] candidates with a valid video ID.
/// - Rejects recording-version mismatches (karaoke, remix, cover, live, acoustic,
///   instrumental, slowed/reverb, etc.) unless the target title carries the same
///   recording modifier.
/// - Handles both `"Title"` + `"Artist"` and `"Artist - Title"` (including aggregator
///   channels, `VEVO`/`- Topic` suffixes, and diacritics).
/// - Requires high normalized token overlap on title and artist before returning a match.
pub fn match_song_candidate(
    target_title: &str,
    target_author: &str,
    candidates: &[Item],
) -> Option<String> {
    match_song_candidate_with_duration(target_title, target_author, candidates, None)
}

/// Variant of [`match_song_candidate`] that prefers studio recordings whose duration closely
/// matches `video_duration_secs` (within 2 seconds) when multiple otherwise-equal matches exist.
pub fn match_song_candidate_with_duration(
    target_title: &str,
    target_author: &str,
    candidates: &[Item],
    video_duration_secs: Option<u32>,
) -> Option<String> {
    let cleaned_target = clean_video_title(target_title);
    if cleaned_target.is_empty() || candidates.is_empty() {
        return None;
    }

    let target_mods = extract_version_modifiers(&cleaned_target);
    let target_spam_allowed = extract_spam_artist_modifiers(target_title, target_author);
    let hypotheses = build_target_hypotheses(target_title, &cleaned_target, target_author);

    let mut best: Option<(f64, String)> = None;

    for item in candidates {
        if item.kind != ItemKind::Song || item.unavailable {
            continue;
        }
        let Some(video_id) = candidate_video_id(item) else {
            continue;
        };

        let cand_title = clean_video_title(&item.title);
        if cand_title.is_empty() {
            continue;
        }

        let cand_mods = extract_version_modifiers(&cand_title);
        if !version_modifiers_compatible(&target_mods, &cand_mods) {
            continue;
        }

        let cand_artists: Vec<&str> = item
            .artists
            .iter()
            .map(|a| a.text.as_str())
            .filter(|t| !t.trim().is_empty())
            .collect();

        if candidate_artist_is_spam(&cand_artists, &target_spam_allowed) {
            continue;
        }

        let cand_title_tokens = normalize_tokens(&cand_title);
        if cand_title_tokens.is_empty() {
            continue;
        }
        let cand_title_stripped_tokens = if cand_mods.is_empty() {
            let stripped = collapse_whitespace(&brackets_re().replace_all(&cand_title, " "));
            let toks = normalize_tokens(&stripped);
            if toks.is_empty() || toks == cand_title_tokens {
                None
            } else {
                Some(toks)
            }
        } else {
            None
        };

        let mut candidate_best_score: Option<f64> = None;

        for hyp in &hypotheses {
            let (title_score, exact_bonus) = score_title_match(
                hyp,
                &cand_title_tokens,
                cand_title_stripped_tokens.as_deref(),
            );

            let has_target_artists = !hyp.artists.is_empty();
            let min_title = if has_target_artists { 0.75 } else { 0.90 };
            if title_score < min_title {
                continue;
            }

            let artist_score = if has_target_artists {
                score_artist_match(&hyp.artists, &cand_artists)
            } else {
                1.0
            };

            if has_target_artists && artist_score < 0.60 {
                continue;
            }

            let total = title_score * 0.65 + artist_score * 0.35 + exact_bonus;
            if candidate_best_score.is_none_or(|prev| total > prev) {
                candidate_best_score = Some(total);
            }
        }

        if let Some(mut score) = candidate_best_score {
            if let (Some(v_dur), Some(dur_str)) = (video_duration_secs, item.duration.as_deref()) {
                let c_dur = crate::player_state::parse_duration_str(dur_str);
                if v_dur > 0 && c_dur > 0 && c_dur.abs_diff(v_dur) <= 2 {
                    score += 0.025;
                }
            }
            if best
                .as_ref()
                .is_none_or(|(best_score, _)| score > *best_score + 1e-6)
            {
                best = Some((score, video_id.to_string()));
            }
        }
    }

    best.map(|(_, id)| id)
}

#[derive(Debug)]
struct TargetHypothesis {
    title_tokens: Vec<String>,
    stripped_title_tokens: Option<Vec<String>>,
    artists: Vec<ArtistForm>,
    priority_bonus: f64,
}

#[derive(Debug, Clone)]
struct ArtistForm {
    tokens: Vec<String>,
    compact: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct VersionModifiers {
    specific: HashSet<&'static str>,
    generic: HashSet<&'static str>,
}

impl VersionModifiers {
    fn is_empty(&self) -> bool {
        self.specific.is_empty() && self.generic.is_empty()
    }
}

fn build_target_hypotheses(
    raw_title: &str,
    cleaned_full: &str,
    target_author: &str,
) -> Vec<TargetHypothesis> {
    let base_artists = collect_artist_forms(target_author);
    let mut out = Vec::new();

    if let Some(dash) = dash_split_re().find(raw_title) {
        let first = raw_title[..dash.start()].trim();
        let rest = raw_title[dash.end()..].trim();

        if !first.is_empty() && !rest.is_empty() {
            let clean_first = clean_video_title(first);
            let clean_rest = clean_video_title(rest);
            let first_without_guests =
                collapse_whitespace(&bracketed_guest_re().replace_all(first, " "));
            let first_without_guests =
                collapse_whitespace(&trailing_guest_re().replace(&first_without_guests, ""));

            let first_forms = collect_artist_forms(&first_without_guests);
            let first_matches_author =
                !base_artists.is_empty() && artist_form_lists_overlap(&first_forms, &base_artists);

            let rest_forms = collect_artist_forms(&clean_rest);
            let rest_matches_author =
                !base_artists.is_empty() && artist_form_lists_overlap(&rest_forms, &base_artists);

            // Hypothesis A: "Artist - Title" (most common music video title layout).
            if !clean_rest.is_empty() && !rest_matches_author {
                let mut artists = base_artists.clone();
                extend_unique_artist_forms(&mut artists, first_forms);
                push_hypothesis(&mut out, &clean_rest, artists, 0.02);
            }

            // Hypothesis B: "Title - Artist" or "Title - Subtitle" (only when `rest` is
            // not a version modifier and `first` did not already match the channel author).
            if !clean_first.is_empty()
                && !first_matches_author
                && extract_version_modifiers(&clean_rest).is_empty()
            {
                let mut artists = base_artists.clone();
                extend_unique_artist_forms(&mut artists, rest_forms);
                push_hypothesis(&mut out, &clean_first, artists, 0.01);
            }
        }
    }

    // Hypothesis C: full cleaned title with channel author.
    push_hypothesis(&mut out, cleaned_full, base_artists, 0.02);
    out
}

fn push_hypothesis(
    out: &mut Vec<TargetHypothesis>,
    title: &str,
    artists: Vec<ArtistForm>,
    priority_bonus: f64,
) {
    let title_tokens = normalize_tokens(title);
    if title_tokens.is_empty() {
        return;
    }

    let stripped_title_tokens = if extract_version_modifiers(title).is_empty() {
        let stripped = collapse_whitespace(&brackets_re().replace_all(title, " "));
        let toks = normalize_tokens(&stripped);
        if toks.is_empty() || toks == title_tokens {
            None
        } else {
            Some(toks)
        }
    } else {
        None
    };

    out.push(TargetHypothesis {
        title_tokens,
        stripped_title_tokens,
        artists,
        priority_bonus,
    });
}

fn score_title_match(
    hyp: &TargetHypothesis,
    cand_tokens: &[String],
    cand_stripped: Option<&[String]>,
) -> (f64, f64) {
    let mut best_score = dice_overlap(&hyp.title_tokens, cand_tokens);
    let mut best_bonus = if hyp.title_tokens == cand_tokens {
        0.04 + hyp.priority_bonus
    } else {
        hyp.priority_bonus
    };

    if let Some(target_stripped) = hyp.stripped_title_tokens.as_deref() {
        let s = dice_overlap(target_stripped, cand_tokens);
        let b = if target_stripped == cand_tokens {
            0.02 + hyp.priority_bonus
        } else {
            hyp.priority_bonus
        };
        if s > best_score + 1e-6 || ((s - best_score).abs() <= 1e-6 && b > best_bonus) {
            best_score = s;
            best_bonus = b;
        }
    }

    if let Some(cand_s) = cand_stripped {
        let s = dice_overlap(&hyp.title_tokens, cand_s);
        let b = if hyp.title_tokens == cand_s {
            0.02 + hyp.priority_bonus
        } else {
            hyp.priority_bonus
        };
        if s > best_score + 1e-6 || ((s - best_score).abs() <= 1e-6 && b > best_bonus) {
            best_score = s;
            best_bonus = b;
        }

        if let Some(target_stripped) = hyp.stripped_title_tokens.as_deref() {
            let s2 = dice_overlap(target_stripped, cand_s);
            let b2 = if target_stripped == cand_s {
                0.01 + hyp.priority_bonus
            } else {
                hyp.priority_bonus
            };
            if s2 > best_score + 1e-6 || ((s2 - best_score).abs() <= 1e-6 && b2 > best_bonus) {
                best_score = s2;
                best_bonus = b2;
            }
        }
    }

    (best_score, best_bonus)
}

fn score_artist_match(target_artists: &[ArtistForm], cand_artists: &[&str]) -> f64 {
    if cand_artists.is_empty() {
        return 0.0;
    }

    let mut cand_forms = Vec::new();
    for artist in cand_artists {
        extend_unique_artist_forms(&mut cand_forms, collect_artist_forms(artist));
    }
    if cand_artists.len() > 1 {
        let joined = cand_artists.join(" ");
        extend_unique_artist_forms(&mut cand_forms, collect_artist_forms(&joined));
    }

    let mut best = 0.0_f64;
    for target in target_artists {
        for cand in &cand_forms {
            let score = compare_artist_forms(target, cand);
            if score > best {
                best = score;
            }
            if best >= 1.0 {
                return 1.0;
            }
        }
    }

    best
}

fn compare_artist_forms(a: &ArtistForm, b: &ArtistForm) -> f64 {
    if a.compact.is_empty() || b.compact.is_empty() {
        return 0.0;
    }
    if a.compact == b.compact {
        return 1.0;
    }
    dice_overlap(&a.tokens, &b.tokens)
}

fn artist_form_lists_overlap(a: &[ArtistForm], b: &[ArtistForm]) -> bool {
    a.iter()
        .any(|fa| b.iter().any(|fb| compare_artist_forms(fa, fb) >= 0.80))
}

fn collect_artist_forms(raw: &str) -> Vec<ArtistForm> {
    let cleaned = clean_author_for_matching(raw);
    if cleaned.is_empty() {
        return Vec::new();
    }

    let mut forms = Vec::new();
    if let Some(full) = make_artist_form(&cleaned) {
        forms.push(full);
    }

    for part in artist_split_re().split(&cleaned) {
        let part_clean = clean_author_for_matching(part);
        if let Some(form) = make_artist_form(&part_clean)
            && !forms
                .iter()
                .any(|existing| existing.compact == form.compact)
        {
            forms.push(form);
        }
    }

    forms
}

fn extend_unique_artist_forms(dst: &mut Vec<ArtistForm>, src: Vec<ArtistForm>) {
    for form in src {
        if !dst.iter().any(|existing| existing.compact == form.compact) {
            dst.push(form);
        }
    }
}

fn make_artist_form(text: &str) -> Option<ArtistForm> {
    let tokens = normalize_tokens(text);
    if tokens.is_empty() {
        return None;
    }
    let compact = tokens.concat();
    Some(ArtistForm { tokens, compact })
}

fn clean_author_display(author: &str) -> String {
    let stripped = topic_suffix_re().replace(author.trim(), "");
    collapse_whitespace(&stripped)
}

fn clean_author_for_matching(author: &str) -> String {
    let mut s = clean_author_display(author);
    let lower = s.to_lowercase();
    if lower.len() > 4 && lower.ends_with("vevo") {
        s.truncate(s.len() - 4);
    }
    let trimmed = s.trim();
    let lower_trimmed = trimmed.to_lowercase();
    if lower_trimmed.len() > 9 && lower_trimmed.ends_with(" official") {
        return trimmed[..trimmed.len() - 9].trim().to_string();
    }
    trimmed.to_string()
}

fn candidate_video_id(item: &Item) -> Option<&str> {
    item.video_id
        .as_deref()
        .or_else(|| item.play.as_ref().and_then(|w| w.video_id.as_deref()))
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

fn extract_version_modifiers(text: &str) -> VersionModifiers {
    let tokens = normalize_tokens(text);
    let mut mods = VersionModifiers::default();

    for token in &tokens {
        if let Some(&m) = SPECIFIC_VERSION_MODIFIERS.iter().find(|&&m| m == token) {
            mods.specific.insert(m);
        } else if let Some(&m) = GENERIC_VERSION_MODIFIERS.iter().find(|&&m| m == token) {
            mods.generic.insert(m);
        }
    }

    mods
}

fn version_modifiers_compatible(target: &VersionModifiers, cand: &VersionModifiers) -> bool {
    if target.specific != cand.specific {
        return false;
    }
    // If both share a specific recording modifier (e.g. `acoustic`), allow minor
    // wording differences like "Acoustic" vs "Acoustic Version". Otherwise require
    // generic version words ("Version" / "Ver") to match as well so re-recordings
    // are not mismatched against original studio tracks.
    if target.specific.is_empty() && target.generic != cand.generic {
        return false;
    }
    true
}

fn extract_spam_artist_modifiers(title: &str, author: &str) -> HashSet<&'static str> {
    let mut allowed = HashSet::new();
    for token in normalize_tokens(title)
        .into_iter()
        .chain(normalize_tokens(author))
    {
        if let Some(&m) = SPAM_ARTIST_MODIFIERS.iter().find(|&&m| m == token) {
            allowed.insert(m);
        }
    }
    allowed
}

fn candidate_artist_is_spam(cand_artists: &[&str], allowed: &HashSet<&'static str>) -> bool {
    for artist in cand_artists {
        for token in normalize_tokens(artist) {
            if let Some(&m) = SPAM_ARTIST_MODIFIERS.iter().find(|&&m| m == token)
                && !allowed.contains(m)
            {
                return true;
            }
        }
    }
    false
}

/// Multiset Dice similarity (`2 * |A ∩ B| / (|A| + |B|)`), in `[0.0, 1.0]`.
fn dice_overlap(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }

    let mut counts: HashMap<&str, usize> = HashMap::with_capacity(a.len());
    for token in a {
        *counts.entry(token.as_str()).or_insert(0) += 1;
    }

    let mut intersection = 0usize;
    for token in b {
        if let Some(count) = counts.get_mut(token.as_str())
            && *count > 0
        {
            *count -= 1;
            intersection += 1;
        }
    }

    (2 * intersection) as f64 / (a.len() + b.len()) as f64
}

fn tokens_contain_all(haystack: &[String], needles: &[String]) -> bool {
    let mut counts: HashMap<&str, usize> = HashMap::with_capacity(haystack.len());
    for token in haystack {
        *counts.entry(token.as_str()).or_insert(0) += 1;
    }

    for needle in needles {
        match counts.get_mut(needle.as_str()) {
            Some(c) if *c > 0 => *c -= 1,
            _ => return false,
        }
    }
    true
}

/// Normalizes text to lowercase, folds common Latin diacritics, removes inner
/// apostrophes, and splits on non-alphanumeric boundaries into tokens.
fn normalize_tokens(text: &str) -> Vec<String> {
    let mut folded = String::with_capacity(text.len());
    for ch in text.chars() {
        // Strip combining diacritical marks (U+0300..=U+036F).
        if ('\u{0300}'..='\u{036F}').contains(&ch) {
            continue;
        }
        // Drop apostrophes so contractions ("Don't" vs "Dont") normalize identically.
        if matches!(ch, '\'' | '\u{2019}' | '\u{2018}' | '`') {
            continue;
        }
        for lower in ch.to_lowercase() {
            if let Some(ascii) = fold_latin_diacritic(lower) {
                folded.push_str(ascii);
            } else if lower.is_alphanumeric() {
                folded.push(lower);
            } else {
                folded.push(' ');
            }
        }
    }

    folded.split_whitespace().map(str::to_string).collect()
}

fn fold_latin_diacritic(ch: char) -> Option<&'static str> {
    match ch {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => Some("a"),
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => Some("c"),
        'ď' | 'đ' => Some("d"),
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => Some("e"),
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => Some("g"),
        'ĥ' | 'ħ' => Some("h"),
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => Some("i"),
        'ĵ' => Some("j"),
        'ķ' => Some("k"),
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => Some("l"),
        'ñ' | 'ń' | 'ņ' | 'ň' => Some("n"),
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => Some("o"),
        'ŕ' | 'ŗ' | 'ř' => Some("r"),
        'ś' | 'ŝ' | 'ş' | 'š' => Some("s"),
        'ţ' | 'ť' | 'ŧ' => Some("t"),
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => Some("u"),
        'ŵ' => Some("w"),
        'ý' | 'ÿ' | 'ŷ' => Some("y"),
        'ź' | 'ż' | 'ž' => Some("z"),
        'ß' => Some("ss"),
        'æ' => Some("ae"),
        'œ' => Some("oe"),
        _ => None,
    }
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn trim_edge_separators(text: &str) -> String {
    text.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '–' | '—' | '|' | '/'))
        .trim()
        .to_string()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Link, WatchEndpoint};

    fn line(start: f64, end: f64, text: &str) -> LyricLine {
        LyricLine {
            start_secs: start,
            end_secs: end,
            text: text.to_string(),
        }
    }

    fn seg(primary_ms: u64, counterpart_ms: u64, duration_ms: u64) -> Segment {
        Segment {
            primary_start_ms: primary_ms,
            counterpart_start_ms: counterpart_ms,
            duration_ms,
        }
    }

    fn make_item(kind: ItemKind, title: &str, artists: &[&str], video_id: &str) -> Item {
        Item {
            key: format!("{kind:?}:{video_id}"),
            kind,
            title: title.to_string(),
            artists: artists
                .iter()
                .map(|name| Link {
                    text: (*name).to_string(),
                    browse: None,
                })
                .collect(),
            album: None,
            details: Vec::new(),
            thumbs: Vec::new(),
            duration: Some("3:20".to_string()),
            plays: None,
            explicit: false,
            unavailable: false,
            video_id: Some(video_id.to_string()),
            playlist_id: None,
            set_video_id: None,
            play: Some(WatchEndpoint {
                video_id: Some(video_id.to_string()),
                playlist_id: None,
                params: None,
                index: None,
            }),
            shuffle: None,
            radio: None,
            browse: None,
            like_status: None,
            in_library: None,
            library_tokens: None,
            colour: None,
        }
    }

    // -- place_lines --------------------------------------------------------

    #[test]
    fn place_lines_intro_offset_shifts_linearly() {
        let lines = vec![
            line(10.0, 14.0, "First line"),
            line(15.0, 19.5, "Second line"),
            line(20.0, 24.0, "Third line"),
        ];
        // Video has a 15-second cinematic intro before song starts at 0s.
        let segments = vec![seg(0, 15_000, 180_000)];

        let placed = place_lines(&lines, &segments);
        assert_eq!(placed.len(), 3);
        assert!((placed[0].start_secs - 25.0).abs() < 1e-9);
        assert!((placed[0].end_secs - 29.0).abs() < 1e-9);
        assert!((placed[1].start_secs - 30.0).abs() < 1e-9);
        assert!((placed[1].end_secs - 34.5).abs() < 1e-9);
        assert!((placed[2].start_secs - 35.0).abs() < 1e-9);
        assert!((placed[2].end_secs - 39.0).abs() < 1e-9);
    }

    #[test]
    fn place_lines_multi_segment_video_skit_gap() {
        // Song [0..50] -> Video [10..60] (+10s)
        // Video has a 20s skit at [60..80]
        // Song [50..120] -> Video [80..150] (+30s)
        // Pass unsorted to verify sorting.
        let segments = vec![seg(50_000, 80_000, 70_000), seg(0, 10_000, 50_000)];
        let lines = vec![
            line(5.0, 10.0, "Verse 1"),
            line(45.0, 50.0, "Right before skit"),
            line(50.0, 55.0, "Right after skit"),
            line(100.0, 105.0, "Chorus"),
        ];

        let placed = place_lines(&lines, &segments);
        assert_eq!(placed.len(), 4);
        assert!((placed[0].start_secs - 15.0).abs() < 1e-9);
        assert!((placed[0].end_secs - 20.0).abs() < 1e-9);
        // Line ending right on the seam finishes at 60s before the skit.
        assert!((placed[1].start_secs - 55.0).abs() < 1e-9);
        assert!((placed[1].end_secs - 60.0).abs() < 1e-9);
        // Line starting right on the seam begins at 80s after the skit.
        assert!((placed[2].start_secs - 80.0).abs() < 1e-9);
        assert!((placed[2].end_secs - 85.0).abs() < 1e-9);
        assert!((placed[3].start_secs - 130.0).abs() < 1e-9);
        assert!((placed[3].end_secs - 135.0).abs() < 1e-9);
    }

    #[test]
    fn place_lines_handles_before_gap_after_and_monotonic_clamping() {
        // Seg 0: song [10..60] -> video [2..52] (offset -8s; first 8s trimmed in video)
        // Song gap [60..80] cut completely in video (video stays at 52s)
        // Seg 1: song [80..120] -> video [52..92] (offset -28s)
        let segments = vec![seg(10_000, 2_000, 50_000), seg(80_000, 52_000, 40_000)];
        let lines = vec![
            // Before first segment: clamped non-negative.
            line(2.0, 6.0, "Before start"),
            line(9.0, 12.0, "Crosses first start"),
            // Inside seg 0.
            line(30.0, 35.0, "Middle"),
            // In cut song gap [60..80]: clamped cleanly to cut point 52s.
            line(65.0, 70.0, "Cut verse"),
            // Inside seg 1.
            line(80.0, 85.0, "Resumes after cut"),
            // After last segment: extrapolates using last segment offset (-28s).
            line(130.0, 128.0, "Outro with inverted end"),
        ];

        let placed = place_lines(&lines, &segments);
        assert_eq!(placed.len(), 6);

        assert_eq!(placed[0].start_secs, 0.0);
        assert_eq!(placed[0].end_secs, 0.0);

        assert!((placed[1].start_secs - 1.0).abs() < 1e-9);
        assert!((placed[1].end_secs - 4.0).abs() < 1e-9);

        assert!((placed[2].start_secs - 22.0).abs() < 1e-9);
        assert!((placed[2].end_secs - 27.0).abs() < 1e-9);

        // Cut verse maps to cut point 52.0..52.0 without breaking monotonicity.
        assert!((placed[3].start_secs - 52.0).abs() < 1e-9);
        assert!((placed[3].end_secs - 52.0).abs() < 1e-9);

        assert!((placed[4].start_secs - 52.0).abs() < 1e-9);
        assert!((placed[4].end_secs - 57.0).abs() < 1e-9);

        // After last segment: 130 - 28 = 102; inverted end clamped to >= start.
        assert!((placed[5].start_secs - 102.0).abs() < 1e-9);
        assert!((placed[5].end_secs - 102.0).abs() < 1e-9);

        // Global monotonicity invariant.
        for pair in placed.windows(2) {
            assert!(pair[0].start_secs <= pair[0].end_secs);
            assert!(pair[0].start_secs <= pair[1].start_secs);
        }
        assert!(placed.last().unwrap().start_secs <= placed.last().unwrap().end_secs);
    }

    #[test]
    fn place_lines_clamps_backward_segment_jump_monotonically() {
        // Pathological segment map where seg 1 jumps backward in video time.
        let segments = vec![seg(0, 30_000, 30_000), seg(30_000, 20_000, 30_000)];
        let lines = vec![
            line(25.0, 28.0, "High timestamp"),
            line(35.0, 38.0, "Would jump backward"),
        ];

        let placed = place_lines(&lines, &segments);
        assert!((placed[0].start_secs - 55.0).abs() < 1e-9);
        assert!((placed[1].start_secs - 55.0).abs() < 1e-9);
        assert!(placed[1].end_secs >= placed[1].start_secs);
    }

    // -- parts_between ------------------------------------------------------

    #[test]
    fn parts_between_merges_unsorted_and_overlapping_skips() {
        // Video is 200s, studio song is 150s.
        // Skips: intro [0, 15], overlapping mid-video skits [70, 95] and [80, 105] -> [70, 105] (35s).
        // Total non-music = 50s, remaining music = 150s == song_duration_secs.
        let skips = [(70.0, 95.0), (0.0, 15.0), (80.0, 105.0)];
        let segments = parts_between(&skips, 150.0, 200.0);

        assert_eq!(
            segments,
            vec![seg(0, 15_000, 55_000), seg(55_000, 105_000, 95_000)]
        );
    }

    #[test]
    fn parts_between_accepts_small_tolerance_and_rejects_mismatches() {
        // Video fades out 4s early (within -5s tolerance): 196s remaining vs 200s song.
        let ok_shorter = parts_between(&[(0.0, 20.0)], 200.0, 216.0);
        assert_eq!(ok_shorter, vec![seg(0, 20_000, 196_000)]);

        // Remaining music is 2.5s longer than song (within +3s tolerance).
        let ok_longer = parts_between(&[(0.0, 20.0)], 200.0, 222.5);
        assert_eq!(ok_longer, vec![seg(0, 20_000, 202_500)]);

        // Remaining music is 10s longer than song -> rejected (empty so caller sets unsure = true).
        assert!(parts_between(&[(0.0, 10.0)], 200.0, 220.0).is_empty());

        // Remaining music is 10s shorter than song -> rejected.
        assert!(parts_between(&[(0.0, 30.0)], 200.0, 220.0).is_empty());

        // Empty skips -> empty.
        assert!(parts_between(&[], 200.0, 200.0).is_empty());
    }

    // -- SponsorBlock response parsing & caching invariant ------------------

    #[test]
    fn sponsorblock_response_preserves_none_found_vs_transient_error_invariant() {
        // 404 -> NoneFound (cacheable).
        assert_eq!(
            parse_sponsorblock_response(404, ""),
            SponsorBlockResult::NoneFound
        );

        // 200 with empty JSON array -> NoneFound (cacheable).
        assert_eq!(
            parse_sponsorblock_response(200, "[]"),
            SponsorBlockResult::NoneFound
        );

        // 200 with valid segments (sorted, ignores non-skip actionType / zero-length POI).
        let body = r#"[
            {"segment": [90.0, 110.5], "actionType": "skip"},
            {"segment": [45.0, 45.0], "actionType": "poi"},
            {"segment": [0.0, 18.25], "actionType": "skip"},
            {"segment": [0.0, 0.0], "actionType": "full"}
        ]"#;
        assert_eq!(
            parse_sponsorblock_response(200, body),
            SponsorBlockResult::Segments(vec![(0.0, 18.25), (90.0, 110.5)])
        );

        // 429, 5xx, malformed 200 -> TransientError (NEVER cached as NoneFound).
        assert!(matches!(
            parse_sponsorblock_response(429, ""),
            SponsorBlockResult::TransientError(_)
        ));
        assert!(matches!(
            parse_sponsorblock_response(500, ""),
            SponsorBlockResult::TransientError(_)
        ));
        assert!(matches!(
            parse_sponsorblock_response(503, ""),
            SponsorBlockResult::TransientError(_)
        ));
        assert!(matches!(
            parse_sponsorblock_response(200, "<html>gateway error</html>"),
            SponsorBlockResult::TransientError(_)
        ));
    }

    #[tokio::test]
    async fn fetch_sponsorblock_skips_handles_http_status_codes_over_loopback() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        async fn serve_once(status_line: &'static str, body: &'static str) -> String {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                if let Ok((mut stream, _)) = listener.accept().await {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf).await;
                    let response = format!(
                        "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                }
            });
            format!("http://{addr}/api/skipSegments")
        }

        let client = reqwest::Client::new();

        let url_404 = serve_once("404 Not Found", "Not Found").await;
        assert_eq!(
            fetch_sponsorblock_skips_from_url(&client, &url_404, "abc12345678").await,
            SponsorBlockResult::NoneFound
        );

        let url_503 = serve_once("503 Service Unavailable", "overloaded").await;
        assert!(matches!(
            fetch_sponsorblock_skips_from_url(&client, &url_503, "abc12345678").await,
            SponsorBlockResult::TransientError(_)
        ));

        let url_429 = serve_once("429 Too Many Requests", "slow down").await;
        assert!(matches!(
            fetch_sponsorblock_skips_from_url(&client, &url_429, "abc12345678").await,
            SponsorBlockResult::TransientError(_)
        ));

        let url_200 = serve_once("200 OK", r#"[{"segment":[0.0,12.5],"actionType":"skip"}]"#).await;
        assert_eq!(
            fetch_sponsorblock_skips_from_url(&client, &url_200, "abc12345678").await,
            SponsorBlockResult::Segments(vec![(0.0, 12.5)])
        );
    }

    // -- active_line_index, nudge_offset, line_up_offset --------------------

    #[test]
    fn active_line_index_and_sync_offset_controls() {
        let lines = vec![
            line(10.0, 14.0, "Line 0"),
            line(14.5, 18.0, "Line 1"),
            line(20.3, 25.0, "Line 2"),
        ];

        // Before first line -> None.
        assert_eq!(active_line_index(&lines, 9.99, 0.0), None);
        // Exact boundary and mid-line.
        assert_eq!(active_line_index(&lines, 10.0, 0.0), Some(0));
        assert_eq!(active_line_index(&lines, 14.2, 0.0), Some(0));
        assert_eq!(active_line_index(&lines, 14.5, 0.0), Some(1));
        assert_eq!(active_line_index(&lines, 30.0, 0.0), Some(2));

        // Positive offset shifts lyrics earlier (advances effective time).
        assert_eq!(active_line_index(&lines, 8.0, 2.0), Some(0));
        // Negative offset shifts lyrics later (delays effective time).
        assert_eq!(active_line_index(&lines, 11.0, -2.0), None);

        // line_up_offset aligns target line with current playback position (even on IEEE-754 edge).
        let pos = 18.1;
        let offset = line_up_offset(lines[2].start_secs, pos);
        assert!((pos + offset - lines[2].start_secs).abs() < 1e-12);
        assert_eq!(active_line_index(&lines, pos, offset), Some(2));

        // Clamping on line_up_offset.
        assert_eq!(line_up_offset(50.0, 10.0), MAX_SYNC_OFFSET_SECS);
        assert_eq!(line_up_offset(5.0, 40.0), MIN_SYNC_OFFSET_SECS);

        // nudge_offset rounds cleanly to 2 decimal places and clamps to [-15, 15].
        assert_eq!(nudge_offset(0.1, 0.2), 0.3);
        assert_eq!(nudge_offset(-0.25, 0.25), 0.0);
        assert_eq!(nudge_offset(14.8, 0.5), MAX_SYNC_OFFSET_SECS);
        assert_eq!(nudge_offset(-14.9, -0.5), MIN_SYNC_OFFSET_SECS);
        assert_eq!(nudge_offset(1.234, 0.004), 1.24);
    }

    // -- clean_video_title, song_search_query, match_song_candidate ---------

    #[test]
    fn clean_video_title_strips_noise_and_preserves_version_markers() {
        assert_eq!(
            clean_video_title("Blinding Lights (Official Music Video)"),
            "Blinding Lights"
        );
        assert_eq!(
            clean_video_title("Take On Me [Official Video] [4K Remastered 2019]"),
            "Take On Me"
        );
        assert_eq!(
            clean_video_title("Bad Guy (Official Audio) [HD] (Lyrics)"),
            "Bad Guy"
        );
        assert_eq!(
            clean_video_title("Sicko Mode (feat. Drake) (Official Music Video)"),
            "Sicko Mode"
        );
        assert_eq!(
            clean_video_title("See You Again ft. Charlie Puth [Official Video]"),
            "See You Again"
        );
        assert_eq!(
            clean_video_title("Shallow (From A Star Is Born) (Official Music Video)"),
            "Shallow"
        );
        // Preserves version markers and literal song titles.
        assert_eq!(
            clean_video_title("Despacito (Remix) ft. Justin Bieber (Official Audio)"),
            "Despacito (Remix)"
        );
        assert_eq!(
            clean_video_title("Creep (Acoustic) [Official Video]"),
            "Creep (Acoustic)"
        );
        assert_eq!(
            clean_video_title("Video Games (Official Music Video)"),
            "Video Games"
        );
        assert_eq!(clean_video_title("No Small Feat"), "No Small Feat");
    }

    #[test]
    fn song_search_query_cleans_and_deduplicates_artist() {
        assert_eq!(
            song_search_query("Blinding Lights (Official Music Video)", "The Weeknd"),
            "Blinding Lights The Weeknd"
        );
        assert_eq!(
            song_search_query(
                "The Weeknd - Blinding Lights (Official Music Video)",
                "The Weeknd"
            ),
            "The Weeknd - Blinding Lights"
        );
        assert_eq!(
            song_search_query("Blinding Lights (Official Audio)", "The Weeknd - Topic"),
            "Blinding Lights The Weeknd"
        );
    }

    #[test]
    fn match_song_candidate_matches_studio_song_and_rejects_mismatched_versions() {
        let candidates = vec![
            make_item(
                ItemKind::Video,
                "Blinding Lights",
                &["The Weeknd"],
                "vid_01",
            ),
            make_item(
                ItemKind::Song,
                "Blinding Lights (Karaoke Version)",
                &["The Weeknd"],
                "karaoke_01",
            ),
            make_item(
                ItemKind::Song,
                "Blinding Lights (Remix)",
                &["The Weeknd", "Rosalía"],
                "remix_01",
            ),
            make_item(
                ItemKind::Song,
                "Blinding Lights (Acoustic Cover)",
                &["The Weeknd"],
                "cover_01",
            ),
            make_item(
                ItemKind::Song,
                "Blinding Lights",
                &["Sing King Karaoke"],
                "karaoke_artist_01",
            ),
            make_item(
                ItemKind::Song,
                "Blinding Lights",
                &["The Weeknd"],
                "song_studio",
            ),
        ];

        assert_eq!(
            match_song_candidate(
                "Blinding Lights (Official Music Video)",
                "TheWeekndVEVO",
                &candidates
            ),
            Some("song_studio".to_string())
        );

        // When only remix/karaoke/cover exist for a studio video, return None.
        let bad_only = candidates[..5].to_vec();
        assert_eq!(
            match_song_candidate(
                "Blinding Lights (Official Music Video)",
                "The Weeknd",
                &bad_only
            ),
            None
        );

        // When the target video IS a remix, match the remix and reject the original.
        assert_eq!(
            match_song_candidate(
                "Blinding Lights (Remix) (Official Audio)",
                "The Weeknd",
                &candidates
            ),
            Some("remix_01".to_string())
        );
    }

    #[test]
    fn match_song_candidate_handles_artist_in_title_and_diacritics() {
        // Aggregator channel uploads "Artist - Title (Official Music Video)".
        let candidates = vec![
            make_item(
                ItemKind::Song,
                "Lucid Dreams (Live)",
                &["Juice WRLD"],
                "live_id",
            ),
            make_item(ItemKind::Song, "Lucid Dreams", &["Juice WRLD"], "studio_id"),
        ];
        assert_eq!(
            match_song_candidate(
                "Juice WRLD - Lucid Dreams (Official Music Video)",
                "Lyrical Lemonade",
                &candidates
            ),
            Some("studio_id".to_string())
        );

        // Diacritics & apostrophes normalize cleanly.
        let diacritic_candidates = vec![make_item(ItemKind::Song, "Halo", &["Beyoncé"], "halo_id")];
        assert_eq!(
            match_song_candidate("Halo (Official Video)", "Beyonce", &diacritic_candidates),
            Some("halo_id".to_string())
        );

        // Reject different song by same artist ("Stay" vs "Stay With Me").
        let wrong_song = vec![make_item(
            ItemKind::Song,
            "Stay With Me",
            &["The Weeknd"],
            "wrong_id",
        )];
        assert_eq!(
            match_song_candidate("Stay (Official Video)", "The Weeknd", &wrong_song),
            None
        );
    }

    #[test]
    fn resolve_video_alignment_covers_youtube_sponsorblock_partial_and_exact_length() {
        // 1. Exact-length video with no SponsorBlock skips -> aligned identity (e.g. Housewife MV 210s vs 209s)
        let exact = resolve_video_alignment(&[], &[], 209.0, 210.0).expect("exact length aligns");
        assert!(exact.segments.is_empty());
        assert!(!exact.aligned_by_sponsorblock);

        // 2. Video with 23s intro + 40s outro matched via SponsorBlock (200s music == 200s studio)
        let sb_match = resolve_video_alignment(&[], &[(0.0, 23.0), (223.0, 263.0)], 200.0, 263.0)
            .expect("SponsorBlock exact match");
        assert!(sb_match.aligned_by_sponsorblock);
        assert_eq!(sb_match.segments.len(), 1);
        assert_eq!(sb_match.segments[0].primary_start_ms, 0);
        assert_eq!(sb_match.segments[0].counterpart_start_ms, 23_000);

        // 3. Partial YouTube segmentMap extended smoothly to video end (or next SponsorBlock stop)
        let partial_yt = vec![Segment {
            primary_start_ms: 0,
            counterpart_start_ms: 15_000,
            duration_ms: 90_000,
        }];
        let extended = resolve_video_alignment(&partial_yt, &[(215.0, 240.0)], 200.0, 240.0)
            .expect("partial segment extends to SponsorBlock outro");
        assert!(!extended.aligned_by_sponsorblock);
        assert_eq!(extended.segments[0].duration_ms, 200_000);

        // 4. Unaligned video (30s longer with no skips or YouTube segments) -> None (triggers unsure one-click line-up)
        assert_eq!(resolve_video_alignment(&[], &[], 200.0, 235.0), None);

        // 5. Wide line_up_video_offset supports long intros + 300ms reaction time
        assert_eq!(line_up_video_offset(10.0, 45.3), -35.0);
        assert_eq!(nudge_offset_wide(-35.0, 0.25), -34.75);
    }
}

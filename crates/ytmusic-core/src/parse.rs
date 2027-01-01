//! Clean-room parser for YouTube Music Innertube JSON responses.
//!
//! Transforms raw `serde_json::Value` payloads from browse, search, search
//! suggestions, continuations, watch-next queues, lyrics, playlist dialogs,
//! and account menu endpoints into normalized catalog and playback types.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::types::{
    Account, AccountInfo, BrowseTarget, ChannelInfo, Chip, Header, Identity, Item, ItemKind,
    LikeStatus, Link, LyricLine, Lyrics, Page, PlaylistOption, QueueItem, SearchSuggestion,
    Section, SectionLayout, Segment, Thumbnail, Track, Trend, VideoType, WatchEndpoint,
};

const SHUFFLE_PARAMS: &str = "wAEB8gECKAE%3D";
const MAX_SEARCH_DEPTH: usize = 16;

static DURATION_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(\d{1,3}(:\d{2}){1,2}|(\d+\s*(hr|hrs|hour|hours|min|mins|minute|minutes|sec|secs|second|seconds)\b\s*)+(left)?)$",
    )
    .expect("valid duration regex")
});

static PLAYS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(plays?|views?|streams?)$").expect("valid plays regex"));

static YEAR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(19|20)\d{2}$").expect("valid year regex"));

static TYPE_WORD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(song|video|album|single|ep|playlist|artist|profile|podcast|episode|station|audiobook|chart)s?$",
    )
    .expect("valid type word regex")
});

static SEPARATOR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(,|&|x|and|·|•)?$").expect("valid separator regex"));

// ---------------------------------------------------------------------------
// Public Types & Utility Functions
// ---------------------------------------------------------------------------

/// Parsed watch-next playback queue, navigation tabs, and audio/video segment map.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedQueue {
    pub items: Vec<QueueItem>,
    pub current_index: Option<usize>,
    pub playlist_id: Option<String>,
    pub lyrics_browse_id: Option<String>,
    pub related_browse_id: Option<String>,
    pub continuation: Option<String>,
    /// Maps a primary `video_id` to `(counterpart_video_id, alignment_segments)`.
    pub counterpart_segments: HashMap<String, (String, Vec<Segment>)>,
}

/// Infers an [`ItemKind`] from a YouTube Music browse or playlist identifier.
pub fn kind_of_browse(id: &str) -> ItemKind {
    if id.starts_with("MPREb_") || id.starts_with("MPRE") || id.starts_with("OLAK5uy_") {
        ItemKind::Album
    } else if id.starts_with("VL")
        || id.starts_with("PL")
        || id == "LM"
        || id == "LL"
        || id == "WL"
        || id.starts_with("RDCLAK")
        || id.starts_with("RD")
        || id == "FEmusic_liked_videos"
    {
        ItemKind::Playlist
    } else if id.starts_with("UC") || id.starts_with("MPAD") || id.starts_with("MPLAUC") {
        ItemKind::Artist
    } else if id.starts_with("MPSPP") || id.starts_with("MPSP") {
        ItemKind::Podcast
    } else if id.starts_with("MPED") {
        ItemKind::Episode
    } else if id.starts_with("FEmusic_moods_and_genres") {
        ItemKind::Mood
    } else {
        ItemKind::Other
    }
}

/// Picks the best thumbnail URL for a requested minimum dimension.
///
/// When `min_size > 0`, prefers the smallest thumbnail whose largest dimension
/// meets or exceeds `min_size`, falling back to the largest available thumbnail.
/// When `min_size == 0`, returns the largest available thumbnail.
pub fn best_thumbnail(thumbs: &[Thumbnail], min_size: u32) -> Option<&str> {
    let valid: Vec<&Thumbnail> = thumbs.iter().filter(|t| !t.url.is_empty()).collect();
    if valid.is_empty() {
        return None;
    }

    let dim = |t: &&Thumbnail| t.width.max(t.height);

    if min_size > 0
        && let Some(best) = valid
            .iter()
            .filter(|t| dim(t) >= min_size)
            .min_by_key(|t| dim(t))
    {
        return Some(best.url.as_str());
    }

    // `max_by_key` breaks ties in favor of the last entry (highest res in API order).
    valid.iter().max_by_key(|t| dim(t)).map(|t| t.url.as_str())
}

/// Where the size starts and ends in the address of a picture that Google serves in any size, as in
/// `…=w226-h226-l90-rj`.
fn size_in(url: &str) -> Option<(usize, usize)> {
    let digits = |from: usize| {
        let count = url[from..].bytes().take_while(u8::is_ascii_digit).count();
        (count > 0).then_some(from + count)
    };
    let start = url.rfind("=w")?;
    let width_end = digits(start + 2)?;
    let height = url[width_end..].strip_prefix("-h")?;
    Some((start, digits(url.len() - height.len())?))
}

/// The address of a picture without its size, by which it can be known in all of them.
#[must_use]
pub fn picture_base(url: &str) -> &str {
    size_in(url).map_or(url, |(start, _)| &url[..start])
}

/// Adds a larger version of a square sleeve that was only sent small, as lists of songs do.
pub fn add_large_sleeve(thumbs: &mut Vec<Thumbnail>, side: u32) {
    let Some(largest) = thumbs.iter().max_by_key(|thumb| thumb.width) else {
        return;
    };
    if largest.width < side && largest.width == largest.height && size_in(&largest.url).is_some() {
        let url = sized_picture(&largest.url, side);
        thumbs.push(Thumbnail {
            url,
            width: side,
            height: side,
        });
    }
}

/// The same picture in another size, if there is a choice.
#[must_use]
pub fn sized_picture(url: &str, side: u32) -> String {
    size_in(url).map_or_else(
        || url.to_owned(),
        |(start, end)| format!("{}=w{side}-h{side}{}", &url[..start], &url[end..]),
    )
}

/// The small picture that a page takes its light and its colours from, the same for a sleeve wherever it
/// is shown.
#[must_use]
pub fn light_source(thumbs: &[Thumbnail]) -> Option<String> {
    let first = thumbs.iter().find(|thumb| !thumb.url.is_empty())?;
    Some(sized_picture(&first.url, 120))
}

// ---------------------------------------------------------------------------
// Public Page & Endpoint Parsers
// ---------------------------------------------------------------------------

/// Parses a YouTube Music `/youtubei/v1/browse` response into a normalized [`Page`].
pub fn parse_browse_page(raw: &Value) -> Page {
    let contents = &raw["contents"];
    let two_col = contents.get("twoColumnBrowseResultsRenderer");

    let tabs = contents
        .get("singleColumnBrowseResultsRenderer")
        .and_then(|v| v.get("tabs"))
        .or_else(|| {
            contents
                .get("tabbedSearchResultsRenderer")
                .and_then(|v| v.get("tabs"))
        })
        .or_else(|| two_col.and_then(|v| v.get("tabs")))
        .and_then(Value::as_array);

    let selected_tab = tabs.and_then(|list| {
        list.iter()
            .find(|entry| entry["tabRenderer"]["selected"].as_bool() == Some(true))
            .or_else(|| list.first())
    });

    let primary_list = selected_tab
        .and_then(|tab| tab["tabRenderer"]["content"].get("sectionListRenderer"))
        .or_else(|| contents.get("sectionListRenderer"));

    let secondary_list = two_col
        .and_then(|v| v.get("secondaryContents"))
        .and_then(|v| v.get("sectionListRenderer"));

    let active_list = secondary_list.or(primary_list);

    let header = parse_header(raw);

    let mut chips = primary_list
        .map(|list| parse_chips(&list["header"]))
        .unwrap_or_default();
    if chips.is_empty()
        && let Some(list) = active_list
    {
        chips = parse_chips(&list["header"]);
    }

    let mut sections = active_list
        .and_then(|list| list.get("contents"))
        .map(parse_sections)
        .unwrap_or_default();

    // Fallback when a tab contains a direct shelf or grid without a sectionListRenderer.
    if sections.is_empty()
        && let Some(tab_content) = selected_tab.map(|t| &t["tabRenderer"]["content"])
        && let Some(extra) = parse_section_node(tab_content, 0)
    {
        sections.extend(extra);
    }

    // Populate album-track artist names from the album header when the track row omits
    // the artist text but references the same artist channel in its overflow menu.
    if let Some(ref hdr) = header
        && hdr.kind == ItemKind::Album
        && !hdr.by.is_empty()
    {
        fill_album_track_artists(&mut sections, &hdr.by);
    }

    let continuation = active_list.and_then(parse_section_continuation);

    Page {
        header,
        chips,
        sections,
        continuation,
    }
}

/// Parses a YouTube Music continuation response into a [`Page`] containing the next
/// batch of sections/items and any subsequent continuation token.
pub fn parse_continuation(raw: &Value) -> Page {
    if let Some(cc) = raw.get("continuationContents") {
        if let Some(list) = cc.get("sectionListContinuation") {
            let chips = parse_chips(&list["header"]);
            let sections = list.get("contents").map(parse_sections).unwrap_or_default();
            let continuation = parse_section_continuation(list);
            return Page {
                header: None,
                chips,
                sections,
                continuation,
            };
        }

        for (key, default_layout) in [
            ("musicPlaylistShelfContinuation", SectionLayout::Tracks),
            ("musicShelfContinuation", SectionLayout::Tracks),
            ("gridContinuation", SectionLayout::Grid),
        ] {
            if let Some(flat) = cc.get(key) {
                let raw_nodes = flat.get("contents").or_else(|| flat.get("items"));
                let items = raw_nodes.map(parse_items).unwrap_or_default();
                let continuation = parse_section_continuation(flat);
                let layout = infer_flat_layout(raw_nodes, &items, default_layout);
                let sections = if items.is_empty() {
                    Vec::new()
                } else {
                    vec![Section {
                        key: format!("continuation:{key}"),
                        title: None,
                        strapline: None,
                        text: None,
                        layout,
                        items,
                        more: None,
                        continuation: continuation.clone(),
                    }]
                };
                return Page {
                    header: None,
                    chips: Vec::new(),
                    sections,
                    continuation,
                };
            }
        }
    }

    let actions = raw
        .get("onResponseReceivedActions")
        .or_else(|| raw.get("onResponseReceivedCommands"))
        .and_then(Value::as_array);

    if let Some(actions) = actions {
        let mut appended: Vec<&Value> = Vec::new();
        for action in actions {
            if let Some(items) = action["appendContinuationItemsAction"]["continuationItems"]
                .as_array()
                .or_else(|| {
                    action["reloadContinuationItemsCommand"]["continuationItems"].as_array()
                })
            {
                appended.extend(items.iter());
            }
        }

        let continuation = continuation_in_slice(&appended);
        let direct_items = parse_items_slice(&appended);
        if !direct_items.is_empty() {
            let layout = infer_slice_layout(&appended, &direct_items, SectionLayout::Tracks);
            return Page {
                header: None,
                chips: Vec::new(),
                sections: vec![Section {
                    key: "continuation:items".to_string(),
                    title: None,
                    strapline: None,
                    text: None,
                    layout,
                    items: direct_items,
                    more: None,
                    continuation: continuation.clone(),
                }],
                continuation,
            };
        }

        let sections = parse_sections_slice(&appended);
        return Page {
            header: None,
            chips: Vec::new(),
            sections,
            continuation,
        };
    }

    Page {
        header: None,
        chips: Vec::new(),
        sections: Vec::new(),
        continuation: None,
    }
}

/// Parses a YouTube Music `/youtubei/v1/search` response into a normalized [`Page`].
///
/// Handles `tabbedSearchResultsRenderer` tabs, search filter chips, Top Result
/// (`musicCardShelfRenderer` as [`SectionLayout::Feature`]), spell-correction and
/// info notices (`didYouMeanRenderer`, `showingResultsForRenderer`, `messageRenderer`
/// as [`SectionLayout::Message`]), and cross-section deduplication of identical items.
pub fn parse_search_page(raw: &Value) -> Page {
    if raw.get("contents").is_none()
        && (raw.get("continuationContents").is_some()
            || raw.get("onResponseReceivedActions").is_some()
            || raw.get("onResponseReceivedCommands").is_some())
    {
        let mut page = parse_continuation(raw);
        deduplicate_sections(&mut page.sections);
        return page;
    }

    let contents = &raw["contents"];
    let tabs = contents
        .get("tabbedSearchResultsRenderer")
        .and_then(|v| v.get("tabs"))
        .or_else(|| {
            contents
                .get("singleColumnBrowseResultsRenderer")
                .and_then(|v| v.get("tabs"))
        })
        .and_then(Value::as_array);

    let selected_tab = tabs.and_then(|list| {
        list.iter()
            .find(|entry| entry["tabRenderer"]["selected"].as_bool() == Some(true))
            .or_else(|| list.first())
    });

    let section_list = selected_tab
        .and_then(|tab| tab["tabRenderer"]["content"].get("sectionListRenderer"))
        .or_else(|| contents.get("sectionListRenderer"));

    let header = parse_header(raw);
    let chips = section_list
        .map(|list| parse_chips(&list["header"]))
        .unwrap_or_default();

    let mut sections = section_list
        .and_then(|list| list.get("contents"))
        .map(parse_sections)
        .unwrap_or_default();

    coalesce_untitled_search_sections(&mut sections);
    deduplicate_sections(&mut sections);

    let continuation = section_list.and_then(parse_section_continuation);

    Page {
        header,
        chips,
        sections,
        continuation,
    }
}

/// Parses a YouTube Music `/youtubei/v1/music/get_search_suggestions` response.
pub fn parse_suggestions(raw: &Value) -> Vec<SearchSuggestion> {
    let mut out = Vec::new();
    let Some(sections) = raw.get("contents").and_then(Value::as_array) else {
        return out;
    };

    for section in sections {
        let Some(entries) = section["searchSuggestionsSectionRenderer"]["contents"].as_array()
        else {
            continue;
        };

        for (idx, node) in entries.iter().enumerate() {
            let suggestion = node
                .get("searchSuggestionRenderer")
                .or_else(|| node.get("historySuggestionRenderer"));

            if let Some(s) = suggestion {
                let query = s["navigationEndpoint"]["searchEndpoint"]["query"]
                    .as_str()
                    .map(str::trim)
                    .filter(|q| !q.is_empty())
                    .map(str::to_owned)
                    .or_else(|| runs_text_opt(&s["suggestion"]));

                if let Some(text) = query {
                    out.push(SearchSuggestion { text, item: None });
                }
            } else if let Some(item) = parse_item(node, idx) {
                let text = item.title.clone();
                out.push(SearchSuggestion {
                    text,
                    item: Some(item),
                });
            }
        }
    }

    out
}

/// Parses a YouTube Music `/youtubei/v1/next` (watch-next or queue continuation) response.
///
/// Extracts `playlistPanelVideoRenderer` entries, `playlistPanelVideoWrapperRenderer`
/// primary/counterpart pairs with `segmentMap.segment` alignment spans, automix items,
/// active queue index, continuation token, and Lyrics / Related tab browse IDs.
pub fn parse_queue(raw: &Value) -> ParsedQueue {
    let mut parsed = ParsedQueue::default();

    // Extract Lyrics & Related browse IDs from watch-next tabs when present.
    if let Some(watch_tabs) = find_key(raw, "watchNextTabbedResultsRenderer") {
        parse_watch_tabs(watch_tabs, &mut parsed);
    }

    // Locate the playlist panel in either standard watch-next or continuation payloads.
    let panel = find_key(raw, "playlistPanelRenderer").or_else(|| {
        raw.get("continuationContents")
            .and_then(|cc| cc.get("playlistPanelContinuation"))
    });

    if let Some(panel) = panel {
        parse_queue_panel(panel, &mut parsed);
    } else if let Some(actions) = raw
        .get("onResponseReceivedActions")
        .or_else(|| raw.get("onResponseReceivedCommands"))
        .and_then(Value::as_array)
    {
        let mut appended: Vec<&Value> = Vec::new();
        for action in actions {
            if let Some(items) = action["appendContinuationItemsAction"]["continuationItems"]
                .as_array()
                .or_else(|| {
                    action["reloadContinuationItemsCommand"]["continuationItems"].as_array()
                })
            {
                appended.extend(items.iter());
            }
        }
        parse_queue_entries(&appended, false, &mut parsed);
        if parsed.continuation.is_none() {
            parsed.continuation = continuation_in_slice(&appended);
        }
    }

    // Check top-level or musicQueueRenderer automix arrays if present.
    if let Some(queue_renderer) = find_key(raw, "musicQueueRenderer")
        && let Some(automix) = queue_renderer.get("automixItems").and_then(Value::as_array)
    {
        let refs: Vec<&Value> = automix.iter().collect();
        parse_queue_entries(&refs, true, &mut parsed);
    }
    if let Some(automix) = raw.get("automixItems").and_then(Value::as_array) {
        let refs: Vec<&Value> = automix.iter().collect();
        parse_queue_entries(&refs, true, &mut parsed);
    }

    // Fallback playlist ID from currentVideoEndpoint or queue items.
    if parsed.playlist_id.is_none() {
        parsed.playlist_id =
            non_empty_str(&raw["currentVideoEndpoint"]["watchEndpoint"]["playlistId"])
                .or_else(|| {
                    parsed
                        .current_index
                        .and_then(|i| parsed.items.get(i))
                        .and_then(|item| item.track.playlist_id.clone())
                })
                .or_else(|| {
                    parsed
                        .items
                        .iter()
                        .find_map(|item| item.track.playlist_id.clone())
                });
    }

    parsed
}

/// Parses a YouTube Music `/youtubei/v1/playlist/get_add_to_playlist` response.
pub fn parse_playlist_options(raw: &Value) -> Vec<PlaylistOption> {
    let Some(renderer) = find_key(raw, "addToPlaylistRenderer") else {
        return Vec::new();
    };
    let Some(playlists) = renderer.get("playlists").and_then(Value::as_array) else {
        return Vec::new();
    };

    playlists
        .iter()
        .filter_map(|entry| {
            let opt = entry.get("playlistAddToOptionRenderer")?;
            let id = non_empty_str(&opt["playlistId"])?;
            let title = runs_text(&opt["title"]);
            let thumbs = {
                let t = parse_thumbs(&opt["thumbnail"]);
                if t.is_empty() { parse_thumbs(opt) } else { t }
            };
            let contains = opt["containsSelectedVideos"].as_str() == Some("ALL");
            Some(PlaylistOption {
                id,
                title,
                thumbs,
                contains,
            })
        })
        .collect()
}

/// Parses a YouTube Music `/youtubei/v1/account/account_menu` response.
pub fn parse_account_info(raw: &Value) -> AccountInfo {
    let Some(header) = find_key(raw, "activeAccountHeaderRenderer") else {
        return AccountInfo::default();
    };

    let name = runs_text_opt(&header["accountName"]);
    let handle =
        runs_text_opt(&header["channelHandle"]).or_else(|| runs_text_opt(&header["email"]));
    let thumbs = parse_thumbs(&header["accountPhoto"]);
    let avatar = best_thumbnail(&thumbs, 0).map(str::to_owned);
    let premium = detect_premium(raw, header);

    AccountInfo {
        signed_in: true,
        name,
        handle,
        avatar,
        premium,
    }
}

/// The accounts that a session can switch to, in YouTube's order.
pub fn parse_accounts(raw: &Value) -> Vec<Account> {
    let mut found = Vec::new();
    for section in find_all(raw, "accountSectionListRenderer") {
        let address = text_of(&section["header"]["googleAccountHeaderRenderer"]["email"]);
        for item in find_all(section, "accountItem") {
            let name = text_of(&item["accountName"]).filter(|_| item["isDisabled"] != true);
            let Some((name, identity)) = name.zip(identity_of(item)) else {
                continue;
            };
            let handle = text_of(&item["channelHandle"]).or_else(|| address.clone());
            found.push(Account {
                identity,
                name,
                handle,
            });
        }
    }
    found
}

fn identity_of(account: &Value) -> Option<Identity> {
    let address = find_key(account, "accountSigninToken")?["signinUrl"].as_str()?;
    let address = url::Url::parse("https://www.youtube.com")
        .ok()?
        .join(address);
    let address = address.ok()?;
    let says = |name: &str| {
        let mut says = address.query_pairs().filter(|(key, _)| key == name);
        says.next().map(|(_, value)| value.into_owned())
    };
    Some(Identity {
        account: says("authuser")?.parse().ok()?,
        page: says("pageid").filter(|page| !page.is_empty()),
    })
}

/// Words that are in one piece or in several.
fn text_of(raw: &Value) -> Option<String> {
    let simple = raw["simpleText"].as_str().map(str::to_owned);
    let words = simple.or_else(|| runs_text_opt(raw));
    words.filter(|words| !words.trim().is_empty())
}

fn find_all<'a>(raw: &'a Value, name: &str) -> Vec<&'a Value> {
    let within: Box<dyn Iterator<Item = &Value>> = match raw {
        Value::Object(all) => match all.get(name) {
            Some(found) => return vec![found],
            None => Box::new(all.values()),
        },
        Value::Array(all) => Box::new(all.iter()),
        _ => return Vec::new(),
    };
    within.flat_map(|raw| find_all(raw, name)).collect()
}

/// Parses timed or plain lyrics from an `ANDROID_MUSIC` or `WEB_REMIX` browse response.
///
/// Supports:
/// - `timedLyricsModel.lyricsData.timedLyricsData` (`ANDROID_MUSIC` element wrapper)
/// - `timedLyricsRenderer.timedLyricsContent` / `timedLyricsData` (`ANDROID_MUSIC` renderer)
/// - `musicDescriptionShelfRenderer` plain lyrics (`WEB_REMIX`)
pub fn parse_timed_lyrics(raw: &Value) -> Option<Lyrics> {
    // 1. ANDROID_MUSIC elementRenderer -> timedLyricsModel
    if let Some(model) = find_key(raw, "timedLyricsModel") {
        let data = &model["lyricsData"];
        if let Some(entries) = data.get("timedLyricsData").and_then(Value::as_array) {
            let lines = parse_timed_lyric_entries(entries);
            if !lines.is_empty() {
                let source = runs_text_opt(&data["sourceMessage"])
                    .or_else(|| runs_text_opt(&model["sourceMessage"]));
                return Some(Lyrics {
                    lines,
                    plain: None,
                    source,
                    borrowed: false,
                    unsure: false,
                });
            }
        }
    }

    // 2. ANDROID_MUSIC timedLyricsRenderer
    if let Some(renderer) = find_key(raw, "timedLyricsRenderer") {
        let entries = renderer
            .get("timedLyricsContent")
            .or_else(|| renderer.get("timedLyricsData"))
            .or_else(|| renderer["lyricsData"].get("timedLyricsData"))
            .and_then(Value::as_array);

        if let Some(entries) = entries {
            let lines = parse_timed_lyric_entries(entries);
            if !lines.is_empty() {
                let source = runs_text_opt(&renderer["sourceMessage"])
                    .or_else(|| runs_text_opt(&renderer["footer"]))
                    .or_else(|| runs_text_opt(&renderer["lyricsData"]["sourceMessage"]));
                return Some(Lyrics {
                    lines,
                    plain: None,
                    source,
                    borrowed: false,
                    unsure: false,
                });
            }
        }
    }

    // 3. WEB_REMIX plain lyrics in musicDescriptionShelfRenderer
    if let Some(shelf) = find_key(raw, "musicDescriptionShelfRenderer")
        && let Some(plain) = runs_text_opt(&shelf["description"])
    {
        let source = runs_text_opt(&shelf["footer"]);
        return Some(Lyrics {
            lines: Vec::new(),
            plain: Some(plain),
            source,
            borrowed: false,
            unsure: false,
        });
    }

    None
}

// ---------------------------------------------------------------------------
// Safe JSON Extraction Helpers
// ---------------------------------------------------------------------------

fn non_empty_str(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn json_u64(v: &Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        Some(n)
    } else if let Some(s) = v.as_str() {
        s.trim().parse::<u64>().ok()
    } else if let Some(f) = v.as_f64() {
        (f.is_finite() && f >= 0.0).then_some(f as u64)
    } else {
        None
    }
}

fn json_f64(v: &Value) -> Option<f64> {
    if let Some(f) = v.as_f64() {
        f.is_finite().then_some(f)
    } else if let Some(s) = v.as_str() {
        s.trim().parse::<f64>().ok().filter(|f| f.is_finite())
    } else {
        None
    }
}

fn runs_text(node: &Value) -> String {
    if let Some(s) = node.as_str() {
        return s.to_owned();
    }
    if let Some(s) = node.get("simpleText").and_then(Value::as_str) {
        return s.to_owned();
    }
    if let Some(s) = node.get("content").and_then(Value::as_str) {
        return s.to_owned();
    }
    let Some(runs) = node.get("runs").and_then(Value::as_array) else {
        return String::new();
    };
    let mut out = String::new();
    for run in runs {
        if let Some(t) = run.get("text").and_then(Value::as_str) {
            out.push_str(t);
        }
    }
    out
}

fn runs_text_opt(node: &Value) -> Option<String> {
    let text = runs_text(node);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn runs_links(node: &Value) -> Vec<Link> {
    if let Some(runs) = node.get("runs").and_then(Value::as_array) {
        return runs
            .iter()
            .filter_map(|run| {
                let text = run.get("text").and_then(Value::as_str)?;
                let browse = parse_browse_endpoint(&run["navigationEndpoint"]);
                Some(Link {
                    text: text.to_owned(),
                    browse,
                })
            })
            .collect();
    }
    if let Some(text) = runs_text_opt(node) {
        return vec![Link { text, browse: None }];
    }
    Vec::new()
}

/// Splits text runs into bullet-delimited metadata groups (`•` / `·`).
fn split_run_groups(node: &Value) -> Vec<Vec<Link>> {
    let mut groups: Vec<Vec<Link>> = vec![Vec::new()];

    for link in runs_links(node) {
        if link.browse.is_none() {
            let trimmed = link.text.trim();
            if trimmed == "•" || trimmed == "·" {
                groups.push(Vec::new());
                continue;
            }
            if link.text.contains(" • ") || link.text.contains(" · ") {
                let parts: Vec<&str> = link
                    .text
                    .split(" • ")
                    .flat_map(|p| p.split(" · "))
                    .collect();
                for (i, part) in parts.into_iter().enumerate() {
                    if i > 0 {
                        groups.push(Vec::new());
                    }
                    if !part.is_empty() {
                        groups.last_mut().unwrap().push(Link {
                            text: part.to_owned(),
                            browse: None,
                        });
                    }
                }
                continue;
            }
        }
        groups.last_mut().unwrap().push(link);
    }

    groups
        .into_iter()
        .filter(|g| g.iter().any(|l| !l.text.trim().is_empty()))
        .collect()
}

fn group_text(group: &[Link]) -> String {
    let mut out = String::new();
    for link in group {
        out.push_str(&link.text);
    }
    out.trim().to_owned()
}

fn extract_names(group: &[Link]) -> Vec<Link> {
    group
        .iter()
        .filter_map(|link| {
            let trimmed = link.text.trim();
            if link.browse.is_some() {
                if trimmed.is_empty() {
                    None
                } else {
                    Some(Link {
                        text: trimmed.to_owned(),
                        browse: link.browse.clone(),
                    })
                }
            } else if SEPARATOR_RE.is_match(trimmed) {
                None
            } else {
                let cleaned = trimmed
                    .trim_start_matches([',', '&', ' '])
                    .trim_end_matches([',', '&', ' '])
                    .trim();
                if cleaned.is_empty() {
                    None
                } else {
                    Some(Link {
                        text: cleaned.to_owned(),
                        browse: None,
                    })
                }
            }
        })
        .collect()
}

fn parse_thumbs(node: &Value) -> Vec<Thumbnail> {
    let list = node["musicThumbnailRenderer"]["thumbnail"]["thumbnails"]
        .as_array()
        .or_else(|| node["croppedSquareThumbnailRenderer"]["thumbnail"]["thumbnails"].as_array())
        .or_else(|| node["thumbnail"]["thumbnails"].as_array())
        .or_else(|| node["thumbnails"].as_array())
        .or_else(|| node.as_array());

    let Some(list) = list else {
        return Vec::new();
    };

    list.iter()
        .filter_map(|t| {
            let raw_url = t.get("url").and_then(Value::as_str)?.trim();
            if raw_url.is_empty() {
                return None;
            }
            let url = if raw_url.starts_with("//") {
                format!("https:{raw_url}")
            } else {
                raw_url.to_owned()
            };
            let width = json_u64(&t["width"]).unwrap_or(0) as u32;
            let height = json_u64(&t["height"]).unwrap_or(0) as u32;
            Some(Thumbnail { url, width, height })
        })
        .collect()
}

fn kind_of_page_type(page_type: &str) -> Option<ItemKind> {
    match page_type {
        "MUSIC_PAGE_TYPE_ALBUM" | "MUSIC_PAGE_TYPE_AUDIOBOOK" => Some(ItemKind::Album),
        "MUSIC_PAGE_TYPE_PLAYLIST" => Some(ItemKind::Playlist),
        "MUSIC_PAGE_TYPE_ARTIST"
        | "MUSIC_PAGE_TYPE_LIBRARY_ARTIST"
        | "MUSIC_PAGE_TYPE_USER_CHANNEL" => Some(ItemKind::Artist),
        "MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE" => Some(ItemKind::Podcast),
        "MUSIC_PAGE_TYPE_NON_MUSIC_AUDIO_TRACK_PAGE" => Some(ItemKind::Episode),
        _ => None,
    }
}

fn parse_browse_endpoint(endpoint: &Value) -> Option<BrowseTarget> {
    let browse = endpoint.get("browseEndpoint")?;
    let id = non_empty_str(&browse["browseId"])?;
    let params = non_empty_str(&browse["params"]);
    let page_type = browse["browseEndpointContextSupportedConfigs"]
        ["browseEndpointContextMusicConfig"]["pageType"]
        .as_str();

    let kind = page_type.and_then(kind_of_page_type).or_else(|| {
        let inferred = kind_of_browse(&id);
        (inferred != ItemKind::Other).then_some(inferred)
    });

    Some(BrowseTarget { id, params, kind })
}

fn parse_search_endpoint_as_browse(endpoint: &Value) -> Option<BrowseTarget> {
    let search = endpoint.get("searchEndpoint")?;
    let query = non_empty_str(&search["query"])?;
    let params = non_empty_str(&search["params"]);
    Some(BrowseTarget {
        id: query,
        params,
        kind: None,
    })
}

fn parse_watch_endpoint(endpoint: &Value) -> Option<WatchEndpoint> {
    if let Some(we) = endpoint.get("watchEndpoint") {
        let video_id = non_empty_str(&we["videoId"]);
        let playlist_id = non_empty_str(&we["playlistId"]);
        if video_id.is_none() && playlist_id.is_none() {
            return None;
        }
        let params = non_empty_str(&we["params"]);
        let index = json_u64(&we["index"]).map(|n| n as usize);
        return Some(WatchEndpoint {
            video_id,
            playlist_id,
            params,
            index,
        });
    }

    if let Some(wpe) = endpoint.get("watchPlaylistEndpoint") {
        let playlist_id = non_empty_str(&wpe["playlistId"])?;
        let params = non_empty_str(&wpe["params"]);
        return Some(WatchEndpoint {
            video_id: None,
            playlist_id: Some(playlist_id),
            params,
            index: None,
        });
    }

    None
}

fn video_type_from_str(s: &str) -> VideoType {
    match s {
        "MUSIC_VIDEO_TYPE_ATV" => VideoType::MusicAudio,
        "MUSIC_VIDEO_TYPE_OMV"
        | "MUSIC_VIDEO_TYPE_UGC"
        | "MUSIC_VIDEO_TYPE_OFFICIAL_SOURCE_MUSIC" => VideoType::MusicVideo,
        "MUSIC_VIDEO_TYPE_PRIVATELY_OWNED_TRACK" => VideoType::MusicUploaded,
        "MUSIC_VIDEO_TYPE_PODCAST_EPISODE" => VideoType::PodcastEpisode,
        _ => VideoType::Unknown,
    }
}

fn parse_video_type(endpoint: &Value) -> VideoType {
    endpoint["watchEndpoint"]["watchEndpointMusicSupportedConfigs"]["watchEndpointMusicConfig"]
        ["musicVideoType"]
        .as_str()
        .map(video_type_from_str)
        .unwrap_or(VideoType::Unknown)
}

fn item_kind_from_video_type(vt: VideoType) -> Option<ItemKind> {
    match vt {
        VideoType::MusicAudio | VideoType::MusicUploaded => Some(ItemKind::Song),
        VideoType::MusicVideo => Some(ItemKind::Video),
        VideoType::PodcastEpisode => Some(ItemKind::Episode),
        VideoType::Unknown => None,
    }
}

fn parse_like_status(s: &str) -> LikeStatus {
    match s {
        "LIKE" => LikeStatus::Like,
        "DISLIKE" => LikeStatus::Dislike,
        "INDIFFERENT" => LikeStatus::Indifferent,
        _ => LikeStatus::Unknown,
    }
}

fn is_explicit(badges: &Value) -> bool {
    badges.as_array().is_some_and(|list| {
        list.iter().any(|badge| {
            badge["musicInlineBadgeRenderer"]["icon"]["iconType"].as_str()
                == Some("MUSIC_EXPLICIT_BADGE")
        })
    })
}

fn overlay_play_endpoint(node: &Value) -> &Value {
    &node["musicItemThumbnailOverlayRenderer"]["content"]["musicPlayButtonRenderer"]["playNavigationEndpoint"]
}

fn find_key<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    find_key_depth(node, key, 0)
}

fn find_key_depth<'a>(node: &'a Value, key: &str, depth: usize) -> Option<&'a Value> {
    if depth > MAX_SEARCH_DEPTH {
        return None;
    }
    match node {
        Value::Object(map) => {
            if let Some(found) = map.get(key) {
                return Some(found);
            }
            for val in map.values() {
                if let Some(found) = find_key_depth(val, key, depth + 1) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for val in arr {
                if let Some(found) = find_key_depth(val, key, depth + 1) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn parse_duration_seconds(raw: &str) -> u32 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0;
    }

    if trimmed.contains(':') {
        let mut total: u64 = 0;
        let parts: Vec<&str> = trimmed.split(':').collect();
        if (2..=3).contains(&parts.len()) {
            for part in parts {
                let Ok(n) = part.trim().parse::<u64>() else {
                    return 0;
                };
                total = total.saturating_mul(60).saturating_add(n);
            }
            return total.min(u32::MAX as u64) as u32;
        }
    }

    if let Ok(secs) = trimmed.parse::<u32>() {
        return secs;
    }

    // Handle prose podcast durations such as "1 hr 25 min" or "42 min left".
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let mut total: u64 = 0;
    let mut i = 0;
    while i + 1 < tokens.len() {
        if let Ok(n) = tokens[i].parse::<u64>() {
            let unit = tokens[i + 1].to_ascii_lowercase();
            if unit.starts_with("hr") || unit.starts_with("hour") {
                total = total.saturating_add(n.saturating_mul(3600));
                i += 2;
                continue;
            } else if unit.starts_with("min") {
                total = total.saturating_add(n.saturating_mul(60));
                i += 2;
                continue;
            } else if unit.starts_with("sec") {
                total = total.saturating_add(n);
                i += 2;
                continue;
            }
        }
        i += 1;
    }
    total.min(u32::MAX as u64) as u32
}

// ---------------------------------------------------------------------------
// Metadata Classification & Menu Parsing
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ClassifiedMeta {
    artists: Vec<Link>,
    album: Option<Link>,
    details: Vec<Link>,
    duration: Option<String>,
    plays: Option<String>,
}

fn classify_groups(groups: &[Vec<Link>], is_playable: bool) -> ClassifiedMeta {
    let mut out = ClassifiedMeta::default();

    for group in groups {
        let label = group_text(group);
        if label.is_empty() {
            continue;
        }

        let has_any_browse = group.iter().any(|l| l.browse.is_some());
        let link_kinds: Vec<Option<ItemKind>> = group
            .iter()
            .map(|l| {
                l.browse
                    .as_ref()
                    .map(|b| b.kind.unwrap_or_else(|| kind_of_browse(&b.id)))
            })
            .collect();

        if DURATION_RE.is_match(&label) {
            out.duration.get_or_insert(label);
        } else if PLAYS_RE.is_match(&label) && !has_any_browse {
            out.plays.get_or_insert(label);
        } else if link_kinds.contains(&Some(ItemKind::Artist)) {
            out.artists.extend(extract_names(group));
        } else if link_kinds.contains(&Some(ItemKind::Album)) {
            if out.album.is_none()
                && let Some(idx) = link_kinds.iter().position(|k| *k == Some(ItemKind::Album))
            {
                let mut album_link = group[idx].clone();
                album_link.text = album_link.text.trim().to_owned();
                out.album = Some(album_link);
            }
        } else if TYPE_WORD_RE.is_match(&label) {
            continue;
        } else if YEAR_RE.is_match(&label) {
            out.details.push(Link {
                text: label,
                browse: None,
            });
        } else if has_any_browse {
            out.details.extend(extract_names(group));
        } else {
            out.details.push(Link {
                text: label,
                browse: None,
            });
        }
    }

    // Uploaded tracks and some chart rows list the artist name without a channel link.
    if is_playable
        && out.artists.is_empty()
        && let Some(first) = out.details.first()
        && !YEAR_RE.is_match(&first.text)
    {
        let first = out.details.remove(0);
        out.artists.push(first);
    }

    out
}

#[derive(Default)]
struct ParsedMenu {
    shuffle: Option<WatchEndpoint>,
    radio: Option<WatchEndpoint>,
    artist: Option<BrowseTarget>,
    album: Option<BrowseTarget>,
    like_status: Option<LikeStatus>,
    in_library: Option<bool>,
    library_tokens: Option<(String, String)>,
}

fn parse_menu(node: &Value) -> ParsedMenu {
    let mut out = ParsedMenu::default();
    let Some(menu) = node.get("menuRenderer").or_else(|| {
        (node.get("items").is_some() || node.get("topLevelButtons").is_some()).then_some(node)
    }) else {
        return out;
    };

    if let Some(items) = menu.get("items").and_then(Value::as_array) {
        for entry in items {
            if let Some(nav) = entry.get("menuNavigationItemRenderer") {
                let icon = nav["icon"]["iconType"].as_str().unwrap_or("");
                match icon {
                    "MUSIC_SHUFFLE" if out.shuffle.is_none() => {
                        out.shuffle = parse_watch_endpoint(&nav["navigationEndpoint"]);
                    }
                    "MIX" if out.radio.is_none() => {
                        out.radio = parse_watch_endpoint(&nav["navigationEndpoint"]);
                    }
                    "ARTIST" if out.artist.is_none() => {
                        out.artist = parse_browse_endpoint(&nav["navigationEndpoint"]);
                    }
                    "ALBUM" if out.album.is_none() => {
                        out.album = parse_browse_endpoint(&nav["navigationEndpoint"]);
                    }
                    _ => {}
                }
            }

            if let Some(toggle) = entry.get("toggleMenuServiceItemRenderer") {
                let default_icon = toggle["defaultIcon"]["iconType"].as_str().unwrap_or("");
                let is_library_toggle = matches!(
                    default_icon,
                    "LIBRARY_ADD"
                        | "LIBRARY_SAVED"
                        | "LIBRARY_REMOVE"
                        | "BOOKMARK_BORDER"
                        | "BOOKMARK"
                );
                if is_library_toggle {
                    let saved = matches!(
                        default_icon,
                        "LIBRARY_SAVED" | "LIBRARY_REMOVE" | "BOOKMARK"
                    );
                    let default_token = non_empty_str(
                        &toggle["defaultServiceEndpoint"]["feedbackEndpoint"]["feedbackToken"],
                    );
                    let toggled_token = non_empty_str(
                        &toggle["toggledServiceEndpoint"]["feedbackEndpoint"]["feedbackToken"],
                    );

                    match (default_token, toggled_token) {
                        (Some(first), Some(second)) => {
                            let (add, remove) = if saved {
                                (second, first)
                            } else {
                                (first, second)
                            };
                            out.in_library = Some(saved);
                            out.library_tokens = Some((add, remove));
                        }
                        _ if saved => {
                            out.in_library = Some(true);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    if let Some(buttons) = menu.get("topLevelButtons").and_then(Value::as_array) {
        for button in buttons {
            if let Some(status_str) = button["likeButtonRenderer"]["likeStatus"].as_str() {
                let status = parse_like_status(status_str);
                if status != LikeStatus::Unknown {
                    out.like_status = Some(status);
                }
            }
        }
    }

    out
}

// ---------------------------------------------------------------------------
// Header Parsing
// ---------------------------------------------------------------------------

fn parse_header(root: &Value) -> Option<Header> {
    let two_tabs = &root["contents"]["twoColumnBrowseResultsRenderer"]["tabs"];
    let root_header = &root["header"];

    // 1. Editable user playlist header wraps a responsive/detail header.
    if let Some(editable_node) = find_key(root_header, "musicEditablePlaylistDetailHeaderRenderer")
        .or_else(|| find_key(two_tabs, "musicEditablePlaylistDetailHeaderRenderer"))
    {
        let fallback_pid = non_empty_str(&editable_node["playlistId"]).or_else(|| {
            non_empty_str(
                &editable_node["editHeader"]["musicPlaylistEditHeaderRenderer"]["playlistId"],
            )
        });

        let inner = find_key(&editable_node["header"], "musicResponsiveHeaderRenderer")
            .or_else(|| find_key(&editable_node["header"], "musicDetailHeaderRenderer"));

        if let Some(inner) = inner {
            let mut hdr = parse_collection_header(inner, root, true, fallback_pid);
            hdr.editable = true;
            return Some(hdr);
        }

        let edit_hdr = &editable_node["editHeader"]["musicPlaylistEditHeaderRenderer"];
        let title = runs_text(&edit_hdr["title"]);
        if !title.is_empty() {
            return Some(Header {
                kind: ItemKind::Playlist,
                title,
                subtitle: None,
                description: runs_text_opt(&edit_hdr["description"]),
                by: Vec::new(),
                by_thumbs: Vec::new(),
                facts: Vec::new(),
                thumbs: Vec::new(),
                playlist_id: fallback_pid,
                play: None,
                shuffle: None,
                radio: None,
                editable: true,
                saved: None,
                channel: None,
            });
        }
    }

    // 2. Collection headers (Album, Playlist, Podcast).
    if let Some(collection) = find_key(two_tabs, "musicResponsiveHeaderRenderer")
        .or_else(|| find_key(root_header, "musicResponsiveHeaderRenderer"))
        .or_else(|| find_key(two_tabs, "musicDetailHeaderRenderer"))
        .or_else(|| find_key(root_header, "musicDetailHeaderRenderer"))
    {
        return Some(parse_collection_header(collection, root, false, None));
    }

    // 3. Artist headers (immersive or visual).
    if let Some(artist) = root_header
        .get("musicImmersiveHeaderRenderer")
        .or_else(|| root_header.get("musicVisualHeaderRenderer"))
    {
        return Some(parse_artist_header(artist));
    }

    // 4. Plain section headers (Charts, Moods & genres, Explore sub-pages).
    if let Some(plain) = root_header.get("musicHeaderRenderer")
        && let Some(title) = runs_text_opt(&plain["title"])
    {
        return Some(Header {
            kind: ItemKind::Other,
            title,
            subtitle: runs_text_opt(&plain["subtitle"]),
            description: None,
            by: Vec::new(),
            by_thumbs: Vec::new(),
            facts: Vec::new(),
            thumbs: parse_thumbs(&plain["thumbnail"]),
            playlist_id: None,
            play: None,
            shuffle: None,
            radio: None,
            editable: false,
            saved: None,
            channel: None,
        });
    }

    None
}

fn parse_collection_header(
    node: &Value,
    root: &Value,
    editable: bool,
    fallback_playlist_id: Option<String>,
) -> Header {
    let buttons = node
        .get("buttons")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let play_btn = buttons
        .iter()
        .find_map(|b| b.get("musicPlayButtonRenderer"));

    let menu_node = buttons
        .iter()
        .find(|b| b.get("menuRenderer").is_some())
        .or_else(|| node.get("menu"));
    let menu = menu_node.map(parse_menu).unwrap_or_default();

    let mut saved: Option<bool> = None;
    let mut has_shuffle_toggle = false;
    let mut button_play: Option<WatchEndpoint> = None;
    let mut button_shuffle: Option<WatchEndpoint> = None;
    let mut button_radio: Option<WatchEndpoint> = None;

    for button in buttons {
        if let Some(toggle) = button.get("toggleButtonRenderer") {
            let def_icon = toggle["defaultIcon"]["iconType"].as_str().unwrap_or("");
            let tog_icon = toggle["toggledIcon"]["iconType"].as_str().unwrap_or("");
            if def_icon.contains("BOOKMARK")
                || tog_icon.contains("BOOKMARK")
                || def_icon.contains("LIBRARY")
                || tog_icon.contains("LIBRARY")
            {
                saved = Some(toggle["isToggled"].as_bool().unwrap_or(false));
            }
            if def_icon == "MUSIC_SHUFFLE" {
                has_shuffle_toggle = true;
            }
        }

        if let Some(btn) = button.get("buttonRenderer") {
            let icon = btn["icon"]["iconType"].as_str().unwrap_or("");
            let ep = parse_watch_endpoint(&btn["navigationEndpoint"])
                .or_else(|| parse_watch_endpoint(&btn["command"]));
            match icon {
                "PLAY_ARROW" if button_play.is_none() => button_play = ep,
                "MUSIC_SHUFFLE" if button_shuffle.is_none() => button_shuffle = ep,
                "MIX" if button_radio.is_none() => button_radio = ep,
                _ => {}
            }
        }
    }

    // Resolve signed-in command entity key when the play button defers its command.
    let entity_command = play_btn
        .and_then(|b| non_empty_str(&b["onTapCommandEntityKey"]))
        .and_then(|key| {
            root["frameworkUpdates"]["entityBatchUpdate"]["mutations"]
                .as_array()?
                .iter()
                .find(|m| m["entityKey"].as_str() == Some(key.as_str()))
                .map(|m| &m["payload"]["commandEntity"]["command"])
        });

    let direct_play = play_btn
        .and_then(|b| parse_watch_endpoint(&b["playNavigationEndpoint"]))
        .or_else(|| entity_command.and_then(parse_watch_endpoint))
        .or(button_play);

    let shuffle_from_menu = menu.shuffle.or(button_shuffle);

    let queue_target_pid =
        find_key(&node["buttons"], "queueTarget").and_then(|qt| non_empty_str(&qt["playlistId"]));
    let shelf_pid = find_key(&root["contents"], "musicPlaylistShelfRenderer")
        .and_then(|s| non_empty_str(&s["playlistId"]));

    let playlist_id = direct_play
        .as_ref()
        .and_then(|w| w.playlist_id.clone())
        .or_else(|| {
            shuffle_from_menu
                .as_ref()
                .and_then(|w| w.playlist_id.clone())
        })
        .or(queue_target_pid)
        .or(shelf_pid)
        .or(fallback_playlist_id);

    let play = direct_play.or_else(|| {
        if play_btn.is_some() {
            playlist_id.as_ref().map(|pid| WatchEndpoint {
                video_id: None,
                playlist_id: Some(pid.clone()),
                params: None,
                index: None,
            })
        } else {
            None
        }
    });

    let shuffle = shuffle_from_menu.or_else(|| {
        if has_shuffle_toggle {
            playlist_id.as_ref().map(|pid| WatchEndpoint {
                video_id: None,
                playlist_id: Some(pid.clone()),
                params: Some(SHUFFLE_PARAMS.to_owned()),
                index: None,
            })
        } else {
            None
        }
    });

    let subtitle_groups = split_run_groups(&node["subtitle"]);
    let subtitle_labels: Vec<String> = subtitle_groups.iter().map(|g| group_text(g)).collect();
    let type_word = subtitle_labels
        .iter()
        .find(|w| TYPE_WORD_RE.is_match(w))
        .map(String::as_str);

    let type_word = type_word.unwrap_or_default().to_ascii_lowercase();
    let kind = if matches!(type_word.as_str(), "album" | "single" | "ep" | "audiobook") {
        ItemKind::Album
    } else if type_word.contains("podcast") {
        ItemKind::Podcast
    } else if editable
        || subtitle_labels
            .iter()
            .any(|w| w.to_ascii_lowercase().contains("playlist"))
        || find_key(&root["contents"], "musicPlaylistShelfRenderer").is_some()
    {
        // YouTube has other words for some of them, such as "Chart"
        ItemKind::Playlist
    } else if find_key(&root["contents"], "musicMultiRowListItemRenderer").is_some() {
        // It has no word for these, only episodes in them
        ItemKind::Podcast
    } else {
        playlist_id
            .as_deref()
            .map(kind_of_browse)
            .filter(|kind| *kind != ItemKind::Other)
            .unwrap_or(ItemKind::Album)
    };

    let mut by: Vec<Link> = split_run_groups(&node["straplineTextOne"])
        .iter()
        .flat_map(|g| extract_names(g))
        .collect();

    if by.is_empty()
        && let Some(owner) = node["facepile"].get("avatarStackViewModel")
        && let Some(owner_text) = runs_text_opt(&owner["text"])
    {
        let browse = parse_browse_endpoint(
            &owner["rendererContext"]["commandContext"]["onTap"]["innertubeCommand"],
        );
        by.push(Link {
            text: owner_text,
            browse,
        });
    }

    // `musicDetailHeaderRenderer` often places artist/author links inside `subtitle`.
    if by.is_empty() {
        for group in &subtitle_groups {
            for link in group {
                if let Some(ref target) = link.browse {
                    let k = target.kind.unwrap_or_else(|| kind_of_browse(&target.id));
                    if k == ItemKind::Artist && !link.text.trim().is_empty() {
                        by.push(Link {
                            text: link.text.trim().to_owned(),
                            browse: Some(target.clone()),
                        });
                    }
                }
            }
        }
    }

    let mut by_thumbs = parse_thumbs(&node["straplineThumbnail"]);
    if by_thumbs.is_empty()
        && let Some(sources) =
            node["facepile"]["avatarStackViewModel"]["avatars"][0]["avatarViewModel"]["image"]
                .get("sources")
    {
        by_thumbs = parse_thumbs(sources);
    }

    let facts: Vec<String> = split_run_groups(&node["secondSubtitle"])
        .iter()
        .map(|g| group_text(g))
        .filter(|s| !s.is_empty())
        .collect();

    let description =
        runs_text_opt(&node["description"]["musicDescriptionShelfRenderer"]["description"])
            .or_else(|| runs_text_opt(&node["description"]));

    Header {
        kind,
        title: runs_text(&node["title"]),
        subtitle: runs_text_opt(&node["subtitle"]),
        description,
        by,
        by_thumbs,
        facts,
        thumbs: parse_thumbs(&node["thumbnail"]),
        playlist_id,
        play,
        shuffle,
        radio: menu.radio.or(button_radio),
        editable,
        saved,
        channel: None,
    }
}

fn parse_artist_header(node: &Value) -> Header {
    let play_btn = &node["playButton"]["buttonRenderer"];
    let play_ep = parse_watch_endpoint(&play_btn["navigationEndpoint"])
        .or_else(|| parse_watch_endpoint(&play_btn["command"]));
    let play_icon = play_btn["icon"]["iconType"].as_str().unwrap_or("");

    let (play, mut shuffle) = if play_icon == "MUSIC_SHUFFLE" || play_icon.is_empty() {
        (None, play_ep)
    } else {
        (play_ep, None)
    };

    let radio_btn = &node["startRadioButton"]["buttonRenderer"];
    let mut radio = parse_watch_endpoint(&radio_btn["navigationEndpoint"])
        .or_else(|| parse_watch_endpoint(&radio_btn["command"]));

    let menu = parse_menu(&node["menu"]);
    if shuffle.is_none() {
        shuffle = menu.shuffle;
    }
    if radio.is_none() {
        radio = menu.radio;
    }

    let playlist_id = play
        .as_ref()
        .and_then(|w| w.playlist_id.clone())
        .or_else(|| shuffle.as_ref().and_then(|w| w.playlist_id.clone()))
        .or_else(|| radio.as_ref().and_then(|w| w.playlist_id.clone()));

    let mut facts = Vec::new();
    if let Some(listeners) = runs_text_opt(&node["monthlyListenerCount"]) {
        facts.push(listeners);
    }

    let sub = &node["subscriptionButton"]["subscribeButtonRenderer"];
    let channel = non_empty_str(&sub["channelId"]).map(|id| ChannelInfo {
        id,
        subscribed: sub["subscribed"].as_bool().unwrap_or(false),
        subscriber_count: runs_text_opt(&sub["subscriberCountText"])
            .or_else(|| runs_text_opt(&sub["shortSubscriberCountText"])),
    });

    Header {
        kind: ItemKind::Artist,
        title: runs_text(&node["title"]),
        subtitle: runs_text_opt(&node["subtitle"]),
        description: runs_text_opt(&node["description"]),
        by: Vec::new(),
        by_thumbs: parse_thumbs(&node["foregroundThumbnail"]),
        facts,
        thumbs: parse_thumbs(&node["thumbnail"]),
        playlist_id,
        play,
        shuffle,
        radio,
        editable: false,
        saved: None,
        channel,
    }
}

fn fill_album_track_artists(sections: &mut [Section], album_by: &[Link]) {
    for section in sections {
        if section.layout != SectionLayout::Tracks {
            continue;
        }
        for item in &mut section.items {
            if !item.kind.is_playable_track() {
                continue;
            }
            if item.artists.is_empty() {
                item.artists = album_by.to_vec();
            } else {
                for artist in &mut item.artists {
                    if artist.text.is_empty()
                        && let Some(ref b) = artist.browse
                        && let Some(matched) = album_by
                            .iter()
                            .find(|h| h.browse.as_ref().is_some_and(|hb| hb.id == b.id))
                    {
                        artist.text = matched.text.clone();
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Item Parsing
// ---------------------------------------------------------------------------

fn stable_item_key(item: &Item, fallback_index: usize) -> String {
    if let (Some(vid), Some(svid)) = (item.video_id.as_deref(), item.set_video_id.as_deref()) {
        return format!("{vid}:{svid}");
    }
    if let Some(svid) = item.set_video_id.as_deref() {
        return svid.to_owned();
    }
    if let Some(vid) = item.video_id.as_deref() {
        return vid.to_owned();
    }
    if let Some(ref target) = item.browse {
        if let Some(ref params) = target.params {
            return format!("{}:{params}", target.id);
        }
        return target.id.clone();
    }
    if let Some(pid) = item.playlist_id.as_deref() {
        return pid.to_owned();
    }
    if let Some(ref ep) = item.play {
        if let Some(ref vid) = ep.video_id {
            return vid.clone();
        }
        if let Some(ref pid) = ep.playlist_id {
            return pid.clone();
        }
    }
    let trimmed = item.title.trim();
    if !trimmed.is_empty() {
        return format!("{:?}:{trimmed}", item.kind);
    }
    format!("item:{fallback_index}")
}

fn parse_items(node: &Value) -> Vec<Item> {
    let Some(list) = node.as_array() else {
        return Vec::new();
    };
    list.iter()
        .enumerate()
        .filter_map(|(i, n)| parse_item(n, i))
        .collect()
}

fn parse_items_slice(nodes: &[&Value]) -> Vec<Item> {
    nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| parse_item(n, i))
        .collect()
}

fn parse_item(node: &Value, fallback_index: usize) -> Option<Item> {
    if let Some(two) = node.get("musicTwoRowItemRenderer") {
        return parse_two_row(two, fallback_index);
    }
    if let Some(list) = node.get("musicResponsiveListItemRenderer") {
        return parse_list_item(list, fallback_index);
    }
    if let Some(multi) = node.get("musicMultiRowListItemRenderer") {
        return parse_multi_row(multi, fallback_index);
    }
    if let Some(btn) = node.get("musicNavigationButtonRenderer") {
        return parse_mood_button(btn, fallback_index);
    }
    None
}

fn parse_two_row(node: &Value, fallback_index: usize) -> Option<Item> {
    let title = runs_text_opt(&node["title"])?;
    let nav = &node["navigationEndpoint"];
    let browse = parse_browse_endpoint(nav);
    let nav_watch = parse_watch_endpoint(nav);

    // Skip non-navigable action tiles such as "New playlist".
    if browse.is_none() && nav_watch.is_none() {
        return None;
    }

    let overlay_ep = overlay_play_endpoint(&node["thumbnailOverlay"]);
    let play = parse_watch_endpoint(overlay_ep).or_else(|| nav_watch.clone());
    let is_direct_watch = nav.get("watchEndpoint").is_some();

    let kind = if is_direct_watch {
        item_kind_from_video_type(parse_video_type(nav))
            .or_else(|| item_kind_from_video_type(parse_video_type(overlay_ep)))
            .unwrap_or(ItemKind::Video)
    } else {
        browse
            .as_ref()
            .and_then(|b| b.kind)
            .or_else(|| {
                browse
                    .as_ref()
                    .map(|b| kind_of_browse(&b.id))
                    .filter(|&k| k != ItemKind::Other)
            })
            .unwrap_or(ItemKind::Playlist)
    };

    let groups = split_run_groups(&node["subtitle"]);
    let mut meta = classify_groups(&groups, is_direct_watch);
    let menu = parse_menu(&node["menu"]);

    if meta.album.is_none()
        && let Some(album_browse) = menu.album
    {
        meta.album = Some(Link {
            text: String::new(),
            browse: Some(album_browse),
        });
    }

    let video_id = non_empty_str(&nav["watchEndpoint"]["videoId"]).or_else(|| {
        if kind.is_playable_track() {
            play.as_ref().and_then(|w| w.video_id.clone())
        } else {
            None
        }
    });
    let playlist_id = play.as_ref().and_then(|w| w.playlist_id.clone());

    let mut item = Item {
        kind,
        title,
        artists: meta.artists,
        album: meta.album,
        details: meta.details,
        thumbs: parse_thumbs(&node["thumbnailRenderer"]),
        duration: meta.duration,
        plays: meta.plays,
        explicit: is_explicit(&node["subtitleBadges"]),
        video_id,
        playlist_id,
        play,
        shuffle: menu.shuffle,
        radio: menu.radio,
        browse,
        like_status: menu.like_status,
        in_library: menu.in_library,
        library_tokens: menu.library_tokens,
        ..Item::default()
    };
    item.key = stable_item_key(&item, fallback_index);
    Some(item)
}

fn parse_list_item(node: &Value, fallback_index: usize) -> Option<Item> {
    let flex_cols: Vec<&Value> = node
        .get("flexColumns")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|c| &c["musicResponsiveListItemFlexColumnRenderer"]["text"])
                .collect()
        })
        .unwrap_or_default();

    let title_col = *flex_cols.first()?;
    let title = runs_text_opt(title_col)?;

    let title_ep = &title_col["runs"][0]["navigationEndpoint"];
    let browse = parse_browse_endpoint(&node["navigationEndpoint"])
        .or_else(|| parse_browse_endpoint(title_ep));

    let overlay_ep = overlay_play_endpoint(&node["overlay"]);
    let play = parse_watch_endpoint(overlay_ep).or_else(|| parse_watch_endpoint(title_ep));

    let raw_video_id = non_empty_str(&node["playlistItemData"]["videoId"])
        .or_else(|| non_empty_str(&title_ep["watchEndpoint"]["videoId"]))
        .or_else(|| play.as_ref().and_then(|w| w.video_id.clone()));

    let mut groups: Vec<Vec<Link>> = Vec::new();
    for col in flex_cols.iter().skip(1) {
        groups.extend(split_run_groups(col));
    }
    if let Some(fixed_cols) = node.get("fixedColumns").and_then(Value::as_array) {
        for col in fixed_cols {
            groups.extend(split_run_groups(
                &col["musicResponsiveListItemFixedColumnRenderer"]["text"],
            ));
        }
    }

    let browse_kind = browse
        .as_ref()
        .map(|b| b.kind.unwrap_or_else(|| kind_of_browse(&b.id)));
    let overlay_vt = parse_video_type(overlay_ep);
    let title_vt = parse_video_type(title_ep);

    let is_episode = browse_kind == Some(ItemKind::Episode)
        || overlay_vt == VideoType::PodcastEpisode
        || title_vt == VideoType::PodcastEpisode;

    let is_track = is_episode
        || (raw_video_id.is_some() && matches!(browse_kind, None | Some(ItemKind::Other)));

    let kind = if is_episode {
        ItemKind::Episode
    } else if is_track {
        item_kind_from_video_type(title_vt)
            .or_else(|| item_kind_from_video_type(overlay_vt))
            .or_else(|| {
                groups
                    .iter()
                    .any(|g| group_text(g).eq_ignore_ascii_case("video"))
                    .then_some(ItemKind::Video)
            })
            .unwrap_or(ItemKind::Song)
    } else {
        browse_kind.unwrap_or(ItemKind::Other)
    };

    let mut meta = classify_groups(&groups, is_track);
    let menu = parse_menu(&node["menu"]);

    if meta.artists.is_empty()
        && let Some(artist_browse) = menu.artist
    {
        meta.artists.push(Link {
            text: String::new(),
            browse: Some(artist_browse),
        });
    }
    if meta.album.is_none()
        && let Some(album_browse) = menu.album
    {
        meta.album = Some(Link {
            text: String::new(),
            browse: Some(album_browse),
        });
    }

    let unavailable = node["musicItemRendererDisplayPolicy"].as_str()
        == Some("MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT")
        || (is_track && raw_video_id.is_none());

    let video_id = if is_track { raw_video_id } else { None };
    let set_video_id = non_empty_str(&node["playlistItemData"]["playlistSetVideoId"]);
    let playlist_id = play.as_ref().and_then(|w| w.playlist_id.clone());
    let chart = &node["customIndexColumn"]["musicCustomIndexColumnRenderer"];
    let number = runs_text_opt(&chart["text"]).or_else(|| runs_text_opt(&node["index"]));
    let trend = match chart["icon"]["iconType"].as_str() {
        Some("ARROW_DROP_UP") => Some(Trend::Up),
        Some("ARROW_DROP_DOWN") => Some(Trend::Down),
        _ => None,
    };
    let final_browse = if is_track && !is_episode {
        None
    } else {
        browse
    };

    let mut item = Item {
        kind,
        title,
        artists: meta.artists,
        album: meta.album,
        details: meta.details,
        thumbs: parse_thumbs(&node["thumbnail"]),
        duration: meta.duration,
        plays: meta.plays,
        explicit: is_explicit(&node["badges"]),
        unavailable,
        video_id,
        playlist_id,
        set_video_id,
        play,
        shuffle: menu.shuffle,
        radio: menu.radio,
        browse: final_browse,
        like_status: menu.like_status,
        in_library: menu.in_library,
        library_tokens: menu.library_tokens,
        number,
        trend,
        ..Item::default()
    };
    item.key = stable_item_key(&item, fallback_index);
    Some(item)
}

fn parse_multi_row(node: &Value, fallback_index: usize) -> Option<Item> {
    let title = runs_text_opt(&node["title"])?;
    let overlay_ep = overlay_play_endpoint(&node["overlay"]);
    let play = parse_watch_endpoint(overlay_ep).or_else(|| parse_watch_endpoint(&node["onTap"]));
    let video_id = play.as_ref().and_then(|w| w.video_id.clone());
    let playlist_id = play.as_ref().and_then(|w| w.playlist_id.clone());
    let browse = parse_browse_endpoint(&node["title"]["runs"][0]["navigationEndpoint"])
        .or_else(|| parse_browse_endpoint(&node["onTap"]));

    let mut groups = split_run_groups(&node["subtitle"]);
    groups.extend(split_run_groups(&node["secondTitle"]));

    let mut meta = classify_groups(&groups, false);
    // There is one line for it
    if let Some(about) = runs_text_opt(&node["description"]) {
        let words = about.split_whitespace().collect::<Vec<_>>().join(" ");
        meta.details.push(Link {
            text: words.chars().take(300).collect(),
            browse: None,
        });
    }

    if let Some(len) =
        runs_text_opt(&node["playbackProgress"]["musicPlaybackProgressRenderer"]["durationText"])
    {
        let cleaned = len
            .trim_start_matches(|c: char| c.is_whitespace() || c == '•' || c == '·')
            .trim();
        if !cleaned.is_empty() {
            meta.duration = Some(cleaned.to_owned());
        }
    }

    let menu = parse_menu(&node["menu"]);
    let kind = ItemKind::Episode;
    let unavailable = node["musicItemRendererDisplayPolicy"].as_str()
        == Some("MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT")
        || (video_id.is_none() && browse.is_none());

    let mut item = Item {
        kind,
        title,
        artists: meta.artists,
        album: meta.album,
        details: meta.details,
        thumbs: parse_thumbs(&node["thumbnail"]),
        duration: meta.duration,
        plays: meta.plays,
        explicit: is_explicit(&node["badges"]) || is_explicit(&node["subtitleBadges"]),
        unavailable,
        video_id,
        playlist_id,
        play,
        shuffle: menu.shuffle,
        radio: menu.radio,
        browse,
        like_status: menu.like_status,
        in_library: menu.in_library,
        library_tokens: menu.library_tokens,
        ..Item::default()
    };
    item.key = stable_item_key(&item, fallback_index);
    Some(item)
}

fn parse_mood_button(node: &Value, fallback_index: usize) -> Option<Item> {
    let browse = parse_browse_endpoint(&node["clickCommand"])?;
    let title = runs_text_opt(&node["buttonText"])?;
    let kind = ItemKind::Mood;

    let mut item = Item {
        kind,
        title,
        browse: Some(browse),
        colour: node["solid"]["leftStripeColor"]
            .as_u64()
            .map(|argb| (argb & 0x00ff_ffff) as u32),
        ..Item::default()
    };
    item.key = stable_item_key(&item, fallback_index);
    Some(item)
}

fn parse_card_item(card: &Value) -> Option<Item> {
    let title = runs_text_opt(&card["title"])?;
    let title_ep = &card["title"]["runs"][0]["navigationEndpoint"];
    let on_tap = &card["onTap"];

    let browse = parse_browse_endpoint(title_ep).or_else(|| parse_browse_endpoint(on_tap));
    let direct_watch = parse_watch_endpoint(title_ep).or_else(|| parse_watch_endpoint(on_tap));

    let mut play_btn: Option<WatchEndpoint> = None;
    let mut shuffle_btn: Option<WatchEndpoint> = None;
    let mut radio_btn: Option<WatchEndpoint> = None;

    if let Some(buttons) = card.get("buttons").and_then(Value::as_array) {
        for entry in buttons {
            let Some(btn) = entry.get("buttonRenderer") else {
                continue;
            };
            let icon = btn["icon"]["iconType"].as_str().unwrap_or("");
            let ep = parse_watch_endpoint(&btn["command"])
                .or_else(|| parse_watch_endpoint(&btn["navigationEndpoint"]));
            match icon {
                "PLAY_ARROW" if play_btn.is_none() => play_btn = ep,
                "MUSIC_SHUFFLE" if shuffle_btn.is_none() => shuffle_btn = ep,
                "MIX" if radio_btn.is_none() => radio_btn = ep,
                _ => {}
            }
        }
    }

    let overlay_ep = overlay_play_endpoint(&card["thumbnailOverlay"]);
    let play = play_btn
        .or_else(|| parse_watch_endpoint(overlay_ep))
        .or_else(|| direct_watch.clone());
    let menu = parse_menu(&card["menu"]);

    let video_id = non_empty_str(&title_ep["watchEndpoint"]["videoId"])
        .or_else(|| non_empty_str(&on_tap["watchEndpoint"]["videoId"]))
        .or_else(|| {
            if browse.is_none() {
                play.as_ref().and_then(|w| w.video_id.clone())
            } else {
                None
            }
        });

    let kind = item_kind_from_video_type(parse_video_type(title_ep))
        .or_else(|| item_kind_from_video_type(parse_video_type(on_tap)))
        .or_else(|| browse.as_ref().and_then(|b| b.kind))
        .or_else(|| {
            browse
                .as_ref()
                .map(|b| kind_of_browse(&b.id))
                .filter(|&k| k != ItemKind::Other)
        })
        .or_else(|| video_id.is_some().then_some(ItemKind::Song))
        .unwrap_or(ItemKind::Other);

    let groups = split_run_groups(&card["subtitle"]);
    let meta = classify_groups(&groups, video_id.is_some());
    let playlist_id = play.as_ref().and_then(|w| w.playlist_id.clone());

    let mut item = Item {
        kind,
        title,
        artists: meta.artists,
        album: meta.album,
        details: meta.details,
        thumbs: parse_thumbs(&card["thumbnail"]),
        duration: meta.duration,
        plays: meta.plays,
        explicit: is_explicit(&card["subtitleBadges"]),
        video_id,
        playlist_id,
        play,
        shuffle: shuffle_btn.or(menu.shuffle),
        radio: radio_btn.or(menu.radio),
        browse,
        like_status: menu.like_status,
        in_library: menu.in_library,
        library_tokens: menu.library_tokens,
        ..Item::default()
    };
    item.key = stable_item_key(&item, 0);
    Some(item)
}

// ---------------------------------------------------------------------------
// Section, Continuation & Chip Parsing
// ---------------------------------------------------------------------------

fn parse_sections(node: &Value) -> Vec<Section> {
    let Some(list) = node.as_array() else {
        return Vec::new();
    };
    let refs: Vec<&Value> = list.iter().collect();
    parse_sections_slice(&refs)
}

fn parse_sections_slice(nodes: &[&Value]) -> Vec<Section> {
    let mut out = Vec::new();
    for (idx, node) in nodes.iter().enumerate() {
        if let Some(parsed) = parse_section_node(node, idx) {
            out.extend(parsed);
        }
    }
    out
}

fn parse_section_node(node: &Value, idx: usize) -> Option<Vec<Section>> {
    // 1. Carousel shelves
    if let Some(carousel) = node
        .get("musicCarouselShelfRenderer")
        .or_else(|| node.get("musicImmersiveCarouselShelfRenderer"))
    {
        let items = parse_items(&carousel["contents"]);
        if items.is_empty() {
            return None;
        }
        let header = carousel["header"]
            .get("musicCarouselShelfBasicHeaderRenderer")
            .or_else(|| carousel["header"].get("musicImmersiveCarouselShelfBasicHeaderRenderer"));

        let title = header.and_then(|h| runs_text_opt(&h["title"]));
        let strapline = header.and_then(|h| runs_text_opt(&h["strapline"]));
        let more = header.and_then(|h| {
            parse_browse_endpoint(&h["moreContentButton"]["buttonRenderer"]["navigationEndpoint"])
                .or_else(|| parse_browse_endpoint(&h["title"]["runs"][0]["navigationEndpoint"]))
        });

        let is_rows = carousel["contents"][0]
            .get("musicResponsiveListItemRenderer")
            .is_some();
        let songs = items.iter().filter(|i| i.video_id.is_some()).count();

        let layout = if items.iter().all(|i| i.kind == ItemKind::Mood) {
            SectionLayout::Moods
        } else if is_rows && songs * 2 > items.len() {
            SectionLayout::Tracks
        } else {
            SectionLayout::Cards
        };

        let key = section_key("carousel", title.as_deref(), more.as_ref(), idx);
        return Some(vec![Section {
            key,
            title,
            strapline,
            text: None,
            layout,
            items,
            more,
            continuation: parse_section_continuation(carousel),
        }]);
    }

    // 2. Music shelves & playlist shelves
    let is_playlist_shelf = node.get("musicPlaylistShelfRenderer").is_some();
    if let Some(shelf) = node
        .get("musicShelfRenderer")
        .or_else(|| node.get("musicPlaylistShelfRenderer"))
    {
        let items = parse_items(&shelf["contents"]);
        if items.is_empty() {
            return None;
        }
        let title = runs_text_opt(&shelf["title"]);
        let more = parse_browse_endpoint(&shelf["title"]["runs"][0]["navigationEndpoint"])
            .or_else(|| parse_browse_endpoint(&shelf["bottomEndpoint"]))
            .or_else(|| parse_search_endpoint_as_browse(&shelf["bottomEndpoint"]));

        let has_list_rows = shelf["contents"].as_array().is_some_and(|arr| {
            arr.iter().any(|c| {
                c.get("musicResponsiveListItemRenderer").is_some()
                    || c.get("musicMultiRowListItemRenderer").is_some()
            })
        });

        let layout = if items.iter().all(|i| i.kind == ItemKind::Mood) {
            SectionLayout::Moods
        } else if is_playlist_shelf || has_list_rows || items.iter().any(|i| i.video_id.is_some()) {
            SectionLayout::Tracks
        } else {
            SectionLayout::Grid
        };

        let key = section_key("shelf", title.as_deref(), more.as_ref(), idx);
        return Some(vec![Section {
            key,
            title,
            strapline: None,
            text: None,
            layout,
            items,
            more,
            continuation: parse_section_continuation(shelf),
        }]);
    }

    // 3. Grid renderer
    if let Some(grid) = node.get("gridRenderer") {
        let items = parse_items(&grid["items"]);
        if items.is_empty() {
            return None;
        }
        let title = runs_text_opt(&grid["header"]["gridHeaderRenderer"]["title"]);
        let layout = if items.iter().all(|i| i.kind == ItemKind::Mood) {
            SectionLayout::Moods
        } else {
            SectionLayout::Grid
        };
        let key = section_key("grid", title.as_deref(), None, idx);
        return Some(vec![Section {
            key,
            title,
            strapline: None,
            text: None,
            layout,
            items,
            more: None,
            continuation: parse_section_continuation(grid),
        }]);
    }

    // 4. Card shelf renderer (Search Top Result)
    if let Some(card) = node.get("musicCardShelfRenderer") {
        let top = parse_card_item(card);
        let mut sub_items = parse_items(&card["contents"]);

        // Artist Top Result cards omit the artist name on their featured songs.
        if let Some(ref top_item) = top
            && top_item.kind == ItemKind::Artist
        {
            for sub in &mut sub_items {
                if !sub.artists.iter().any(|a| !a.text.is_empty()) {
                    sub.artists = vec![Link {
                        text: top_item.title.clone(),
                        browse: top_item.browse.clone(),
                    }];
                }
            }
        }

        let mut items = Vec::with_capacity(sub_items.len() + usize::from(top.is_some()));
        if let Some(top_item) = top {
            items.push(top_item);
        }
        items.extend(sub_items);

        if items.is_empty() {
            return None;
        }

        let title = runs_text_opt(&card["header"]["musicCardShelfHeaderBasicRenderer"]["title"])
            .unwrap_or_else(|| "Top result".to_owned());
        let key = section_key("feature", Some(&title), None, idx);

        return Some(vec![Section {
            key,
            title: Some(title),
            strapline: None,
            text: None,
            layout: SectionLayout::Feature,
            items,
            more: None,
            continuation: None,
        }]);
    }

    // 5. Description shelf renderer (e.g. "About the artist")
    if let Some(desc) = node.get("musicDescriptionShelfRenderer") {
        let title = runs_text_opt(&desc["header"]);
        let strapline = runs_text_opt(&desc["subheader"]);
        let text = runs_text_opt(&desc["description"]);
        if title.is_none() && text.is_none() {
            return None;
        }
        let key = section_key("description", title.as_deref(), None, idx);
        return Some(vec![Section {
            key,
            title,
            strapline,
            text,
            layout: SectionLayout::Message,
            items: Vec::new(),
            more: None,
            continuation: None,
        }]);
    }

    // 6. Direct message / correction renderers (if placed directly under sectionListRenderer)
    if let Some(msg) = parse_message_renderer(node, idx) {
        return Some(vec![msg]);
    }

    // 7. Item section renderer (wraps messages, spell corrections, shelves, or direct items)
    if let Some(isr) = node.get("itemSectionRenderer") {
        let parsed = parse_item_section(isr, idx);
        if parsed.is_empty() {
            return None;
        }
        return Some(parsed);
    }

    None
}

fn parse_item_section(isr: &Value, idx: usize) -> Vec<Section> {
    let Some(contents) = isr.get("contents").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    let mut loose_items: Vec<Item> = Vec::new();
    let mut loose_raw: Vec<&Value> = Vec::new();

    for (sub_idx, child) in contents.iter().enumerate() {
        let combined_idx = idx.saturating_mul(100).saturating_add(sub_idx);

        if let Some(msg) = parse_message_renderer(child, combined_idx) {
            flush_loose_items(
                &mut out,
                &mut loose_items,
                &mut loose_raw,
                combined_idx,
                None,
            );
            out.push(msg);
            continue;
        }

        if let Some(nested) = parse_section_node(child, combined_idx) {
            flush_loose_items(
                &mut out,
                &mut loose_items,
                &mut loose_raw,
                combined_idx,
                None,
            );
            out.extend(nested);
            continue;
        }

        if let Some(item) = parse_item(child, sub_idx) {
            loose_raw.push(child);
            loose_items.push(item);
        }
    }

    let continuation = parse_section_continuation(isr);
    flush_loose_items(
        &mut out,
        &mut loose_items,
        &mut loose_raw,
        idx,
        continuation,
    );

    out
}

fn flush_loose_items(
    out: &mut Vec<Section>,
    loose_items: &mut Vec<Item>,
    loose_raw: &mut Vec<&Value>,
    idx: usize,
    continuation: Option<String>,
) {
    if loose_items.is_empty() {
        return;
    }
    let items = std::mem::take(loose_items);
    let raw = std::mem::take(loose_raw);
    let layout = infer_slice_layout(&raw, &items, SectionLayout::Tracks);
    out.push(Section {
        key: format!("section:{idx}"),
        title: None,
        strapline: None,
        text: None,
        layout,
        items,
        more: None,
        continuation,
    });
}

fn parse_message_renderer(node: &Value, idx: usize) -> Option<Section> {
    if let Some(msg) = node.get("messageRenderer") {
        let title = runs_text_opt(&msg["text"]);
        let text = runs_text_opt(&msg["subtext"]["messageSubtextRenderer"]["text"])
            .or_else(|| runs_text_opt(&msg["subtext"]));
        if title.is_none() && text.is_none() {
            return None;
        }
        return Some(Section {
            key: format!("message:{idx}"),
            title,
            strapline: None,
            text,
            layout: SectionLayout::Message,
            items: Vec::new(),
            more: None,
            continuation: None,
        });
    }

    if let Some(dym) = node.get("didYouMeanRenderer") {
        let prefix = runs_text(&dym["didYouMean"]);
        let corrected = runs_text(&dym["correctedQuery"]);
        let title = join_phrase(&prefix, &corrected)?;
        let more = parse_search_endpoint_as_browse(&dym["correctedQueryEndpoint"]);
        return Some(Section {
            key: format!("did_you_mean:{idx}"),
            title: Some(title),
            strapline: None,
            text: None,
            layout: SectionLayout::Message,
            items: Vec::new(),
            more,
            continuation: None,
        });
    }

    if let Some(srf) = node.get("showingResultsForRenderer") {
        let showing = join_phrase(
            &runs_text(&srf["showingResultsFor"]),
            &runs_text(&srf["correctedQuery"]),
        );
        let instead = join_phrase(
            &runs_text(&srf["searchInsteadFor"]),
            &runs_text(&srf["originalQuery"]),
        );
        if showing.is_none() && instead.is_none() {
            return None;
        }
        let more = parse_search_endpoint_as_browse(&srf["originalQueryEndpoint"])
            .or_else(|| parse_search_endpoint_as_browse(&srf["correctedQueryEndpoint"]));
        return Some(Section {
            key: format!("showing_results_for:{idx}"),
            title: showing,
            strapline: None,
            text: instead,
            layout: SectionLayout::Message,
            items: Vec::new(),
            more,
            continuation: None,
        });
    }

    None
}

fn join_phrase(prefix: &str, suffix: &str) -> Option<String> {
    let p = prefix.trim();
    let s = suffix.trim();
    match (p.is_empty(), s.is_empty()) {
        (true, true) => None,
        (false, true) => Some(p.to_owned()),
        (true, false) => Some(s.to_owned()),
        (false, false) => Some(format!("{p} {s}")),
    }
}

fn section_key(
    prefix: &str,
    title: Option<&str>,
    more: Option<&BrowseTarget>,
    idx: usize,
) -> String {
    if let Some(target) = more {
        return format!("{prefix}:{}", target.id);
    }
    if let Some(t) = title
        && !t.trim().is_empty()
    {
        return format!("{prefix}:{}:{}", t.trim(), idx);
    }
    format!("{prefix}:{idx}")
}

fn infer_flat_layout(
    raw_nodes: Option<&Value>,
    items: &[Item],
    default: SectionLayout,
) -> SectionLayout {
    if items.iter().all(|i| i.kind == ItemKind::Mood) {
        return SectionLayout::Moods;
    }
    if let Some(arr) = raw_nodes.and_then(Value::as_array) {
        let refs: Vec<&Value> = arr.iter().collect();
        return infer_slice_layout(&refs, items, default);
    }
    default
}

fn infer_slice_layout(
    raw_nodes: &[&Value],
    items: &[Item],
    default: SectionLayout,
) -> SectionLayout {
    if !items.is_empty() && items.iter().all(|i| i.kind == ItemKind::Mood) {
        return SectionLayout::Moods;
    }
    let has_rows = raw_nodes.iter().any(|n| {
        n.get("musicResponsiveListItemRenderer").is_some()
            || n.get("musicMultiRowListItemRenderer").is_some()
    });
    let has_cards = raw_nodes
        .iter()
        .any(|n| n.get("musicTwoRowItemRenderer").is_some());

    if has_rows && !has_cards {
        SectionLayout::Tracks
    } else if has_cards && !has_rows {
        SectionLayout::Grid
    } else {
        default
    }
}

fn parse_chips(header: &Value) -> Vec<Chip> {
    let cloud = header.get("chipCloudRenderer").or_else(|| {
        header["musicSideAlignedItemRenderer"]["startItems"]
            .get(0)
            .and_then(|v| v.get("chipCloudRenderer"))
    });

    let Some(chips) = cloud.and_then(|c| c.get("chips")).and_then(Value::as_array) else {
        return Vec::new();
    };

    chips
        .iter()
        .filter_map(|entry| {
            let chip = entry.get("chipCloudChipRenderer")?;
            let text = runs_text_opt(&chip["text"])?;
            let selected = chip["isSelected"].as_bool().unwrap_or(false);

            let nav = &chip["navigationEndpoint"];
            let deselect = &chip["onDeselectedCommand"];

            let browse = if selected {
                parse_browse_endpoint(deselect)
                    .or_else(|| parse_search_endpoint_as_browse(deselect))
                    .or_else(|| parse_browse_endpoint(nav))
                    .or_else(|| parse_search_endpoint_as_browse(nav))
            } else {
                parse_browse_endpoint(nav)
                    .or_else(|| parse_search_endpoint_as_browse(nav))
                    .or_else(|| parse_browse_endpoint(deselect))
                    .or_else(|| parse_search_endpoint_as_browse(deselect))
            }?;

            Some(Chip {
                text,
                selected,
                browse,
            })
        })
        .collect()
}

fn parse_section_continuation(node: &Value) -> Option<String> {
    if let Some(first) = node.get("continuations").and_then(|c| c.get(0))
        && let Some(token) = non_empty_str(&first["nextContinuationData"]["continuation"])
            .or_else(|| non_empty_str(&first["nextRadioContinuationData"]["continuation"]))
            .or_else(|| non_empty_str(&first["reloadContinuationData"]["continuation"]))
    {
        return Some(token);
    }

    let list = node
        .get("contents")
        .or_else(|| node.get("items"))
        .and_then(Value::as_array)?;
    let refs: Vec<&Value> = list.iter().collect();
    continuation_in_slice(&refs)
}

fn continuation_in_slice(list: &[&Value]) -> Option<String> {
    for node in list.iter().rev() {
        let Some(endpoint) = node
            .get("continuationItemRenderer")
            .and_then(|c| c.get("continuationEndpoint"))
        else {
            continue;
        };
        if let Some(token) = non_empty_str(&endpoint["continuationCommand"]["token"]) {
            return Some(token);
        }
        if let Some(commands) = endpoint["commandExecutorCommand"]["commands"].as_array() {
            for cmd in commands {
                if let Some(token) = non_empty_str(&cmd["continuationCommand"]["token"]) {
                    return Some(token);
                }
            }
        }
    }
    None
}

/// Merges adjacent untitled search item sections (e.g. consecutive single-item
/// `itemSectionRenderer` wrappers) into a single clean section.
fn coalesce_untitled_search_sections(sections: &mut Vec<Section>) {
    let mut merged: Vec<Section> = Vec::with_capacity(sections.len());
    for sec in sections.drain(..) {
        let can_merge = sec.title.is_none()
            && sec.strapline.is_none()
            && sec.text.is_none()
            && sec.more.is_none()
            && matches!(
                sec.layout,
                SectionLayout::Tracks | SectionLayout::Grid | SectionLayout::Cards
            );

        if can_merge
            && let Some(prev) = merged.last_mut()
            && prev.title.is_none()
            && prev.strapline.is_none()
            && prev.text.is_none()
            && prev.more.is_none()
            && prev.continuation.is_none()
            && prev.layout == sec.layout
        {
            prev.items.extend(sec.items);
            prev.continuation = sec.continuation;
            continue;
        }
        merged.push(sec);
    }
    *sections = merged;
}

/// Removes duplicate items across search sections while preserving the first occurrence.
fn deduplicate_sections(sections: &mut Vec<Section>) {
    let mut seen: HashSet<String> = HashSet::new();

    for section in sections.iter_mut() {
        if section.layout == SectionLayout::Message {
            continue;
        }
        section.items.retain(|item| {
            let id = dedup_identity(item);
            seen.insert(id)
        });
    }

    sections.retain(|s| s.layout == SectionLayout::Message || !s.items.is_empty());
}

fn dedup_identity(item: &Item) -> String {
    if let Some(ref vid) = item.video_id {
        return format!("v:{vid}");
    }
    if let Some(ref browse) = item.browse {
        if browse.id.starts_with("FEmusic_moods_and_genres") {
            return format!("b:{}:{}", browse.id, browse.params.as_deref().unwrap_or(""));
        }
        return format!("b:{}", browse.id);
    }
    if let Some(ref pid) = item.playlist_id {
        return format!("p:{pid}");
    }
    format!("k:{}", item.key)
}

// ---------------------------------------------------------------------------
// Watch-Next Queue & Tabs Parsing
// ---------------------------------------------------------------------------

fn parse_watch_tabs(watch_tabs: &Value, parsed: &mut ParsedQueue) {
    let Some(tabs) = watch_tabs.get("tabs").and_then(Value::as_array) else {
        return;
    };

    for tab in tabs {
        let Some(tr) = tab.get("tabRenderer") else {
            continue;
        };
        if tr["unselectable"].as_bool() == Some(true) {
            continue;
        }
        let endpoint = &tr["endpoint"]["browseEndpoint"];
        let Some(browse_id) = non_empty_str(&endpoint["browseId"]) else {
            continue;
        };
        let page_type = endpoint["browseEndpointContextSupportedConfigs"]
            ["browseEndpointContextMusicConfig"]["pageType"]
            .as_str();

        if page_type == Some("MUSIC_PAGE_TYPE_TRACK_LYRICS") || browse_id.starts_with("MPLY") {
            parsed.lyrics_browse_id.get_or_insert(browse_id);
        } else if page_type == Some("MUSIC_PAGE_TYPE_TRACK_RELATED")
            || browse_id.starts_with("MPTR")
        {
            parsed.related_browse_id.get_or_insert(browse_id);
        }
    }
}

fn parse_queue_panel(panel: &Value, parsed: &mut ParsedQueue) {
    if parsed.playlist_id.is_none() {
        parsed.playlist_id = non_empty_str(&panel["playlistId"]);
    }

    if let Some(contents) = panel.get("contents").and_then(Value::as_array) {
        let refs: Vec<&Value> = contents.iter().collect();
        parse_queue_entries(&refs, false, parsed);
    }

    if let Some(automix) = panel.get("automixItems").and_then(Value::as_array) {
        let refs: Vec<&Value> = automix.iter().collect();
        parse_queue_entries(&refs, true, parsed);
    }

    if parsed.current_index.is_none()
        && let Some(idx) = json_u64(&panel["currentIndex"]).map(|n| n as usize)
        && idx < parsed.items.len()
    {
        parsed.current_index = Some(idx);
    }

    if parsed.continuation.is_none() {
        parsed.continuation = parse_section_continuation(panel);
    }
}

fn parse_queue_entries(entries: &[&Value], default_automix: bool, parsed: &mut ParsedQueue) {
    let mut in_automix = default_automix;

    for entry in entries {
        if entry.get("automixPreviewVideoRenderer").is_some() {
            in_automix = true;
            continue;
        }

        if let Some(wrapper) = entry.get("playlistPanelVideoWrapperRenderer") {
            let primary = &wrapper["primaryRenderer"]["playlistPanelVideoRenderer"];
            let (counterpart_id, cp_video_type, raw_segments) = parse_counterpart_info(wrapper);
            if let Some((item, selected)) = parse_queue_video(
                primary,
                counterpart_id.clone(),
                in_automix,
                parsed.playlist_id.as_deref(),
            ) {
                if selected && parsed.current_index.is_none() {
                    parsed.current_index = Some(parsed.items.len());
                }
                if let Some(cp_id) = counterpart_id {
                    // Normalize `counterpart_segments` so it ALWAYS maps:
                    // `music_video_id -> (studio_song_id, segments_with_primary_as_song_and_counterpart_as_video)`.
                    let primary_is_song = item.track.video_type == VideoType::MusicAudio;
                    let cp_is_song = cp_video_type == VideoType::MusicAudio;
                    if !primary_is_song && (cp_is_song || cp_video_type == VideoType::Unknown) {
                        // Primary is the music video; counterpart is the studio song -> swap starts.
                        let mut normalized: Vec<Segment> = raw_segments
                            .into_iter()
                            .map(|s| Segment {
                                primary_start_ms: s.counterpart_start_ms,
                                counterpart_start_ms: s.primary_start_ms,
                                duration_ms: s.duration_ms,
                            })
                            .collect();
                        normalized.sort_by_key(|s| s.primary_start_ms);
                        parsed
                            .counterpart_segments
                            .insert(item.track.id.clone(), (cp_id, normalized));
                    } else if primary_is_song && !cp_is_song {
                        // Primary is the studio song; counterpart is the music video -> already song→video!
                        parsed
                            .counterpart_segments
                            .insert(cp_id, (item.track.id.clone(), raw_segments));
                    }
                }
                parsed.items.push(item);
            }
            continue;
        }

        if let Some(ppvr) = entry.get("playlistPanelVideoRenderer")
            && let Some((item, selected)) =
                parse_queue_video(ppvr, None, in_automix, parsed.playlist_id.as_deref())
        {
            if selected && parsed.current_index.is_none() {
                parsed.current_index = Some(parsed.items.len());
            }
            parsed.items.push(item);
        }
    }
}

fn parse_counterpart_info(wrapper: &Value) -> (Option<String>, VideoType, Vec<Segment>) {
    let Some(counterparts) = wrapper.get("counterpart").and_then(Value::as_array) else {
        return (None, VideoType::Unknown, Vec::new());
    };

    let mut fallback: Option<(String, VideoType, Vec<Segment>)> = None;

    for cp in counterparts {
        let renderer = &cp["counterpartRenderer"]["playlistPanelVideoRenderer"];
        let Some(cp_id) = non_empty_str(&renderer["videoId"])
            .or_else(|| non_empty_str(&renderer["navigationEndpoint"]["watchEndpoint"]["videoId"]))
        else {
            continue;
        };

        let cp_type = {
            let direct = parse_video_type(&renderer["navigationEndpoint"]);
            if direct != VideoType::Unknown {
                direct
            } else {
                find_key(renderer, "musicVideoType")
                    .and_then(Value::as_str)
                    .map(video_type_from_str)
                    .unwrap_or(VideoType::Unknown)
            }
        };

        let segments = parse_segments(&cp["segmentMap"]);
        if !segments.is_empty() {
            return (Some(cp_id), cp_type, segments);
        }
        if fallback.is_none() {
            fallback = Some((cp_id, cp_type, segments));
        }
    }

    match fallback {
        Some((id, vt, segs)) => (Some(id), vt, segs),
        None => (None, VideoType::Unknown, Vec::new()),
    }
}

fn parse_segments(segment_map: &Value) -> Vec<Segment> {
    let Some(list) = segment_map.get("segment").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut segments: Vec<Segment> = list
        .iter()
        .filter_map(|seg| {
            // Proto3 JSON omits zero-valued timestamps, so default missing start offsets to 0
            // while requiring a valid duration.
            let duration_ms = json_u64(&seg["durationMilliseconds"]).filter(|&d| d > 0)?;
            let primary_start_ms = json_u64(&seg["primaryVideoStartTimeMilliseconds"]).unwrap_or(0);
            let counterpart_start_ms =
                json_u64(&seg["counterpartVideoStartTimeMilliseconds"]).unwrap_or(0);
            Some(Segment {
                primary_start_ms,
                counterpart_start_ms,
                duration_ms,
            })
        })
        .collect();

    segments.sort_by_key(|s| s.primary_start_ms);
    segments
}

fn parse_queue_video(
    node: &Value,
    counterpart_id: Option<String>,
    is_automix: bool,
    fallback_playlist_id: Option<&str>,
) -> Option<(QueueItem, bool)> {
    let id = non_empty_str(&node["videoId"])
        .or_else(|| non_empty_str(&node["navigationEndpoint"]["watchEndpoint"]["videoId"]))?;
    let title = runs_text(&node["title"]);
    let selected = node["selected"].as_bool().unwrap_or(false);

    let long_groups = split_run_groups(&node["longBylineText"]);
    let mut meta = classify_groups(&long_groups, true);

    if meta.artists.is_empty() {
        let short_groups = split_run_groups(&node["shortBylineText"]);
        meta.artists = short_groups.iter().flat_map(|g| extract_names(g)).collect();
    }

    let menu = parse_menu(&node["menu"]);
    if meta.album.is_none()
        && let Some(album_browse) = menu.album
    {
        meta.album = Some(Link {
            text: String::new(),
            browse: Some(album_browse),
        });
    }

    let author = runs_text_opt(&node["shortBylineText"]).unwrap_or_else(|| {
        meta.artists
            .iter()
            .map(|a| a.text.as_str())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ")
    });

    let channel_id = meta
        .artists
        .iter()
        .find_map(|a| a.browse.as_ref().map(|b| b.id.clone()))
        .or_else(|| menu.artist.map(|b| b.id));

    let length_str = runs_text(&node["lengthText"]);
    let duration_seconds = parse_duration_seconds(&length_str);

    let video_type = {
        let direct = parse_video_type(&node["navigationEndpoint"]);
        if direct != VideoType::Unknown {
            direct
        } else {
            find_key(node, "musicVideoType")
                .and_then(Value::as_str)
                .map(video_type_from_str)
                .unwrap_or(VideoType::Unknown)
        }
    };

    let is_live = length_str.trim().eq_ignore_ascii_case("LIVE")
        || node["thumbnailOverlays"]
            .as_array()
            .is_some_and(|overlays| {
                overlays.iter().any(|o| {
                    o["thumbnailOverlayTimeStatusRenderer"]["style"].as_str() == Some("LIVE")
                })
            });

    let playlist_id = non_empty_str(&node["navigationEndpoint"]["watchEndpoint"]["playlistId"])
        .or_else(|| fallback_playlist_id.map(str::to_owned));
    let set_video_id = non_empty_str(&node["playlistSetVideoId"]);

    let track = Track {
        id,
        title,
        author,
        artists: meta.artists,
        album: meta.album,
        channel_id,
        duration_seconds,
        thumbnails: parse_thumbs(&node["thumbnail"]),
        like_status: menu.like_status.unwrap_or(LikeStatus::Unknown),
        video_type,
        is_live,
        local_path: None,
        local_cover_path: None,
        playlist_id,
    };

    Some((
        QueueItem {
            track,
            set_video_id,
            counterpart_id,
            is_automix,
        },
        selected,
    ))
}

// ---------------------------------------------------------------------------
// Timed Lyrics & Account Helpers
// ---------------------------------------------------------------------------

fn parse_timed_lyric_entries(entries: &[Value]) -> Vec<LyricLine> {
    entries
        .iter()
        .filter_map(|entry| {
            let cue = &entry["cueRange"];
            let end_opt = json_f64(&cue["endTimeMilliseconds"])
                .or_else(|| json_f64(&entry["endTimeMilliseconds"]))
                .or_else(|| json_f64(&entry["endTimeMs"]));
            let start_ms = json_f64(&cue["startTimeMilliseconds"])
                .or_else(|| json_f64(&entry["startTimeMilliseconds"]))
                .or_else(|| json_f64(&entry["startTimeMs"]))
                .or_else(|| end_opt.map(|_| 0.0))?;
            let end_ms = end_opt.unwrap_or(start_ms);

            let text = if entry.get("lyricLine").is_some() {
                runs_text(&entry["lyricLine"])
            } else {
                runs_text(&entry["text"])
            };

            Some(LyricLine {
                start_secs: start_ms / 1000.0,
                end_secs: end_ms / 1000.0,
                text,
            })
        })
        .collect()
}

fn detect_premium(raw: &Value, header: &Value) -> bool {
    if let Some(flag) = header
        .get("premium")
        .or_else(|| raw.get("premium"))
        .and_then(Value::as_bool)
    {
        return flag;
    }

    // Check badges on the account header.
    if let Some(badges) = header.get("badges").and_then(Value::as_array) {
        for badge in badges {
            let icon = find_key(badge, "iconType")
                .and_then(Value::as_str)
                .unwrap_or("");
            if icon.to_ascii_uppercase().contains("PREMIUM") {
                return true;
            }
        }
    }

    // Inspect multiPageMenuRenderer links: free accounts show "Get Music Premium",
    // whereas subscribed accounts show "Paid memberships" / "Your Premium benefits".
    let Some(menu) = find_key(raw, "multiPageMenuRenderer") else {
        return false;
    };
    let Some(sections) = menu.get("sections").and_then(Value::as_array) else {
        return false;
    };

    let mut saw_upgrade_prompt = false;
    let mut saw_membership_link = false;

    for section in sections {
        let Some(items) = section["multiPageMenuSectionRenderer"]["items"].as_array() else {
            continue;
        };
        for item in items {
            let Some(link) = item.get("compactLinkRenderer") else {
                continue;
            };
            let title = runs_text(&link["title"]).to_ascii_lowercase();
            let url = link["navigationEndpoint"]["urlEndpoint"]["url"]
                .as_str()
                .unwrap_or("")
                .to_ascii_lowercase();

            if title.contains("get music premium")
                || title.contains("get youtube premium")
                || title.contains("try it free")
                || url.contains("/music_premium")
            {
                saw_upgrade_prompt = true;
            } else if title.contains("premium benefits")
                || title.contains("paid memberships")
                || url.contains("/paid_memberships")
            {
                saw_membership_link = true;
            }
        }
    }

    saw_membership_link && !saw_upgrade_prompt
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn kind_of_browse_maps_known_prefixes() {
        assert_eq!(kind_of_browse("MPREb_R6C9lU4QEg2"), ItemKind::Album);
        assert_eq!(kind_of_browse("OLAK5uy_m59x-hBFsC"), ItemKind::Album);
        assert_eq!(kind_of_browse("VLPL123456"), ItemKind::Playlist);
        assert_eq!(kind_of_browse("PL123456"), ItemKind::Playlist);
        assert_eq!(kind_of_browse("LM"), ItemKind::Playlist);
        assert_eq!(kind_of_browse("RDCLAK5uy_abc"), ItemKind::Playlist);
        assert_eq!(kind_of_browse("FEmusic_liked_videos"), ItemKind::Playlist);
        assert_eq!(kind_of_browse("UCr_iyUANcn9OX_yy9piYoLw"), ItemKind::Artist);
        assert_eq!(kind_of_browse("MPAD12345"), ItemKind::Artist);
        assert_eq!(kind_of_browse("MPSPP_show1"), ItemKind::Podcast);
        assert_eq!(kind_of_browse("MPSP_show2"), ItemKind::Podcast);
        assert_eq!(
            kind_of_browse("FEmusic_moods_and_genres_category"),
            ItemKind::Mood
        );
        assert_eq!(kind_of_browse("FEmusic_home"), ItemKind::Other);
    }

    #[test]
    fn best_thumbnail_selects_smallest_sufficient_or_largest() {
        let thumbs = vec![
            Thumbnail {
                url: "https://img/60".into(),
                width: 60,
                height: 60,
            },
            Thumbnail {
                url: "https://img/226".into(),
                width: 226,
                height: 226,
            },
            Thumbnail {
                url: "https://img/544".into(),
                width: 544,
                height: 544,
            },
        ];

        assert_eq!(best_thumbnail(&[], 100), None);

        let sleeve = "https://lh3.googleusercontent.com/a=b=w544-h544-l90-rj";
        assert_eq!(
            sized_picture(sleeve, 120),
            "https://lh3.googleusercontent.com/a=b=w120-h120-l90-rj"
        );
        assert_eq!(
            picture_base(sleeve),
            "https://lh3.googleusercontent.com/a=b"
        );
        for still in [
            "https://i.ytimg.com/vi/x/sddefault.jpg?a=w1",
            "",
            "/a/cover.jpg",
        ] {
            assert_eq!(sized_picture(still, 120), still);
            assert_eq!(picture_base(still), still);
        }
        assert_eq!(best_thumbnail(&thumbs, 120), Some("https://img/226"));
        assert_eq!(best_thumbnail(&thumbs, 226), Some("https://img/226"));
        assert_eq!(best_thumbnail(&thumbs, 1000), Some("https://img/544"));
        assert_eq!(best_thumbnail(&thumbs, 0), Some("https://img/544"));
    }

    #[test]
    fn parse_browse_home_chips_shelves_and_continuation() {
        let raw = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "selected": true,
                            "content": {
                                "sectionListRenderer": {
                                    "header": {
                                        "chipCloudRenderer": {
                                            "chips": [{
                                                "chipCloudChipRenderer": {
                                                    "text": { "runs": [{ "text": "Relax" }] },
                                                    "isSelected": false,
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": {
                                                            "browseId": "FEmusic_home",
                                                            "params": "ggRelax"
                                                        }
                                                    }
                                                }
                                            }]
                                        }
                                    },
                                    "contents": [{
                                        "musicCarouselShelfRenderer": {
                                            "header": {
                                                "musicCarouselShelfBasicHeaderRenderer": {
                                                    "title": { "runs": [{ "text": "Quick picks" }] },
                                                    "strapline": { "runs": [{ "text": "START RADIO FROM A SONG" }] }
                                                }
                                            },
                                            "contents": [{
                                                "musicTwoRowItemRenderer": {
                                                    "title": { "runs": [{ "text": "Chill Mix" }] },
                                                    "subtitle": { "runs": [{ "text": "Playlist" }, { "text": " • " }, { "text": "YouTube Music" }] },
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": {
                                                            "browseId": "VLRDCLAK5uy_chill",
                                                            "browseEndpointContextSupportedConfigs": {
                                                                "browseEndpointContextMusicConfig": {
                                                                    "pageType": "MUSIC_PAGE_TYPE_PLAYLIST"
                                                                }
                                                            }
                                                        }
                                                    },
                                                    "thumbnailRenderer": {
                                                        "musicThumbnailRenderer": {
                                                            "thumbnail": {
                                                                "thumbnails": [{ "url": "//lh3.test/art.jpg", "width": 226, "height": 226 }]
                                                            }
                                                        }
                                                    }
                                                }
                                            }]
                                        }
                                    }],
                                    "continuations": [{
                                        "nextContinuationData": { "continuation": "tok_home_2" }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });

        let page = parse_browse_page(&raw);
        assert!(page.header.is_none());
        assert_eq!(page.chips.len(), 1);
        assert_eq!(page.chips[0].text, "Relax");
        assert_eq!(page.chips[0].browse.params.as_deref(), Some("ggRelax"));
        assert_eq!(page.continuation.as_deref(), Some("tok_home_2"));
        assert_eq!(page.sections.len(), 1);
        assert_eq!(page.sections[0].layout, SectionLayout::Cards);
        assert_eq!(page.sections[0].title.as_deref(), Some("Quick picks"));
        assert_eq!(
            page.sections[0].strapline.as_deref(),
            Some("START RADIO FROM A SONG")
        );
        let item = &page.sections[0].items[0];
        assert_eq!(item.key, "VLRDCLAK5uy_chill");
        assert_eq!(item.kind, ItemKind::Playlist);
        assert_eq!(item.thumbs[0].url, "https://lh3.test/art.jpg");
    }

    #[test]
    fn parse_browse_album_and_editable_playlist() {
        let album_raw = json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicResponsiveHeaderRenderer": {
                                            "title": { "runs": [{ "text": "In Rainbows" }] },
                                            "subtitle": { "runs": [{ "text": "Album" }, { "text": " • " }, { "text": "2007" }] },
                                            "straplineTextOne": {
                                                "runs": [{
                                                    "text": "Radiohead",
                                                    "navigationEndpoint": {
                                                        "browseEndpoint": {
                                                            "browseId": "UCr_iyUANcn9OX_yy9piYoLw",
                                                            "browseEndpointContextSupportedConfigs": {
                                                                "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" }
                                                            }
                                                        }
                                                    }
                                                }]
                                            },
                                            "secondSubtitle": { "runs": [{ "text": "10 songs" }, { "text": " • " }, { "text": "42 minutes" }] },
                                            "buttons": [
                                                {
                                                    "toggleButtonRenderer": {
                                                        "isToggled": true,
                                                        "defaultIcon": { "iconType": "BOOKMARK_BORDER" },
                                                        "toggledIcon": { "iconType": "BOOKMARK" }
                                                    }
                                                },
                                                {
                                                    "musicPlayButtonRenderer": {
                                                        "playNavigationEndpoint": {
                                                            "watchPlaylistEndpoint": { "playlistId": "OLAK5uy_inrainbows" }
                                                        }
                                                    }
                                                }
                                            ]
                                        }
                                    }]
                                }
                            }
                        }
                    }],
                    "secondaryContents": {
                        "sectionListRenderer": {
                            "contents": [{
                                "musicShelfRenderer": {
                                    "contents": [{
                                        "musicResponsiveListItemRenderer": {
                                            "playlistItemData": { "videoId": "vid_15step", "playlistSetVideoId": "set_1" },
                                            "badges": [{
                                                "musicInlineBadgeRenderer": {
                                                    "icon": { "iconType": "MUSIC_EXPLICIT_BADGE" }
                                                }
                                            }],
                                            "flexColumns": [
                                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "15 Step" }] } } },
                                                { "musicResponsiveListItemFlexColumnRenderer": { "text": {} } },
                                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "24M plays" }] } } }
                                            ],
                                            "fixedColumns": [
                                                { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "3:58" }] } } }
                                            ],
                                            "menu": {
                                                "menuRenderer": {
                                                    "topLevelButtons": [{
                                                        "likeButtonRenderer": { "likeStatus": "LIKE" }
                                                    }],
                                                    "items": [{
                                                        "toggleMenuServiceItemRenderer": {
                                                            "defaultIcon": { "iconType": "LIBRARY_ADD" },
                                                            "defaultServiceEndpoint": { "feedbackEndpoint": { "feedbackToken": "tok_add" } },
                                                            "toggledServiceEndpoint": { "feedbackEndpoint": { "feedbackToken": "tok_rem" } }
                                                        }
                                                    }]
                                                }
                                            }
                                        }
                                    }]
                                }
                            }]
                        }
                    }
                }
            }
        });

        let page = parse_browse_page(&album_raw);
        let hdr = page.header.expect("album header");
        assert_eq!(hdr.kind, ItemKind::Album);
        assert_eq!(hdr.title, "In Rainbows");
        assert_eq!(hdr.saved, Some(true));
        assert!(!hdr.editable);
        assert_eq!(hdr.playlist_id.as_deref(), Some("OLAK5uy_inrainbows"));
        assert_eq!(hdr.facts, vec!["10 songs", "42 minutes"]);

        let track = &page.sections[0].items[0];
        assert_eq!(track.title, "15 Step");
        assert_eq!(track.video_id.as_deref(), Some("vid_15step"));
        assert_eq!(track.set_video_id.as_deref(), Some("set_1"));
        assert_eq!(track.key, "vid_15step:set_1");
        assert_eq!(track.duration.as_deref(), Some("3:58"));
        assert_eq!(track.plays.as_deref(), Some("24M plays"));
        assert!(track.explicit);
        assert_eq!(track.like_status, Some(LikeStatus::Like));
        assert_eq!(track.in_library, Some(false));
        assert_eq!(
            track.library_tokens,
            Some(("tok_add".to_owned(), "tok_rem".to_owned()))
        );
        assert_eq!(track.artists.len(), 1);
        assert_eq!(track.artists[0].text, "Radiohead");

        // Editable playlist header sets editable = true.
        let editable_raw = json!({
            "contents": {
                "twoColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicEditablePlaylistDetailHeaderRenderer": {
                                            "playlistId": "PL_MY_LIST",
                                            "header": {
                                                "musicResponsiveHeaderRenderer": {
                                                    "title": { "runs": [{ "text": "Late Night" }] },
                                                    "subtitle": { "runs": [{ "text": "Playlist" }, { "text": " • " }, { "text": "Private" }] }
                                                }
                                            }
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });
        let edit_page = parse_browse_page(&editable_raw);
        let edit_hdr = edit_page.header.expect("editable header");
        assert!(edit_hdr.editable);
        assert_eq!(edit_hdr.kind, ItemKind::Playlist);
        assert_eq!(edit_hdr.playlist_id.as_deref(), Some("PL_MY_LIST"));
    }

    #[test]
    fn parse_browse_artist_header() {
        let raw = json!({
            "header": {
                "musicImmersiveHeaderRenderer": {
                    "title": { "runs": [{ "text": "Fleetwood Mac" }] },
                    "description": { "runs": [{ "text": "British-American rock band" }] },
                    "monthlyListenerCount": { "runs": [{ "text": "52M monthly audience" }] },
                    "playButton": {
                        "buttonRenderer": {
                            "icon": { "iconType": "MUSIC_SHUFFLE" },
                            "navigationEndpoint": {
                                "watchEndpoint": { "videoId": "v1", "playlistId": "RDAO123" }
                            }
                        }
                    },
                    "startRadioButton": {
                        "buttonRenderer": {
                            "icon": { "iconType": "MIX" },
                            "navigationEndpoint": {
                                "watchEndpoint": { "videoId": "v2", "playlistId": "RDEM123" }
                            }
                        }
                    },
                    "subscriptionButton": {
                        "subscribeButtonRenderer": {
                            "channelId": "UCCzULu3prrEaPvM2ZtkJlYQ",
                            "subscribed": true,
                            "subscriberCountText": { "runs": [{ "text": "2.33M subscribers" }] }
                        }
                    }
                }
            },
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{ "tabRenderer": { "content": { "sectionListRenderer": { "contents": [] } } } }]
                }
            }
        });

        let page = parse_browse_page(&raw);
        let hdr = page.header.expect("artist header");
        assert_eq!(hdr.kind, ItemKind::Artist);
        assert_eq!(hdr.title, "Fleetwood Mac");
        assert_eq!(hdr.facts, vec!["52M monthly audience"]);
        assert_eq!(
            hdr.shuffle.as_ref().and_then(|w| w.playlist_id.as_deref()),
            Some("RDAO123")
        );
        assert_eq!(
            hdr.radio.as_ref().and_then(|w| w.playlist_id.as_deref()),
            Some("RDEM123")
        );
        let ch = hdr.channel.expect("channel info");
        assert_eq!(ch.id, "UCCzULu3prrEaPvM2ZtkJlYQ");
        assert!(ch.subscribed);
        assert_eq!(ch.subscriber_count.as_deref(), Some("2.33M subscribers"));
    }

    #[test]
    fn parse_search_top_result_dedup_message_and_chips() {
        let raw = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "selected": true,
                            "content": {
                                "sectionListRenderer": {
                                    "header": {
                                        "chipCloudRenderer": {
                                            "chips": [{
                                                "chipCloudChipRenderer": {
                                                    "text": { "runs": [{ "text": "Songs" }] },
                                                    "isSelected": false,
                                                    "navigationEndpoint": {
                                                        "searchEndpoint": {
                                                            "query": "radiohead",
                                                            "params": "EgWKAQIIAWo"
                                                        }
                                                    }
                                                }
                                            }]
                                        }
                                    },
                                    "contents": [
                                        {
                                            "itemSectionRenderer": {
                                                "contents": [{
                                                    "didYouMeanRenderer": {
                                                        "didYouMean": { "runs": [{ "text": "Did you mean: " }] },
                                                        "correctedQuery": { "runs": [{ "text": "radiohead" }] },
                                                        "correctedQueryEndpoint": { "searchEndpoint": { "query": "radiohead" } }
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "musicCardShelfRenderer": {
                                                "title": {
                                                    "runs": [{
                                                        "text": "In Rainbows",
                                                        "navigationEndpoint": {
                                                            "browseEndpoint": {
                                                                "browseId": "MPREb_R6C9lU4QEg2",
                                                                "browseEndpointContextSupportedConfigs": {
                                                                    "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ALBUM" }
                                                                }
                                                            }
                                                        }
                                                    }]
                                                },
                                                "subtitle": { "runs": [{ "text": "Album" }, { "text": " • " }, { "text": "2007" }] },
                                                "buttons": [{
                                                    "buttonRenderer": {
                                                        "icon": { "iconType": "PLAY_ARROW" },
                                                        "command": { "watchPlaylistEndpoint": { "playlistId": "OLAK5uy_123" } }
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "musicShelfRenderer": {
                                                "title": { "runs": [{ "text": "Albums" }] },
                                                "contents": [
                                                    {
                                                        "musicResponsiveListItemRenderer": {
                                                            "navigationEndpoint": {
                                                                "browseEndpoint": { "browseId": "MPREb_R6C9lU4QEg2" }
                                                            },
                                                            "flexColumns": [
                                                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "In Rainbows" }] } } }
                                                            ]
                                                        }
                                                    },
                                                    {
                                                        "musicResponsiveListItemRenderer": {
                                                            "navigationEndpoint": {
                                                                "browseEndpoint": { "browseId": "MPREb_OTHER" }
                                                            },
                                                            "flexColumns": [
                                                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "OK Computer" }] } } }
                                                            ]
                                                        }
                                                    }
                                                ]
                                            }
                                        }
                                    ]
                                }
                            }
                        }
                    }]
                }
            }
        });

        let page = parse_search_page(&raw);
        assert_eq!(page.chips.len(), 1);
        assert_eq!(page.chips[0].text, "Songs");
        assert_eq!(page.chips[0].browse.id, "radiohead");
        assert_eq!(page.chips[0].browse.params.as_deref(), Some("EgWKAQIIAWo"));

        assert_eq!(page.sections.len(), 3);
        assert_eq!(page.sections[0].layout, SectionLayout::Message);
        assert_eq!(
            page.sections[0].title.as_deref(),
            Some("Did you mean: radiohead")
        );

        assert_eq!(page.sections[1].layout, SectionLayout::Feature);
        assert_eq!(page.sections[1].items.len(), 1);
        assert_eq!(page.sections[1].items[0].key, "MPREb_R6C9lU4QEg2");

        // Duplicate "In Rainbows" was removed from the Albums section; "OK Computer" remains.
        assert_eq!(page.sections[2].title.as_deref(), Some("Albums"));
        assert_eq!(page.sections[2].items.len(), 1);
        assert_eq!(page.sections[2].items[0].title, "OK Computer");
    }

    #[test]
    fn parse_queue_wrapper_segments_automix_and_tabs() {
        let raw: Value = serde_json::from_str(
            r#"{
                "contents": {
                    "singleColumnMusicWatchNextResultsRenderer": {
                        "tabbedRenderer": {
                            "watchNextTabbedResultsRenderer": {
                                "tabs": [
                                    {
                                        "tabRenderer": {
                                            "title": "Up next",
                                            "selected": true,
                                            "content": {
                                                "musicQueueRenderer": {
                                                    "content": {
                                                        "playlistPanelRenderer": {
                                                            "playlistId": "RDAMVMvid_mv",
                                                            "contents": [
                                                                {
                                                                    "playlistPanelVideoWrapperRenderer": {
                                                                        "primaryRenderer": {
                                                                            "playlistPanelVideoRenderer": {
                                                                                "videoId": "vid_mv",
                                                                                "selected": true,
                                                                                "playlistSetVideoId": "SET_A",
                                                                                "title": { "runs": [{ "text": "Reckoner" }] },
                                                                                "shortBylineText": { "runs": [{ "text": "Radiohead" }] },
                                                                                "longBylineText": {
                                                                                    "runs": [
                                                                                        {
                                                                                            "text": "Radiohead",
                                                                                            "navigationEndpoint": {
                                                                                                "browseEndpoint": { "browseId": "UCr_radiohead" }
                                                                                            }
                                                                                        },
                                                                                        { "text": " • " },
                                                                                        {
                                                                                            "text": "In Rainbows",
                                                                                            "navigationEndpoint": {
                                                                                                "browseEndpoint": { "browseId": "MPREb_inrainbows" }
                                                                                            }
                                                                                        }
                                                                                    ]
                                                                                },
                                                                                "lengthText": { "runs": [{ "text": "4:50" }] },
                                                                                "navigationEndpoint": {
                                                                                    "watchEndpoint": {
                                                                                        "videoId": "vid_mv",
                                                                                        "playlistId": "RDAMVMvid_mv",
                                                                                        "watchEndpointMusicSupportedConfigs": {
                                                                                            "watchEndpointMusicConfig": {
                                                                                                "musicVideoType": "MUSIC_VIDEO_TYPE_OMV"
                                                                                            }
                                                                                        }
                                                                                    }
                                                                                }
                                                                            }
                                                                        },
                                                                        "counterpart": [{
                                                                            "counterpartRenderer": {
                                                                                "playlistPanelVideoRenderer": {
                                                                                    "videoId": "vid_song"
                                                                                }
                                                                            },
                                                                            "segmentMap": {
                                                                                "segment": [{
                                                                                    "primaryVideoStartTimeMilliseconds": "5000",
                                                                                    "counterpartVideoStartTimeMilliseconds": "0",
                                                                                    "durationMilliseconds": "285000"
                                                                                }]
                                                                            }
                                                                        }]
                                                                    }
                                                                },
                                                                {
                                                                    "automixPreviewVideoRenderer": {
                                                                        "content": {}
                                                                    }
                                                                },
                                                                {
                                                                    "playlistPanelVideoRenderer": {
                                                                        "videoId": "vid_auto",
                                                                        "selected": false,
                                                                        "title": { "runs": [{ "text": "Weird Fishes" }] },
                                                                        "shortBylineText": { "runs": [{ "text": "Radiohead" }] },
                                                                        "lengthText": { "runs": [{ "text": "5:18" }] }
                                                                    }
                                                                }
                                                            ],
                                                            "continuations": [{
                                                                "nextRadioContinuationData": { "continuation": "radio_tok_1" }
                                                            }]
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    },
                                    {
                                        "tabRenderer": {
                                            "title": "Lyrics",
                                            "endpoint": {
                                                "browseEndpoint": {
                                                    "browseId": "MPLYt_reckoner",
                                                    "browseEndpointContextSupportedConfigs": {
                                                        "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_TRACK_LYRICS" }
                                                    }
                                                }
                                            }
                                        }
                                    },
                                    {
                                        "tabRenderer": {
                                            "title": "Related",
                                            "endpoint": {
                                                "browseEndpoint": {
                                                    "browseId": "MPTRt_reckoner",
                                                    "browseEndpointContextSupportedConfigs": {
                                                        "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_TRACK_RELATED" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                ]
                            }
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        let queue = parse_queue(&raw);
        assert_eq!(queue.current_index, Some(0));
        assert_eq!(queue.playlist_id.as_deref(), Some("RDAMVMvid_mv"));
        assert_eq!(queue.lyrics_browse_id.as_deref(), Some("MPLYt_reckoner"));
        assert_eq!(queue.related_browse_id.as_deref(), Some("MPTRt_reckoner"));
        assert_eq!(queue.continuation.as_deref(), Some("radio_tok_1"));
        assert_eq!(queue.items.len(), 2);

        let first = &queue.items[0];
        assert_eq!(first.track.id, "vid_mv");
        assert_eq!(first.track.duration_seconds, 290);
        assert_eq!(first.track.video_type, VideoType::MusicVideo);
        assert_eq!(first.track.channel_id.as_deref(), Some("UCr_radiohead"));
        assert_eq!(
            first.track.album.as_ref().map(|a| a.text.as_str()),
            Some("In Rainbows")
        );
        assert_eq!(first.set_video_id.as_deref(), Some("SET_A"));
        assert_eq!(first.counterpart_id.as_deref(), Some("vid_song"));
        assert!(!first.is_automix);

        assert!(queue.items[1].is_automix);
        assert_eq!(queue.items[1].track.id, "vid_auto");

        let (cp_id, segs) = queue
            .counterpart_segments
            .get("vid_mv")
            .expect("counterpart segments");
        assert_eq!(cp_id, "vid_song");
        // Normalized to song→video (`primary_start_ms` = song 0ms, `counterpart_start_ms` = video 5000ms)
        assert_eq!(
            segs,
            &vec![Segment {
                primary_start_ms: 0,
                counterpart_start_ms: 5000,
                duration_ms: 285000,
            }]
        );
    }

    #[test]
    fn parse_timed_and_plain_lyrics() {
        let timed_model = json!({
            "contents": {
                "elementRenderer": {
                    "newElement": {
                        "type": {
                            "componentType": {
                                "model": {
                                    "timedLyricsModel": {
                                        "lyricsData": {
                                            "timedLyricsData": [
                                                {
                                                    "lyricLine": "First line",
                                                    "cueRange": {
                                                        "startTimeMilliseconds": "1500",
                                                        "endTimeMilliseconds": "4000"
                                                    }
                                                },
                                                {
                                                    "lyricLine": "Second line",
                                                    "cueRange": {
                                                        "startTimeMilliseconds": "4000",
                                                        "endTimeMilliseconds": "7500"
                                                    }
                                                }
                                            ],
                                            "sourceMessage": "Source: Musixmatch"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });

        let lyrics = parse_timed_lyrics(&timed_model).expect("timed model lyrics");
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[0].text, "First line");
        assert!((lyrics.lines[0].start_secs - 1.5).abs() < 1e-6);
        assert!((lyrics.lines[0].end_secs - 4.0).abs() < 1e-6);
        assert_eq!(lyrics.source.as_deref(), Some("Source: Musixmatch"));
        assert!(lyrics.plain.is_none());

        let timed_renderer = json!({
            "contents": {
                "timedLyricsRenderer": {
                    "timedLyricsContent": [{
                        "lyricLine": "Android renderer line",
                        "cueRange": { "startTimeMilliseconds": 2000, "endTimeMilliseconds": 5000 }
                    }],
                    "footer": { "runs": [{ "text": "Source: LyricFind" }] }
                }
            }
        });
        let renderer_lyrics = parse_timed_lyrics(&timed_renderer).expect("timed renderer lyrics");
        assert_eq!(renderer_lyrics.lines.len(), 1);
        assert_eq!(renderer_lyrics.lines[0].text, "Android renderer line");
        assert_eq!(renderer_lyrics.source.as_deref(), Some("Source: LyricFind"));

        let plain_raw = json!({
            "contents": {
                "sectionListRenderer": {
                    "contents": [{
                        "musicDescriptionShelfRenderer": {
                            "description": { "runs": [{ "text": "Line A\nLine B" }] },
                            "footer": { "runs": [{ "text": "Source: Musixmatch" }] }
                        }
                    }]
                }
            }
        });
        let plain = parse_timed_lyrics(&plain_raw).expect("plain lyrics");
        assert!(plain.lines.is_empty());
        assert_eq!(plain.plain.as_deref(), Some("Line A\nLine B"));
        assert_eq!(plain.source.as_deref(), Some("Source: Musixmatch"));
    }

    #[test]
    fn parse_suggestions_queries_and_items() {
        let raw = json!({
            "contents": [
                {
                    "searchSuggestionsSectionRenderer": {
                        "contents": [
                            {
                                "searchSuggestionRenderer": {
                                    "suggestion": { "runs": [{ "text": "radioh" }, { "text": "ead" }] },
                                    "navigationEndpoint": { "searchEndpoint": { "query": "radiohead" } }
                                }
                            },
                            {
                                "historySuggestionRenderer": {
                                    "suggestion": { "runs": [{ "text": "daft punk" }] }
                                }
                            }
                        ]
                    }
                },
                {
                    "searchSuggestionsSectionRenderer": {
                        "contents": [{
                            "musicResponsiveListItemRenderer": {
                                "navigationEndpoint": {
                                    "browseEndpoint": {
                                        "browseId": "UCr_iyUANcn9OX_yy9piYoLw",
                                        "browseEndpointContextSupportedConfigs": {
                                            "browseEndpointContextMusicConfig": { "pageType": "MUSIC_PAGE_TYPE_ARTIST" }
                                        }
                                    }
                                },
                                "flexColumns": [
                                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Radiohead" }] } } },
                                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "212M monthly audience" }] } } }
                                ]
                            }
                        }]
                    }
                }
            ]
        });

        let suggestions = parse_suggestions(&raw);
        assert_eq!(suggestions.len(), 3);
        assert_eq!(suggestions[0].text, "radiohead");
        assert!(suggestions[0].item.is_none());
        assert_eq!(suggestions[1].text, "daft punk");
        assert!(suggestions[1].item.is_none());
        assert_eq!(suggestions[2].text, "Radiohead");
        assert_eq!(
            suggestions[2].item.as_ref().map(|i| i.kind),
            Some(ItemKind::Artist)
        );
    }

    #[test]
    fn accounts_are_told_apart_by_their_sign_in_address() {
        let account = |name: &str, address: &str, disabled: bool| {
            json!({ "accountItem": {
                "accountName": { "simpleText": name },
                "isDisabled": disabled,
                "serviceEndpoint": { "selectActiveIdentityEndpoint": { "supportedTokens": [
                    { "accountStateToken": { "hasChannel": true } },
                    { "accountSigninToken": { "signinUrl": address } }
                ] } }
            } })
        };
        let google = |address: &str, accounts: Value| {
            json!({ "accountSectionListRenderer": {
                "header": { "googleAccountHeaderRenderer": { "email": { "simpleText": address } } },
                "contents": [{ "accountItemSectionRenderer": { "contents": accounts } }]
            } })
        };
        let mut band = account("Band", "/signin?authuser=0&pageid=123&x=1", false);
        band["accountItem"]["channelHandle"] = json!({ "simpleText": "@band" });
        let raw = json!({ "data": { "actions": [{ "sections": [
            google("a@x", json!([account("Alex", "/signin?authuser=0", false), band])),
            google("b@x", json!([
                account("Work", "/signin?authuser=1", false),
                account("Gone", "/signin?authuser=2", true),
                { "compactLinkRenderer": {} }
            ])),
        ] }] } });
        let found = parse_accounts(&raw);
        let found: Vec<_> = found
            .iter()
            .map(|found| {
                let Identity { account, page } = &found.identity;
                let handle = found.handle.as_deref();
                (found.name.as_str(), handle, *account, page.as_deref())
            })
            .collect();
        let wanted = [
            ("Alex", Some("a@x"), 0, None),
            ("Band", Some("@band"), 0, Some("123")),
            ("Work", Some("b@x"), 1, None),
        ];
        assert_eq!(found, wanted);
    }

    #[test]
    fn parse_account_info_signed_in_and_out() {
        assert!(!parse_account_info(&json!({})).signed_in);

        let raw = json!({
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "runs": [{ "text": "Alex Rivera" }] },
                                    "channelHandle": { "runs": [{ "text": "@alexr" }] },
                                    "accountPhoto": {
                                        "thumbnails": [
                                            { "url": "https://img/48", "width": 48, "height": 48 },
                                            { "url": "https://img/120", "width": 120, "height": 120 }
                                        ]
                                    }
                                }
                            },
                            "sections": [{
                                "multiPageMenuSectionRenderer": {
                                    "items": [{
                                        "compactLinkRenderer": {
                                            "title": { "runs": [{ "text": "Paid memberships" }] },
                                            "navigationEndpoint": {
                                                "urlEndpoint": { "url": "https://www.youtube.com/paid_memberships" }
                                            }
                                        }
                                    }]
                                }
                            }]
                        }
                    }
                }
            }]
        });

        let info = parse_account_info(&raw);
        assert!(info.signed_in);
        assert_eq!(info.name.as_deref(), Some("Alex Rivera"));
        assert_eq!(info.handle.as_deref(), Some("@alexr"));
        assert_eq!(info.avatar.as_deref(), Some("https://img/120"));
        assert!(info.premium);
    }

    #[test]
    fn a_chart_is_a_playlist() {
        let kind = |word: &str, shelf: &str| {
            let raw = json!({ "contents": { "twoColumnBrowseResultsRenderer": {
                "tabs": [{ "tabRenderer": { "content": { "sectionListRenderer": { "contents": [{
                    "musicResponsiveHeaderRenderer": {
                        "title": { "runs": [{ "text": "Top 100" }] },
                        "subtitle": { "runs": [{ "text": word }, { "text": " • " }, { "text": "2026" }] }
                    }
                }] } } } }],
                "secondaryContents": { "sectionListRenderer": { "contents": [{ shelf: { "contents": [] } }] } }
            } } });
            parse_browse_page(&raw).header.expect("header").kind
        };
        assert_eq!(
            kind("Chart", "musicPlaylistShelfRenderer"),
            ItemKind::Playlist
        );
        assert_eq!(
            kind("Playlist", "musicPlaylistShelfRenderer"),
            ItemKind::Playlist
        );
        assert_eq!(kind("EP", "musicShelfRenderer"), ItemKind::Album);
        assert_eq!(kind("Album", "musicShelfRenderer"), ItemKind::Album);
    }

    #[test]
    fn more_of_a_playlist_goes_to_its_songs_and_ends() {
        let part = |ids: &[&str], next: Option<&str>| {
            let songs: Vec<Value> = ids
                .iter()
                .map(|id| {
                    serde_json::json!({ "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": id },
                        "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": {
                            "text": { "runs": [{ "text": id }] }
                        } }]
                    } })
                })
                .collect();
            let next = next.map(
                |token| serde_json::json!([{ "nextContinuationData": { "continuation": token } }]),
            );
            parse_continuation(&serde_json::json!({ "continuationContents": {
                "musicPlaylistShelfContinuation": { "contents": songs, "continuations": next }
            } }))
        };
        // The songs, with more to come, and something else below them, as playlists have it
        let mut page = part(&["a", "b"], Some("more songs"));
        page.sections.push(Section {
            title: Some("Related".to_owned()),
            layout: SectionLayout::Cards,
            continuation: None,
            ..page.sections[0].clone()
        });
        page.continuation = Some("more sections".to_owned());

        assert_eq!(page.more(), Some((Some(0), "more songs".to_owned())));
        page.add(Some(0), part(&["c"], None));
        assert_eq!(page.sections[0].items.len(), 3);
        assert_eq!(page.sections[1].items.len(), 2);

        assert_eq!(page.more(), Some((None, "more sections".to_owned())));
        page.add(None, part(&[], Some("and again")));
        assert_eq!(page.more(), None);
        assert_eq!(page.sections.len(), 2);
    }

    #[test]
    fn what_youtube_suggests_is_not_in_the_playlist() {
        let list = |title: Option<&str>, ids: &[&str]| {
            let rows: Vec<Value> = ids
                .iter()
                .map(|id| {
                    json!({ "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": id },
                        "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": {
                            "text": { "runs": [{ "text": id }] }
                        } }]
                    } })
                })
                .collect();
            let title = title.map(|title| json!({ "runs": [{ "text": title }] }));
            parse_continuation(
                &json!({ "continuationContents": { "sectionListContinuation": {
                "contents": [{ "musicShelfRenderer": { "title": title, "contents": rows } }]
            } } }),
            )
        };
        let titles = |page: &Page| -> Vec<Option<String>> {
            page.sections
                .iter()
                .map(|section| section.title.clone())
                .collect()
        };
        let suggestions = || list(Some("Suggestions"), &["x", "y", "z"]);

        let own = |sections| Page {
            header: Some(Header {
                kind: ItemKind::Playlist,
                title: "Empty".to_owned(),
                subtitle: None,
                description: None,
                by: Vec::new(),
                by_thumbs: Vec::new(),
                facts: Vec::new(),
                thumbs: Vec::new(),
                playlist_id: None,
                play: None,
                shuffle: None,
                radio: None,
                editable: true,
                saved: None,
                channel: None,
            }),
            chips: Vec::new(),
            sections,
            continuation: Some("more".to_owned()),
        };
        let mut page = own(list(None, &["a", "b"]).sections);
        page.add(None, suggestions());
        assert_eq!(titles(&page), [None, Some("Suggestions".to_owned())]);
        assert_eq!(page.tracks().len(), 2);
        assert_eq!(page.more_tracks(), None);
        // They could be asked for again and again
        assert_eq!(page.more(), None);

        // One of them is put in
        page.renew(own(list(None, &["a", "b", "y"]).sections));
        let ids = |items: &[Item]| -> Vec<String> {
            let ids = items.iter().filter_map(|item| item.video_id.clone());
            ids.collect()
        };
        assert_eq!(ids(page.tracks()), ["a", "b", "y"]);
        assert_eq!(ids(&page.sections[1].items), ["x", "z"]);
        assert_eq!(page.more(), None);

        // The part of a long list that is there stays as it is
        let mut part = own(list(None, &["a"]).sections);
        part.sections[0].continuation = Some("rest".to_owned());
        page.renew(part);
        assert_eq!(page.tracks().len(), 3);

        let mut page = own(Vec::new());
        page.add(None, suggestions());
        assert_eq!(titles(&page), [None, Some("Suggestions".to_owned())]);
        assert!(page.tracks().is_empty());
    }

    #[test]
    fn rows_know_their_place_in_a_chart_and_on_an_album() {
        let row = |more: Value| {
            let mut row = json!({ "flexColumns": [{
                "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                    { "text": "Song", "navigationEndpoint": { "watchEndpoint": { "videoId": "id" } } }
                ] } }
            }] });
            row.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            let item = parse_list_item(&row, 0).unwrap();
            (item.number, item.trend)
        };
        let chart = |icon: &str| {
            row(
                json!({ "customIndexColumn": { "musicCustomIndexColumnRenderer": {
                "text": { "runs": [{ "text": "4" }] }, "icon": { "iconType": icon }
            } } }),
            )
        };
        let four = || Some("4".to_owned());
        assert_eq!(chart("ARROW_DROP_UP"), (four(), Some(Trend::Up)));
        assert_eq!(chart("ARROW_DROP_DOWN"), (four(), Some(Trend::Down)));
        assert_eq!(chart("ARROW_CHART_NEUTRAL"), (four(), None));
        let on_album = json!({ "index": { "runs": [{ "text": "4" }] } });
        assert_eq!(row(on_album), (four(), None));
        assert_eq!(row(json!({})), (None, None));
    }

    #[test]
    fn rows_of_a_carousel_are_songs_only_if_most_can_be_played() {
        let row = |n: usize, video: bool| {
            let target = if video {
                json!({ "watchEndpoint": { "videoId": format!("vid_{n}") } })
            } else {
                json!({ "browseEndpoint": { "browseId": format!("UC{n}") } })
            };
            json!({ "musicResponsiveListItemRenderer": { "flexColumns": [{
                "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [
                    { "text": format!("Row {n}"), "navigationEndpoint": target }
                ] } }
            }] } })
        };
        let layout = |rows: Vec<Value>| {
            let node = json!({ "musicCarouselShelfRenderer": { "contents": rows } });
            parse_section_node(&node, 0).unwrap()[0].layout
        };
        assert_eq!(
            layout(vec![row(1, true), row(2, true)]),
            SectionLayout::Tracks
        );
        assert_eq!(
            layout(vec![row(1, false), row(2, false)]),
            SectionLayout::Cards
        );
        assert_eq!(
            layout(vec![row(1, true), row(2, false)]),
            SectionLayout::Cards
        );
    }

    #[test]
    fn parse_continuation_playlist_options_podcast_and_moods() {
        // Playlist shelf continuation + appendContinuationItemsAction
        let cont_raw: Value = serde_json::from_str(
            r#"{
                "continuationContents": {
                    "musicPlaylistShelfContinuation": {
                        "contents": [{
                            "musicResponsiveListItemRenderer": {
                                "musicItemRendererDisplayPolicy": "MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT",
                                "playlistItemData": { "videoId": "vid_grey", "playlistSetVideoId": "SET_G" },
                                "flexColumns": [
                                    { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Unavailable Track" }] } } }
                                ]
                            }
                        }],
                        "continuations": [{
                            "nextContinuationData": { "continuation": "tok_next_page" }
                        }]
                    }
                }
            }"#,
        )
        .unwrap();
        let cont = parse_continuation(&cont_raw);
        assert_eq!(cont.continuation.as_deref(), Some("tok_next_page"));
        assert_eq!(cont.sections.len(), 1);
        assert_eq!(cont.sections[0].layout, SectionLayout::Tracks);
        assert!(cont.sections[0].items[0].unavailable);

        // Podcast episode (musicMultiRowListItemRenderer) & Mood buttons (musicNavigationButtonRenderer)
        let mixed_raw: Value = serde_json::from_str(
            r#"{
                "header": { "musicHeaderRenderer": { "title": { "runs": [{ "text": "Moods & genres" }] } } },
                "contents": {
                    "singleColumnBrowseResultsRenderer": {
                        "tabs": [{
                            "tabRenderer": {
                                "content": {
                                    "sectionListRenderer": {
                                        "contents": [
                                            {
                                                "gridRenderer": {
                                                    "header": { "gridHeaderRenderer": { "title": { "runs": [{ "text": "Moods" }] } } },
                                                    "items": [
                                                        {
                                                            "musicNavigationButtonRenderer": {
                                                                "buttonText": { "runs": [{ "text": "Chill" }] },
                                                                "solid": { "leftStripeColor": 4286354104 },
                                                                "clickCommand": {
                                                                    "browseEndpoint": {
                                                                        "browseId": "FEmusic_moods_and_genres_category",
                                                                        "params": "p_chill"
                                                                    }
                                                                }
                                                            }
                                                        },
                                                        {
                                                            "musicNavigationButtonRenderer": {
                                                                "buttonText": { "runs": [{ "text": "Focus" }] },
                                                                "clickCommand": {
                                                                    "browseEndpoint": {
                                                                        "browseId": "FEmusic_moods_and_genres_category",
                                                                        "params": "p_focus"
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    ]
                                                }
                                            },
                                            {
                                                "musicShelfRenderer": {
                                                    "title": { "runs": [{ "text": "Episodes" }] },
                                                    "contents": [{
                                                        "musicMultiRowListItemRenderer": {
                                                            "title": {
                                                                "runs": [{
                                                                    "text": "Episode 42",
                                                                    "navigationEndpoint": {
                                                                        "browseEndpoint": { "browseId": "MPED_ep42" }
                                                                    }
                                                                }]
                                                            },
                                                            "subtitle": { "runs": [{ "text": "Jan 10" }] },
                                                            "description": { "runs": [{ "text": "Deep dive into synthesis." }] },
                                                            "onTap": {
                                                                "watchEndpoint": { "videoId": "ep_vid_42" }
                                                            },
                                                            "playbackProgress": {
                                                                "musicPlaybackProgressRenderer": {
                                                                    "durationText": { "runs": [{ "text": " • 45 min" }] }
                                                                }
                                                            }
                                                        }
                                                    }]
                                                }
                                            }
                                        ]
                                    }
                                }
                            }
                        }]
                    }
                }
            }"#,
        )
        .unwrap();
        let mixed = parse_browse_page(&mixed_raw);
        assert_eq!(
            mixed.header.as_ref().map(|h| h.title.as_str()),
            Some("Moods & genres")
        );
        assert_eq!(mixed.sections.len(), 2);
        assert_eq!(mixed.sections[0].layout, SectionLayout::Moods);
        assert_eq!(mixed.sections[0].items[0].colour, Some(0x007c_92b8));
        assert_eq!(mixed.sections[0].items[1].colour, None);
        assert_ne!(
            mixed.sections[0].items[0].key,
            mixed.sections[0].items[1].key
        );

        let ep = &mixed.sections[1].items[0];
        assert_eq!(ep.kind, ItemKind::Episode);
        assert_eq!(ep.video_id.as_deref(), Some("ep_vid_42"));
        assert_eq!(ep.duration.as_deref(), Some("45 min"));
        assert_eq!(ep.browse.as_ref().map(|b| b.id.as_str()), Some("MPED_ep42"));

        // Playlist options
        let opts_raw = json!({
            "contents": [{
                "addToPlaylistRenderer": {
                    "playlists": [
                        {
                            "playlistAddToOptionRenderer": {
                                "playlistId": "PL_ONE",
                                "title": { "runs": [{ "text": "Favorites" }] },
                                "containsSelectedVideos": "ALL",
                                "thumbnail": { "thumbnails": [{ "url": "https://img/p1", "width": 120, "height": 120 }] }
                            }
                        },
                        {
                            "playlistAddToOptionRenderer": {
                                "playlistId": "PL_TWO",
                                "title": { "runs": [{ "text": "Workout" }] },
                                "containsSelectedVideos": "NONE"
                            }
                        }
                    ]
                }
            }]
        });
        let opts = parse_playlist_options(&opts_raw);
        assert_eq!(opts.len(), 2);
        assert_eq!(opts[0].id, "PL_ONE");
        assert!(opts[0].contains);
        assert_eq!(opts[1].id, "PL_TWO");
        assert!(!opts[1].contains);
    }

    #[test]
    fn a_page_of_episodes_is_a_podcast() {
        let page = |rows: Value| {
            let shelf = json!({ "musicShelfRenderer": { "contents": [rows] } });
            let header = json!({ "musicResponsiveHeaderRenderer": {
                "title": { "runs": [{ "text": "The Rest Is History" }] },
                "subtitle": {},
            } });
            let list = |rows| json!({ "sectionListRenderer": { "contents": [rows] } });
            parse_browse_page(&json!({ "contents": { "twoColumnBrowseResultsRenderer": {
                "tabs": [{ "tabRenderer": { "content": list(header) } }],
                "secondaryContents": list(shelf),
            } } }))
        };
        let words = |text: &str| json!({ "runs": [{ "text": text }] });
        let watch = json!({ "watchEndpoint": { "videoId": "ep1" } });
        let episodes = page(json!({ "musicMultiRowListItemRenderer": {
            "title": words("Merlin"),
            "subtitle": words("19 Oct"),
            "description": words("What are the origins\n\nof Merlin?"),
            "onTap": watch,
        } }));
        assert_eq!(episodes.header.unwrap().kind, ItemKind::Podcast);
        let details = &episodes.sections[0].items[0].details;
        let details: Vec<_> = details.iter().map(|link| link.text.as_str()).collect();
        assert_eq!(details, ["19 Oct", "What are the origins of Merlin?"]);
        let songs = page(json!({ "musicResponsiveListItemRenderer": {
            "playlistItemData": { "videoId": "song1" },
            "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": words("Song") } }],
        } }));
        assert_eq!(songs.header.unwrap().kind, ItemKind::Album);
    }

    #[test]
    fn small_sleeves_get_a_large_version_once() {
        let thumb = |url: &str, width, height| Thumbnail {
            url: url.to_owned(),
            width,
            height,
        };
        let mut sleeve = vec![
            thumb("https://a/b=w60-h60-l90-rj", 60, 60),
            thumb("https://a/b=w120-h120-l90-rj", 120, 120),
        ];
        add_large_sleeve(&mut sleeve, 600);
        add_large_sleeve(&mut sleeve, 600);
        assert_eq!(sleeve.len(), 3);
        assert_eq!(
            best_thumbnail(&sleeve, 600),
            Some("https://a/b=w600-h600-l90-rj")
        );

        // Stills of videos come in the sizes they come in
        let mut still = vec![thumb(
            "https://i.ytimg.com/vi/x/sddefault.jpg?a=w1",
            400,
            225,
        )];
        add_large_sleeve(&mut still, 600);
        assert_eq!(still.len(), 1);
    }
}

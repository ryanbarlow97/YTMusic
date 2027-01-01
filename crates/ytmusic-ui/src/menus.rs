//! What is in the menus, as in Electron's `itemMenu`.

use iced::widget::text_input;
use iced::{Element, Point, Size, widget};
use ytmusic_core::{
    Account, BrowseTarget, CollectionDownloadState, DownloadJobStatus, Item, ItemKind, LikeStatus,
    PlaylistOption, Route, SettingsTab, WatchEndpoint, collection_progress, fold_search,
    normalize_playlist_id,
};

use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::Palette;
use crate::widgets::menu::{Beside, Card, MenuEntry, compact, menu, wait};
use crate::widgets::overlays::modal_text_input_style;

pub const PLAYLIST_FIELD_ID: &str = "ytmusic-menu-playlist";
/// From so many playlists on there is a field to find one.
const MANY: usize = 10;

type Entry = MenuEntry<UiMessage>;

#[derive(Debug, Clone, PartialEq)]
pub enum MenuAbout {
    Item(Item),
    /// A song of the queue, and where it is in there.
    Queued {
        place: usize,
        item: Item,
    },
    /// The album or the playlist that is open.
    OpenList(Item),
    /// A song of the downloads, and the collection that is open there.
    Downloaded {
        item: Item,
        collection: Option<String>,
    },
    /// An album or a playlist of the downloads.
    DownloadedList(String),
    Several(Vec<Item>),
    LyricLine(usize),
    Account,
}

impl MenuAbout {
    /// The songs that can go into a playlist.
    pub fn songs(&self) -> Vec<String> {
        let items = match self {
            Self::Item(item) | Self::Queued { item, .. } | Self::Downloaded { item, .. } => {
                std::slice::from_ref(item)
            }
            Self::Several(items) => items,
            Self::OpenList(_) | Self::DownloadedList(_) | Self::LyricLine(_) | Self::Account => &[],
        };
        let ids = items.iter().filter_map(|item| item.video_id.clone());
        ids.collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MenuState {
    pub about: MenuAbout,
    pub anchor: Point,
    /// The row that the keyboard is at, in the playlists if those are open.
    pub selected: Option<usize>,
    pub playlists: Option<MenuPlaylists>,
}

/// The menu to put a song into a playlist.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MenuPlaylists {
    pub filter: String,
    /// None until they are there.
    pub options: Option<Result<Vec<PlaylistOption>, String>>,
}

pub fn menu_layer<'a>(
    state: &'a UiState,
    open: &'a MenuState,
    palette: Palette,
) -> Option<Element<'a, UiMessage>> {
    let entries = entries(state, &open.about);
    if entries.is_empty() {
        return None;
    }
    let beside = open.playlists.as_ref().map(|playlists| {
        let many = matches!(&playlists.options, Some(Ok(options)) if options.len() > MANY);
        let field = many.then(|| {
            let field = text_input("Find a playlist", &playlists.filter)
                .id(widget::Id::new(PLAYLIST_FIELD_ID))
                .on_input(UiMessage::MenuFilterPlaylists)
                .on_submit(UiMessage::MenuPressSelected)
                .size(14.0)
                .padding([6.0, 12.0])
                .width(196.0)
                .style(modal_text_input_style(palette));
            let field = widget::container(field).padding(iced::Padding::ZERO.bottom(6.0));
            (field.into(), 38.0)
        });
        let waiting = playlists.options.is_none();
        let above = if waiting {
            Some((wait("Loading playlists", palette), 34.0))
        } else {
            field
        };
        Beside {
            card: Card {
                entries: playlist_entries(state, open),
                selected: open.selected,
                above,
            },
            on_leave: UiMessage::MenuShowPlaylists(false),
        }
    });
    let card = Card {
        entries,
        selected: open.selected.filter(|_| open.playlists.is_none()),
        above: None,
    };
    let window = Size::new(state.viewport_w, state.viewport_h);
    let on_close = UiMessage::CloseMenu;
    Some(menu(card, beside, open.anchor, window, palette, on_close))
}

/// The rows that the keyboard goes through.
pub fn rows_for_keys(state: &UiState, open: &MenuState) -> Vec<Entry> {
    if open.playlists.is_some() {
        playlist_entries(state, open)
    } else {
        entries(state, &open.about)
    }
}

pub fn entries(state: &UiState, about: &MenuAbout) -> Vec<Entry> {
    match about {
        MenuAbout::Item(item) => of_item(state, item),
        MenuAbout::Queued { place, item } => of_queued(state, *place, item),
        MenuAbout::OpenList(item) => of_open_list(state, item),
        MenuAbout::Downloaded { item, collection } => of_downloaded(item, collection.as_ref()),
        MenuAbout::DownloadedList(id) => of_downloaded_list(state, id),
        MenuAbout::Several(items) => of_several(state, items),
        MenuAbout::LyricLine(line) => of_lyric_line(state, *line),
        MenuAbout::Account => of_account(state),
    }
}

fn playlist_entries(state: &UiState, open: &MenuState) -> Vec<Entry> {
    let video_ids = open.about.songs();
    let Some(playlists) = open.playlists.as_ref().filter(|_| !video_ids.is_empty()) else {
        return Vec::new();
    };
    if !state.account.signed_in {
        let label = "Sign in to use playlists";
        return vec![MenuEntry::new(None, label, UiMessage::OpenSignInModal)];
    }
    let options = match &playlists.options {
        None => return Vec::new(),
        Some(Err(_)) => return vec![MenuEntry::note(None, "Could not load this list")],
        Some(Ok(options)) => options,
    };
    let wanted = fold_search(playlists.filter.trim());
    let listed = options
        .iter()
        .filter(|option| fold_search(&option.title).contains(&wanted));
    let listed = listed.map(|option| {
        // Known of a single song only
        if option.contains && video_ids.len() == 1 {
            return MenuEntry::note(icons::CHECK, &option.title);
        }
        let add = UiMessage::AddToPlaylist {
            playlist_id: option.id.clone(),
            title: option.title.clone(),
            video_ids: video_ids.clone(),
        };
        MenuEntry::new(None, &option.title, add)
    });
    if !wanted.is_empty() {
        let mut found: Vec<Entry> = listed.collect();
        if found.is_empty() {
            found.push(MenuEntry::note(None, "No matching playlists"));
        }
        return found;
    }
    let new = UiMessage::OpenCreatePlaylistModal(video_ids.clone());
    let first = [
        MenuEntry::new(icons::PLUS, "New playlist", new),
        MenuEntry::Divider,
    ];
    compact(first.into_iter().chain(listed))
}

fn of_item(state: &UiState, item: &Item) -> Vec<Entry> {
    let id = item.video_id.as_deref().filter(|id| !id.is_empty());
    let browse = item.browse.as_ref().filter(|browse| !browse.id.is_empty());
    let mut entries = Vec::new();

    if item.play.is_some() || id.is_some() {
        let play = match item.play.clone().filter(|_| id.is_none()) {
            Some(play) => UiMessage::PlayWatchEndpoint(play),
            None => UiMessage::PlayItem {
                item: item.clone(),
                context_items: Vec::new().into(),
                playlist_id: None,
            },
        };
        entries.push(MenuEntry::new(icons::PLAY, "Play", play));
    }
    if let Some(shuffle) = item.shuffle.clone() {
        let shuffle = UiMessage::PlayWatchEndpoint(shuffle);
        entries.push(MenuEntry::new(icons::SHUFFLE, "Shuffle", shuffle));
    }
    if (id.is_some() || item.playlist_id.is_some()) && item.kind != ItemKind::Artist {
        entries.extend(to_queue(item));
    }
    let radio = item.radio.clone().or_else(|| radio_of(id?));
    if let Some(radio) = radio {
        let radio = UiMessage::StartRadio(radio);
        entries.push(MenuEntry::new(icons::BROADCAST, "Start radio", radio));
    }
    entries.push(MenuEntry::Divider);

    if let Some(id) = id {
        entries.extend(of_song(state, item, id));
    } else if let Some(browse) = browse.filter(|_| item.kind.is_collection()) {
        entries.extend(of_download(state, item, &browse.id));
    }
    entries.push(MenuEntry::Divider);

    entries.extend(ways_from(item));
    if let Some(browse) = browse.filter(|_| id.is_none()) {
        let open = UiMessage::OpenBrowse(browse.clone());
        entries.push(MenuEntry::new(icons::ARROW_SQUARE_OUT, "Open", open));
        if item.kind.is_collection() || item.kind == ItemKind::Artist {
            entries.push(pin(state, item, &browse.id));
        }
    }
    if let Some(link) = link_to(item) {
        let copy = UiMessage::CopyLink(link);
        entries.push(MenuEntry::new(icons::LINK_SIMPLE, "Copy link", copy));
    }

    // Only one's own begin with PL, and the liked songs cannot be deleted
    if item.kind == ItemKind::Playlist
        && state.account.signed_in
        && let Some(browse) = browse.filter(|browse| browse.id.starts_with("VLPL"))
        && is_ones_own(state, &browse.id)
    {
        entries.push(MenuEntry::Divider);
        entries.push(delete(normalize_playlist_id(&browse.id), &item.title));
    }
    compact(entries)
}

/// To the artists and the album.
fn ways_from(item: &Item) -> Vec<Entry> {
    let linked: Vec<_> = item
        .artists
        .iter()
        .filter_map(|artist| Some((artist.text.as_str(), artist.browse.clone()?)))
        .collect();
    let only_one = linked.len() == 1;
    let artists = linked.into_iter().map(|(name, target)| {
        let label = if only_one || name.is_empty() {
            "Go to artist".to_owned()
        } else {
            format!("Go to {name}")
        };
        MenuEntry::new(icons::USER, label, UiMessage::OpenBrowse(target))
    });
    let album = item.album.as_ref().and_then(|album| album.browse.clone());
    let album = album.map(|album| {
        let open = UiMessage::OpenBrowse(album);
        MenuEntry::new(icons::DISC, "Go to album", open)
    });
    artists.chain(album).collect()
}

/// The library lists playlists of others too.
fn is_ones_own(state: &UiState, browse_id: &str) -> bool {
    let library = state.sidebar_library.playlists.iter();
    let mut listed = library.filter(|item| {
        let browse = item.browse.as_ref();
        browse.is_some_and(|browse| browse.id == browse_id)
    });
    let own_name = state.account.name.as_deref().unwrap_or_default().trim();
    let by_me = |item: &Item| {
        let by = item.artists.iter().chain(&item.details);
        by.map(|link| link.text.trim()).any(|by| by == own_name)
    };
    listed.any(|item| own_name.is_empty() || item.artists.is_empty() || by_me(item))
}

fn to_queue(item: &Item) -> [Entry; 2] {
    let next = UiMessage::PlayNextItem(item.clone());
    let last = UiMessage::AddToQueueItem(item.clone());
    [
        MenuEntry::new(icons::LIST_PLUS, "Play next", next),
        MenuEntry::new(icons::QUEUE, "Add to queue", last),
    ]
}

fn radio_of(video_id: &str) -> Option<WatchEndpoint> {
    Some(WatchEndpoint {
        video_id: Some(video_id.to_owned()),
        playlist_id: Some(format!("RDAMVM{video_id}")),
        params: Some("wAEB".to_owned()),
        index: None,
    })
}

fn of_song(state: &UiState, item: &Item, id: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    let rated = state.effective_like(id, item.like_status.unwrap_or_default());
    let rate = |wanted: LikeStatus| {
        let next = if rated == wanted {
            LikeStatus::Indifferent
        } else {
            wanted
        };
        UiMessage::ToggleLikeVideo(id.to_owned(), next)
    };
    let label = |is_on, on: &'static str, off: &'static str| if is_on { on } else { off };
    entries.push(MenuEntry::new(
        icons::HEART,
        label(rated == LikeStatus::Like, "Remove like", "Like"),
        rate(LikeStatus::Like),
    ));
    entries.push(MenuEntry::new(
        icons::THUMBS_DOWN,
        label(rated == LikeStatus::Dislike, "Remove dislike", "Dislike"),
        rate(LikeStatus::Dislike),
    ));
    let playlists = UiMessage::MenuShowPlaylists(true);
    entries.push(MenuEntry::new(icons::PLAYLIST, "Add to playlist", playlists).leading_on());

    let job = state.downloads.jobs.iter().find(|job| job.video_id == id);
    let id = || id.to_owned();
    if state.is_track_downloaded(&id()) {
        let reveal = UiMessage::RevealDownload(id());
        let remove = UiMessage::RemoveDownloadedTrack(id());
        entries.extend([
            MenuEntry::new(icons::FOLDER_OPEN, "Reveal downloaded file", reveal),
            MenuEntry::new(icons::TRASH, "Remove download", remove),
        ]);
    } else {
        entries.push(match job {
            None => MenuEntry::new(
                icons::ARROW_CIRCLE_DOWN,
                "Download",
                UiMessage::DownloadTrack(item.clone()),
            ),
            Some(job) if job.status == DownloadJobStatus::Failed => MenuEntry::new(
                icons::ARROW_CLOCKWISE,
                "Retry download",
                UiMessage::RetryDownload(id()),
            ),
            Some(job) => MenuEntry::new(
                icons::X_CIRCLE,
                format!("Cancel download ({}%)", job.progress.min(100)),
                UiMessage::CancelDownloadTrack(id()),
            ),
        });
    }

    if item.library_tokens.is_some() {
        let saved = item.in_library == Some(true);
        let save = UiMessage::ToggleSongInLibrary(item.clone());
        let label = label(saved, "Remove from library", "Save to library");
        entries.push(MenuEntry::new(icons::BOOKMARK_SIMPLE, label, save));
    }
    entries.extend(take_out(state, std::slice::from_ref(item)));
    entries
}

/// Out of the playlist that is open.
fn take_out(state: &UiState, items: &[Item]) -> Option<Entry> {
    let page = state.current_page.as_ref();
    let header = page.and_then(|page| page.header.as_ref());
    header.filter(|header| header.editable)?;
    let songs = items
        .iter()
        .map(|item| item.video_id.clone().zip(item.set_video_id.clone()));
    let remove = UiMessage::RemoveFromCurrentPlaylist(songs.collect::<Option<_>>()?);
    let label = "Remove from this playlist";
    Some(MenuEntry::new(icons::TRASH, label, remove))
}

fn of_several(state: &UiState, items: &[Item]) -> Vec<Entry> {
    let queue = |next| UiMessage::QueueSongs {
        items: items.to_vec(),
        next,
    };
    let download = UiMessage::DownloadSongs(items.to_vec());
    let playlists = UiMessage::MenuShowPlaylists(true);
    let like = UiMessage::LikeSongs(items.to_vec());
    let entries = [
        MenuEntry::note(None, format!("{} tracks", items.len())),
        MenuEntry::Divider,
        MenuEntry::new(icons::LIST_PLUS, "Play next", queue(true)),
        MenuEntry::new(icons::QUEUE, "Add to queue", queue(false)),
        MenuEntry::Divider,
        MenuEntry::new(icons::ARROW_CIRCLE_DOWN, "Download selected", download),
        MenuEntry::new(icons::PLAYLIST, "Add to playlist", playlists).leading_on(),
        MenuEntry::new(icons::HEART, "Like all", like),
        MenuEntry::Divider,
    ];
    compact(entries.into_iter().chain(take_out(state, items)))
}

/// `id` is that of the page of an album or a playlist.
fn of_download(state: &UiState, item: &Item, id: &str) -> Vec<Entry> {
    let progress = collection_progress(&state.downloads, id, &[]);
    let is_there = state.downloads.collections.contains_key(id);
    let download = || UiMessage::DownloadCollection(item.clone());
    let remove = || {
        let remove = UiMessage::RemoveDownloadedCollection(id.to_owned());
        MenuEntry::new(icons::TRASH, "Remove download", remove)
    };
    match progress.state {
        CollectionDownloadState::Downloading => vec![MenuEntry::new(
            icons::X_CIRCLE,
            format!("Cancel download ({}%)", progress.percent.min(100)),
            UiMessage::CancelDownloadCollection(id.to_owned()),
        )],
        CollectionDownloadState::Done => vec![remove()],
        CollectionDownloadState::Partial if is_there => vec![
            MenuEntry::new(icons::ARROW_CIRCLE_DOWN, "Finish download", download()),
            remove(),
        ],
        _ => {
            let kind = match item.kind {
                ItemKind::Album => "album",
                ItemKind::Podcast => "podcast",
                _ => "playlist",
            };
            let label = format!("Download {kind}");
            vec![MenuEntry::new(icons::ARROW_CIRCLE_DOWN, label, download())]
        }
    }
}

fn pin(state: &UiState, item: &Item, browse_id: &str) -> Entry {
    let label = if state.is_pinned(browse_id) {
        "Unpin from sidebar"
    } else {
        "Pin to sidebar"
    };
    let pin = UiMessage::TogglePinItem(item.clone());
    MenuEntry::new(icons::PUSH_PIN, label, pin)
}

fn delete(playlist_id: &str, title: &str) -> Entry {
    let delete = UiMessage::RequestDeletePlaylist {
        playlist_id: playlist_id.to_owned(),
        title: title.to_owned(),
    };
    MenuEntry::new(icons::TRASH, "Delete playlist", delete).danger()
}

fn of_queued(state: &UiState, place: usize, item: &Item) -> Vec<Entry> {
    let mut entries = of_item(state, item);
    let next = state.player.current_index.map_or(0, |current| current + 1);
    entries.push(MenuEntry::Divider);
    if place > next {
        let up = UiMessage::QueueMoveItem {
            from: place,
            to: next,
        };
        entries.push(MenuEntry::new(icons::CARET_UP, "Move to top of queue", up));
    }
    let remove = UiMessage::QueueRemoveIndex(place);
    entries.push(MenuEntry::new(icons::X, "Remove from queue", remove));
    entries
}

fn of_open_list(state: &UiState, item: &Item) -> Vec<Entry> {
    let mut entries = Vec::new();
    entries.extend(to_queue(item));
    if let Some(radio) = item.radio.clone() {
        let radio = UiMessage::StartRadio(radio);
        entries.push(MenuEntry::new(icons::BROADCAST, "Start radio", radio));
    }
    if let Some(link) = link_to(item) {
        let copy = UiMessage::CopyLink(link);
        entries.push(MenuEntry::new(icons::LINK_SIMPLE, "Copy link", copy));
    }
    if let Some(browse) = item.browse.as_ref() {
        entries.push(pin(state, item, &browse.id));
        entries.extend(of_download(state, item, &browse.id));
    }
    let page = state.current_page.as_ref();
    let header = page.and_then(|page| page.header.as_ref());
    if let Some(header) = header.filter(|header| header.editable)
        && header.kind == ItemKind::Playlist
        && let Some(id) = header.playlist_id.as_deref().filter(|id| !id.is_empty())
    {
        let edit = UiMessage::OpenRenamePlaylistModal {
            playlist_id: id.to_owned(),
            title: header.title.clone(),
            description: header.description.clone().unwrap_or_default(),
        };
        entries.extend([
            MenuEntry::Divider,
            MenuEntry::new(icons::PENCIL_SIMPLE, "Edit details", edit),
            delete(id, &header.title),
        ]);
    }
    compact(entries)
}

/// As in Electron, with the ways to other pages and playlists that all songs have here.
fn of_downloaded(item: &Item, collection: Option<&String>) -> Vec<Entry> {
    let Some(id) = item.video_id.clone() else {
        return Vec::new();
    };
    let play = UiMessage::PlayDownloadedTrack {
        video_id: id.clone(),
        collection_id: collection.cloned(),
    };
    let playlists = UiMessage::MenuShowPlaylists(true);
    let reveal = UiMessage::RevealDownload(id.clone());
    let remove = UiMessage::RemoveDownloadedTrack(id);
    let mut entries = vec![MenuEntry::new(icons::PLAY, "Play", play)];
    entries.extend(to_queue(item));
    entries.push(MenuEntry::Divider);
    entries.push(MenuEntry::new(icons::PLAYLIST, "Add to playlist", playlists).leading_on());
    entries.extend(ways_from(item));
    entries.extend([
        MenuEntry::Divider,
        MenuEntry::new(icons::FOLDER_OPEN, "Reveal file in folder", reveal),
        MenuEntry::new(icons::TRASH, "Remove download", remove).danger(),
    ]);
    entries
}

fn of_downloaded_list(state: &UiState, id: &str) -> Vec<Entry> {
    let Some(list) = state.downloads.collections.get(id) else {
        return Vec::new();
    };
    let shuffle = UiMessage::PlayDownloadedCollection {
        collection_id: Some(id.to_owned()),
        shuffle: true,
    };
    let open = UiMessage::OpenBrowse(BrowseTarget {
        id: id.to_owned(),
        params: None,
        kind: Some(list.kind),
    });
    let remove = UiMessage::RemoveDownloadedCollection(id.to_owned());
    vec![
        MenuEntry::new(icons::PLAY, "Play", state.play_downloaded(list)),
        MenuEntry::new(icons::SHUFFLE, "Shuffle", shuffle),
        MenuEntry::Divider,
        MenuEntry::new(icons::ARROW_SQUARE_OUT, "Open online page", open),
        MenuEntry::new(icons::TRASH, "Remove download", remove).danger(),
    ]
}

fn of_account(state: &UiState) -> Vec<Entry> {
    let own = if state.account.signed_in {
        let history = UiMessage::Navigate(Route::History);
        let mut own = accounts(state);
        own.extend([
            MenuEntry::new(None, "Listening history", history),
            MenuEntry::new(None, "Sign out", UiMessage::SignOut),
        ]);
        own
    } else {
        vec![MenuEntry::new(None, "Sign in", UiMessage::OpenSignInModal)]
    };
    let settings = UiMessage::Navigate(Route::Settings {
        tab: SettingsTab::General,
    });
    let site = if state.has_site_window {
        "Open the YouTube Music page"
    } else {
        "Open YouTube Music in the browser"
    };
    let general = [
        MenuEntry::Divider,
        MenuEntry::new(None, "Settings", settings),
        MenuEntry::new(None, "Command palette", UiMessage::OpenCommandPalette).hint("Ctrl P"),
        MenuEntry::new(None, "Keyboard shortcuts", UiMessage::ToggleShortcutSheet).hint("?"),
        MenuEntry::new(None, site, UiMessage::OpenSite),
    ];
    own.into_iter().chain(general).collect()
}

/// The accounts to switch between, if there are several.
fn accounts(state: &UiState) -> Vec<Entry> {
    let all = &state.accounts;
    if all.len() < 2 {
        return Vec::new();
    }
    let entry = |account: &Account| {
        let is_same_name = |other: &&Account| other.name == account.name;
        let name = match &account.handle {
            Some(handle) if all.iter().filter(is_same_name).count() > 1 => {
                format!("{} ({handle})", account.name)
            }
            _ => account.name.clone(),
        };
        let is_now = account.identity == state.config.identity;
        let switch = UiMessage::SwitchAccount(account.identity.clone());
        MenuEntry::new(is_now.then_some(icons::CHECK), name, switch)
    };
    let all = all.iter().map(entry);
    all.chain([MenuEntry::Divider]).collect()
}

fn of_lyric_line(state: &UiState, place: usize) -> Vec<Entry> {
    let lyrics = state.lyrics.lyrics.as_ref();
    let Some(line) = lyrics.and_then(|lyrics| lyrics.lines.get(place)) else {
        return Vec::new();
    };
    if line.text.trim().is_empty() {
        return Vec::new();
    }
    let mut entries = Vec::new();
    if lyrics.is_some_and(|lyrics| lyrics.borrowed) {
        let heard = UiMessage::LyricsLineUpAt(place);
        entries.push(MenuEntry::new(icons::EAR, "I hear this line now", heard));
    }
    entries.extend([
        MenuEntry::new(
            icons::MINUS,
            "Shift lyrics earlier (−0.25 s)",
            UiMessage::LyricsShift(-0.25),
        ),
        MenuEntry::new(
            icons::PLUS,
            "Shift lyrics later (+0.25 s)",
            UiMessage::LyricsShift(0.25),
        ),
    ]);
    if state.lyrics.shift() != 0.0 {
        let reset = UiMessage::LyricsResetOffset;
        entries.push(MenuEntry::new(None, "Reset lyric timing", reset));
    }
    entries.extend([
        MenuEntry::Divider,
        MenuEntry::new(
            icons::QUOTES,
            "Make a card from this line",
            UiMessage::MakeCard(Some(place)),
        ),
        MenuEntry::new(
            icons::COPY_SIMPLE,
            "Copy this line",
            UiMessage::CopyLyricLine(line.text.clone()),
        ),
    ]);
    entries
}

fn link_to(item: &Item) -> Option<String> {
    let id = |id: &Option<String>| id.clone().filter(|id| !id.is_empty());
    let path = if let Some(id) = id(&item.video_id) {
        format!("watch?v={id}")
    } else {
        let browse = item.browse.as_ref().map(|browse| browse.id.as_str());
        let list = id(&item.playlist_id);
        match (item.kind, browse) {
            (ItemKind::Artist, Some(id)) => format!("channel/{id}"),
            (ItemKind::Album, Some(id)) => format!("browse/{id}"),
            (_, browse) => {
                let list = list.or_else(|| Some(normalize_playlist_id(browse?).to_owned()))?;
                format!("playlist?list={list}")
            }
        }
    };
    Some(format!("https://music.youtube.com/{path}"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ytmusic_core::{DownloadJob, DownloadedCollection, Link};

    pub(crate) fn item(kind: ItemKind) -> Item {
        let link = |text: &str, id: &str| Link {
            text: text.to_owned(),
            browse: Some(BrowseTarget {
                id: id.to_owned(),
                params: None,
                kind: None,
            }),
        };
        let is_song = kind == ItemKind::Song;
        let browse_id = if kind == ItemKind::Album {
            "MPREb_1"
        } else {
            "VLPL1"
        };
        Item {
            key: "key".to_owned(),
            kind,
            title: "Title".to_owned(),
            artists: vec![link("One", "UC1"), link("Two", "UC2")],
            album: is_song.then(|| link("Album", "MPREb_2")),
            video_id: is_song.then(|| "song".to_owned()),
            playlist_id: (!is_song).then(|| "PL1".to_owned()),
            play: (!is_song).then(|| radio_of("song").unwrap()),
            shuffle: (!is_song).then(|| radio_of("song").unwrap()),
            browse: (!is_song).then(|| link("", browse_id).browse.unwrap()),
            ..Item::default()
        }
    }

    fn labels(entries: &[Entry]) -> Vec<&str> {
        let label = |entry: &'_ Entry| entry.row().map_or("-", |_| "");
        let _ = label;
        entries
            .iter()
            .map(|entry| entry.row().map_or("-", |row| row.label.as_str()))
            .collect()
    }

    #[test]
    fn songs_and_albums_have_the_menus_of_electron() {
        let mut state = UiState::default();
        let song = item(ItemKind::Song);
        let about = MenuAbout::Item(song.clone());
        assert_eq!(
            labels(&entries(&state, &about)),
            [
                "Play",
                "Play next",
                "Add to queue",
                "Start radio",
                "-",
                "Like",
                "Dislike",
                "Add to playlist",
                "Download",
                "-",
                "Go to One",
                "Go to Two",
                "Go to album",
                "Copy link",
            ]
        );
        state.downloads.jobs.push(DownloadJob {
            video_id: "song".to_owned(),
            title: String::new(),
            artist: String::new(),
            thumb_url: None,
            collection_id: None,
            owners: Vec::new(),
            status: DownloadJobStatus::Downloading,
            progress: 40,
            speed: None,
            error: None,
        });
        let listed = entries(&state, &about);
        assert!(labels(&listed).contains(&"Cancel download (40%)"));

        let album = MenuAbout::Item(item(ItemKind::Album));
        assert_eq!(
            labels(&entries(&state, &album)),
            [
                "Play",
                "Shuffle",
                "Play next",
                "Add to queue",
                "-",
                "Download album",
                "-",
                "Go to One",
                "Go to Two",
                "Open",
                "Pin to sidebar",
                "Copy link",
            ]
        );
    }

    #[test]
    fn downloads_have_menus_of_their_own() {
        let mut state = UiState::default();
        let song = MenuAbout::Downloaded {
            item: item(ItemKind::Song),
            collection: None,
        };
        assert_eq!(
            labels(&entries(&state, &song)),
            [
                "Play",
                "Play next",
                "Add to queue",
                "-",
                "Add to playlist",
                "Go to One",
                "Go to Two",
                "Go to album",
                "-",
                "Reveal file in folder",
                "Remove download",
            ]
        );
        let list = MenuAbout::DownloadedList("MPREb_1".to_owned());
        assert!(entries(&state, &list).is_empty());
        let kept = DownloadedCollection {
            id: "MPREb_1".to_owned(),
            playlist_id: None,
            kind: ItemKind::Album,
            title: "Title".to_owned(),
            subtitle: String::new(),
            cover: None,
            track_ids: Vec::new(),
            added_at_ms: 0,
            updated_at_ms: 0,
        };
        state.downloads.collections.insert(kept.id.clone(), kept);
        let listed = entries(&state, &list);
        assert_eq!(
            labels(&listed),
            [
                "Play",
                "Shuffle",
                "-",
                "Open online page",
                "Remove download"
            ]
        );
        assert!(listed[4].row().unwrap().is_danger);
    }

    #[test]
    fn only_ones_own_playlists_can_be_deleted() {
        let mut state = UiState::default();
        state.account.signed_in = true;
        state.account.name = Some("Me".to_owned());
        let mut mine = item(ItemKind::Playlist);
        let can_delete = |state: &UiState, item: &Item| {
            let listed = entries(state, &MenuAbout::Item(item.clone()));
            labels(&listed).contains(&"Delete playlist")
        };
        assert!(!can_delete(&state, &mine));
        state.sidebar_library.playlists = vec![mine.clone()];
        assert!(!can_delete(&state, &mine));
        mine.artists[0].text = "Me".to_owned();
        state.sidebar_library.playlists = vec![mine.clone()];
        assert!(can_delete(&state, &mine));
    }

    #[test]
    fn links_lead_to_what_was_clicked() {
        let to = |kind| link_to(&item(kind)).unwrap();
        assert_eq!(to(ItemKind::Song), "https://music.youtube.com/watch?v=song");
        assert_eq!(
            to(ItemKind::Album),
            "https://music.youtube.com/browse/MPREb_1"
        );
        assert_eq!(
            to(ItemKind::Playlist),
            "https://music.youtube.com/playlist?list=PL1"
        );
    }

    #[test]
    fn playlists_can_be_found_and_not_chosen_twice() {
        let mut state = UiState::default();
        let option = |title: &str, contains| PlaylistOption {
            id: title.to_owned(),
            title: title.to_owned(),
            thumbs: Vec::new(),
            contains,
        };
        let mut open = MenuState {
            about: MenuAbout::Item(item(ItemKind::Song)),
            anchor: Point::ORIGIN,
            selected: None,
            playlists: Some(MenuPlaylists {
                filter: String::new(),
                options: Some(Ok(vec![option("Café", true), option("Gym", false)])),
            }),
        };
        let listed = playlist_entries(&state, &open);
        assert_eq!(labels(&listed), ["Sign in to use playlists"]);
        state.account.signed_in = true;
        let listed = playlist_entries(&state, &open);
        assert_eq!(labels(&listed), ["New playlist", "-", "Café", "Gym"]);
        assert!(listed[2].row().unwrap().on_press.is_none());
        open.playlists.as_mut().unwrap().filter = "cafe".to_owned();
        assert_eq!(labels(&playlist_entries(&state, &open)), ["Café"]);
        open.playlists.as_mut().unwrap().filter = "x".to_owned();
        let listed = playlist_entries(&state, &open);
        assert_eq!(labels(&listed), ["No matching playlists"]);
    }
}

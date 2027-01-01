//! Opening pages, getting them before they are asked for, and the pictures and colours they come with.

use super::*;
use ytmusic_core::{add_large_sleeve, kind_of_browse, light_source, sized_picture};
use ytmusic_ui::image_cache::Light;
use ytmusic_ui::views::downloads::resolve_collection_cover_key;
use ytmusic_ui::views::stage::large_cover;

/// As long as in Electron, a page is as good as new.
const FRESH: Duration = Duration::from_secs(10 * 60);
const PAGES_KEPT: usize = 32;
/// The covers that are on screen when a page opens, about.
const COVERS_AHEAD: usize = 12;

/// A page of the history.
#[derive(Debug, Clone)]
pub(super) struct Visit {
    pub(super) route: Route,
    /// Tells apart where the same page was scrolled to at different times.
    pub(super) id: u64,
}

#[derive(Debug)]
struct Kept {
    page: Page,
    since: Instant,
}

/// The pages that were shown lately, and those on their way.
#[derive(Debug, Default)]
pub(super) struct Pages {
    kept: HashMap<String, Kept>,
    loading: HashSet<String>,
    /// Those that may not come from the disk either.
    changed: HashSet<String>,
}

impl Pages {
    fn keep(&mut self, key: String, page: Page, since: Instant) {
        self.kept.insert(key, Kept { page, since });
        if self.kept.len() > PAGES_KEPT
            && let Some(oldest) = self.kept.iter().min_by_key(|(_, kept)| kept.since)
        {
            let oldest = oldest.0.clone();
            self.kept.remove(&oldest);
        }
    }

    /// The page, and whether it is worth loading again.
    fn get(&self, key: &str) -> Option<(&Page, bool)> {
        let kept = self.kept.get(key)?;
        Some((&kept.page, kept.since.elapsed() >= FRESH))
    }

    pub(super) fn find(&self, is_it: impl Fn(&Page) -> bool) -> Option<&Page> {
        self.kept
            .values()
            .map(|kept| &kept.page)
            .find(|page| is_it(page))
    }

    /// What is known of a playlist is not true any more.
    pub(super) fn playlist_changed(&mut self, playlist_id: &str) {
        let id = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let target = BrowseTarget {
            id: format!("VL{id}"),
            params: None,
            kind: None,
        };
        self.forget(&Route::Browse { target });
    }

    /// The next time it comes from YouTube.
    pub(super) fn forget(&mut self, route: &Route) {
        if let Some(key) = services::route_cache_key(route) {
            self.kept.remove(&key);
            self.changed.insert(key);
        }
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Colours that slide from one to the next.
#[derive(Debug, Clone, Copy)]
pub(super) struct Tint {
    from: Seed,
    shown: Seed,
    to: Seed,
    along: f32,
}

impl Default for Tint {
    fn default() -> Self {
        Self::at(Seed::DEFAULT)
    }
}

impl Tint {
    const SECONDS: f32 = 0.45;

    const fn at(seed: Seed) -> Self {
        Self {
            from: seed,
            shown: seed,
            to: seed,
            along: 1.0,
        }
    }

    fn slide_to(&mut self, seed: Seed) {
        if seed != self.to {
            self.from = self.shown;
            self.to = seed;
            self.along = 0.0;
        }
    }

    pub(super) fn is_sliding(&self) -> bool {
        self.along < 1.0
    }

    fn step(&mut self, seconds: f32) {
        self.along = (self.along + seconds / Self::SECONDS).min(1.0);
        let ease = 1.0 - (1.0 - self.along).powi(3);
        self.shown = if self.is_sliding() {
            Seed::lerp(self.from, self.to, ease)
        } else {
            self.to
        };
    }
}

/// The picture on top of a page, large, from whatever sizes of it are known.
fn hero_picture(thumbs: &[Thumbnail]) -> Option<String> {
    const LARGE: u32 = 400;
    let best = best_thumbnail(thumbs, LARGE)?;
    let is_large = thumbs
        .iter()
        .any(|thumb| thumb.url == best && thumb.width.max(thumb.height) >= LARGE);
    Some(if is_large {
        best.to_owned()
    } else {
        sized_picture(best, 544)
    })
}

/// Whether a page is about one album, playlist, podcast or artist and takes its colours from that.
fn has_own_colours(route: &Route) -> bool {
    let Route::Browse { target } = route else {
        return matches!(
            route,
            Route::Downloads {
                collection_id: Some(_)
            }
        );
    };
    matches!(
        kind_of_browse(&target.id),
        ItemKind::Album | ItemKind::Playlist | ItemKind::Podcast | ItemKind::Artist
    )
}

/// What a page may take its light from. The most colourful one is taken, as in Electron.
fn light_sources(route: &Route, page: &Page) -> Vec<String> {
    let of_header = page.header.as_ref().and_then(|h| light_source(&h.thumbs));
    if !lights_window(route) {
        Vec::new()
    } else if matches!(route, Route::Browse { .. }) && of_header.is_some() {
        of_header.into_iter().collect()
    } else {
        page.sections
            .iter()
            .find(|section| section.items.first().is_some_and(|i| !i.thumbs.is_empty()))
            .into_iter()
            .flat_map(|section| section.items.iter().take(6))
            .filter_map(|item| light_source(&item.thumbs))
            .collect()
    }
}

/// Whether the window is as bright as this page while nothing plays, or dark if the page has no covers.
fn lights_window(route: &Route) -> bool {
    matches!(
        route,
        Route::Browse { .. }
            | Route::Home
            | Route::Explore
            | Route::NewReleases
            | Route::Charts
            | Route::Moods
            | Route::History
    )
}

/// The pictures that show when a page opens, in the sizes that the views ask for.
fn first_pictures(page: &Page) -> Vec<String> {
    let mut urls = Vec::new();
    let mut add = |thumbs: &[Thumbnail], size: u32| {
        urls.extend(best_thumbnail(thumbs, size).map(str::to_owned));
    };
    let kind = page.header.as_ref().map(|header| header.kind);
    if let Some(header) = page.header.as_ref() {
        let size = if header.kind == ItemKind::Artist {
            1200
        } else {
            400
        };
        add(&header.thumbs, size);
        add(&header.by_thumbs, 64);
    }
    let covers = page.sections.iter().flat_map(|section| {
        let size = match section.layout {
            // The songs of an album have no covers of their own
            SectionLayout::Tracks if kind == Some(ItemKind::Album) => None,
            SectionLayout::Tracks => Some(120),
            SectionLayout::Feature => Some(400),
            SectionLayout::Cards | SectionLayout::Grid | SectionLayout::Moods => Some(200),
            SectionLayout::Message => None,
        };
        size.into_iter()
            .flat_map(|size| section.items.iter().map(move |item| (item, size)))
    });
    for (item, size) in covers.take(COVERS_AHEAD) {
        add(&item.thumbs, size);
    }
    urls
}

pub(super) fn is_home_id(id: &str) -> bool {
    id == "FEmusic_home"
}

/// Whether both are the same page with something else chosen on it, which is no step to go back from.
fn is_same_place(one: &Route, other: &Route) -> bool {
    match (one, other) {
        (Route::Library { .. }, Route::Library { .. })
        | (Route::Settings { .. }, Route::Settings { .. }) => true,
        (one, other) => one.is_home() && other.is_home(),
    }
}

impl YtMusicApp {
    // -----------------------------------------------------------------------
    // Navigation
    // -----------------------------------------------------------------------

    pub(super) fn navigate_to(&mut self, route: Route, push_history: bool) -> Task<AppMessage> {
        let left = self.leave_page();
        if !route.is_home() {
            self.ui.kept_chips.clear();
        }
        if push_history && left.route != route && !is_same_place(&left.route, &route) {
            self.history_back.push(left);
            if self.history_back.len() > MAX_HISTORY_LEN {
                self.history_back.remove(0);
            }
            self.history_fwd.clear();
        }
        self.last_visit += 1;
        let id = self.last_visit;
        self.show(Visit { route, id }, false)
    }

    /// Pressing the one that is on turns it off.
    pub(super) fn pick_home_chip(&mut self, target: BrowseTarget) -> Task<AppMessage> {
        let of_page = self.ui.current_page.as_ref().map(|page| &page.chips);
        let mut chips = of_page.unwrap_or(&self.ui.kept_chips).clone();
        let mut is_on = false;
        for chip in &mut chips {
            chip.selected = chip.browse == target && !chip.selected;
            is_on |= chip.selected;
        }
        self.ui.kept_chips = chips;
        let route = if is_on {
            Route::Browse { target }
        } else {
            Route::Home
        };
        self.navigate_to(route, true)
    }

    pub(super) fn go_back(&mut self) -> Task<AppMessage> {
        let Some(visit) = self.history_back.pop() else {
            return Task::none();
        };
        let left = self.leave_page();
        self.history_fwd.push(left);
        self.show(visit, true)
    }

    pub(super) fn go_forward(&mut self) -> Task<AppMessage> {
        let Some(visit) = self.history_fwd.pop() else {
            return Task::none();
        };
        let left = self.leave_page();
        self.history_back.push(left);
        self.show(visit, true)
    }

    /// Keeps the page as it is, with all that was loaded into it, for when someone comes back.
    fn leave_page(&mut self) -> Visit {
        if !self.ui.page_loading
            && let Some(key) = services::route_cache_key(&self.ui.route)
            && let Some(kept) = self.pages.kept.get_mut(&key)
            && let Some(page) = self.ui.current_page.as_ref()
        {
            kept.page = page.clone();
        }
        Visit {
            route: self.ui.route.clone(),
            id: self.ui.places.page,
        }
    }

    pub(super) fn start_at_the_top(&mut self) {
        self.last_visit += 1;
        self.ui.places.page = self.last_visit;
    }

    fn show(&mut self, visit: Visit, again: bool) -> Task<AppMessage> {
        let Visit { route, id } = visit;
        self.ui.can_go_back = !self.history_back.is_empty();
        self.ui.can_go_forward = !self.history_fwd.is_empty();
        self.ui.places.page = id;
        let history = self.history_back.iter().chain(&self.history_fwd);
        let known: HashSet<u64> = history.map(|visit| visit.id).chain([id]).collect();
        self.ui.places.keep(|id| known.contains(&id));

        // Before the page that it was opened from is gone
        let thumbs = self.known_thumbs(&route);

        self.ui.route = route.clone();
        self.ui.collection.filter.clear();
        self.ui.collection.filtering = false;
        self.ui.collection.sort = TrackSort::Default;
        self.ui.collection.dir = SortDir::Asc;
        self.ui.collection.loading_more = false;
        self.ui.collection.about_open = false;
        self.ui.collection.is_away = false;
        self.ui.selection.forget();
        self.ui.menu = None;
        self.ui.search.focused = false;
        self.ui.page_error = None;
        self.ui.page_cover = None;

        if let Route::Search { ref query, .. } = route {
            self.ui.search.input = query.clone();
        } else {
            self.ui.search.input.clear();
        }
        self.ui.search.suggestions.clear();

        if matches!(
            route,
            Route::Listening | Route::Downloads { .. } | Route::Settings { .. }
        ) {
            // They are made of what is on this computer
            self.ui.current_page = None;
        }
        match &route {
            Route::Listening => {
                self.ui.page_loading = false;
                let mut tasks = Vec::new();
                let light = self.listening_light();
                self.light_new_page(light, &mut tasks);
                tasks.push(self.load_listening_stats());
                batch_tasks(tasks)
            }
            Route::Downloads { collection_id } => {
                self.ui.page_loading = false;
                self.populate_local_download_covers();
                let id = collection_id.as_deref();
                let open = id.and_then(|id| self.ui.downloads.collections.get(id));
                let sleeve = open.and_then(|open| resolve_collection_cover_key(open, &self.ui));
                let folder = Path::new(&self.ui.downloads.directory);
                let sleeve = sleeve.map(|file| folder.join(file).to_string_lossy().into_owned());
                let mut tasks = Vec::new();
                self.light_new_page(sleeve.into_iter().collect(), &mut tasks);
                batch_tasks(tasks)
            }
            Route::Settings { .. } => {
                self.ui.page_loading = false;
                let mut tasks = Vec::new();
                self.light_new_page(Vec::new(), &mut tasks);
                self.sync_integration_health_from_lock();
                batch_tasks(tasks)
            }
            _ => self.open_page(route, &thumbs, again),
        }
    }

    // -----------------------------------------------------------------------
    // Pages
    // -----------------------------------------------------------------------

    /// Shows the page if it is there, or what is known about it until it is.
    fn open_page(&mut self, route: Route, thumbs: &[Thumbnail], again: bool) -> Task<AppMessage> {
        self.page_gen = self.page_gen.wrapping_add(1).max(1);
        let mut tasks = Vec::new();
        if let Some((page, stale)) = self.page_at_hand(&route, again) {
            self.light_new_page(light_sources(&route, &page), &mut tasks);
            if self.page_lights.is_empty() && lights_window(&route) {
                self.light_room();
            }
            tasks.push(self.show_page(page, &route));
            if stale && !again {
                tasks.push(self.load_page(route, true));
            }
            return batch_tasks(tasks);
        }

        self.ui.current_page = None;
        self.ui.page_loading = true;
        self.ui.page_waited = 0.0;
        self.light_new_page(light_source(thumbs).into_iter().collect(), &mut tasks);
        self.ui.page_cover = self.load_hero(thumbs, &mut tasks);
        tasks.push(self.load_page(route, false));
        batch_tasks(tasks)
    }

    pub(super) fn refresh_current_route(&mut self, force_refresh: bool) -> Task<AppMessage> {
        match &self.ui.route {
            Route::Listening => self.load_listening_stats(),
            Route::Downloads { .. } => {
                self.ui.downloads = self.services.downloads.snapshot();
                self.populate_local_download_covers();
                Task::none()
            }
            Route::Settings { .. } => {
                self.sync_integration_health_from_lock();
                Task::none()
            }
            route if force_refresh => {
                let route = route.clone();
                self.page_gen = self.page_gen.wrapping_add(1).max(1);
                self.ui.page_error = None;
                self.ui.page_loading = true;
                self.load_page(route, true)
            }
            route => self.open_page(route.clone(), &[], false),
        }
    }

    /// A page that can be shown at once, and whether it should be loaded again behind the scenes.
    fn page_at_hand(&mut self, route: &Route, any_age: bool) -> Option<(Page, bool)> {
        let key = services::route_cache_key(route)?;
        // Only the button to save it changes on the page of an album
        let is_album = matches!(route, Route::Browse { target } if target.id.starts_with("MPRE"));
        if let Some((page, stale)) = self.pages.get(&key)
            && (!stale || any_age || is_album)
        {
            return Some((page.clone(), stale));
        }
        if self.pages.changed.contains(&key) {
            return None;
        }

        let (page, saved_at) = self.services.storage.get_cached_page(&key).ok()??;
        let age = chrono::Utc::now().timestamp_millis() - saved_at;
        let stale = age >= 3 * 60 * 1000;
        if stale && !is_album && !self.services.client.is_offline() {
            return None;
        }
        let since = if stale {
            Instant::now().checked_sub(FRESH)?
        } else {
            Instant::now()
        };
        self.pages.keep(key, page.clone(), since);
        Some((page, stale))
    }

    /// Unless it is on its way already.
    fn load_page(&mut self, route: Route, force_refresh: bool) -> Task<AppMessage> {
        let mut force_refresh = force_refresh;
        if let Some(key) = services::route_cache_key(&route) {
            force_refresh |= self.pages.changed.remove(&key);
            if !self.pages.loading.insert(key) && !force_refresh {
                return Task::none();
            }
        }
        let generation = self.page_gen;
        let client = self.services.client.clone();
        let storage = self.services.storage.clone();
        self.of_account(Task::perform(
            services::fetch_page_for_route(client, storage, route.clone(), force_refresh),
            move |result| AppMessage::PageLoaded {
                generation,
                route,
                result,
            },
        ))
    }

    /// Gets a page and its pictures while the pointer rests on what opens it.
    pub(super) fn get_ahead(&mut self, route: Route) -> Task<AppMessage> {
        let needs_account = matches!(route, Route::Library { .. } | Route::History);
        if self.ui.config.downloads.offline_mode
            || self.verify_dir.is_some()
            || route == self.ui.route
            || services::route_cache_key(&route).is_none()
            || (needs_account && !self.ui.account.signed_in)
        {
            return Task::none();
        }
        if let Some((page, _)) = self.page_at_hand(&route, false) {
            return self.load_pictures_ahead(&route, &page);
        }
        let mut tasks = Vec::new();
        let thumbs = self.known_thumbs(&route);
        if let Some(light) = light_source(&thumbs) {
            self.want_light(&light, &mut tasks);
        }
        self.load_hero(&thumbs, &mut tasks);
        tasks.push(self.load_page(route, false));
        batch_tasks(tasks)
    }

    fn load_pictures_ahead(&mut self, route: &Route, page: &Page) -> Task<AppMessage> {
        let mut tasks = Vec::new();
        for light in light_sources(route, page) {
            self.want_light(&light, &mut tasks);
        }
        for url in first_pictures(page) {
            self.enqueue_image_fetch(url, &mut tasks);
        }
        batch_tasks(tasks)
    }

    pub(super) fn handle_page_loaded(
        &mut self,
        generation: u64,
        route: Route,
        result: Result<Page, String>,
    ) -> Task<AppMessage> {
        if let Some(key) = services::route_cache_key(&route) {
            self.pages.loading.remove(&key);
            if let Ok(page) = &result {
                self.pages.keep(key, page.clone(), Instant::now());
            }
        }
        // It may have been loaded ahead, and been opened since
        let is_here = self.ui.route == route;
        let is_wanted = is_here && (self.ui.page_loading || generation == self.page_gen);
        match result {
            Ok(page) if is_wanted => {
                if self.ui.current_page.as_ref() == Some(&page) {
                    self.ui.page_loading = false;
                    return Task::none();
                }
                let mut tasks = Vec::new();
                self.light_page(light_sources(&route, &page), &mut tasks);
                tasks.push(self.show_page(page, &route));
                batch_tasks(tasks)
            }
            Ok(page) if !is_here => self.load_pictures_ahead(&route, &page),
            Err(err) if is_wanted && self.ui.page_loading => {
                self.ui.page_loading = false;
                self.ui.page_error = Some(err);
                self.look_for_youtube()
            }
            _ => Task::none(),
        }
    }

    /// Gets the songs of a playlist again if it is open.
    pub(super) fn renew_playlist(&self, id: &str) -> Task<AppMessage> {
        let route = self.ui.route.clone();
        let is_open = matches!(&route, Route::Browse { target }
            if normalize_playlist_id(&target.id) == normalize_playlist_id(id));
        let Some(page) = self.ui.current_page.as_ref().filter(|_| is_open) else {
            return Task::none();
        };
        let had_all = page.more_tracks().is_none();
        let client = self.services.client.clone();
        let storage = self.services.storage.clone();
        let fresh = services::fetch_page_for_route(client.clone(), storage, route.clone(), true);
        self.of_account(Task::perform(
            async move {
                let fresh = fresh.await?;
                if !had_all {
                    return Ok(fresh);
                }
                let (fresh, error) = services::fetch_whole_list(client, fresh).await;
                error.map_or(Ok(fresh), Err)
            },
            move |result| AppMessage::PlaylistRenewed {
                route: route.clone(),
                result,
            },
        ))
    }

    pub(super) fn playlist_renewed(
        &mut self,
        route: Route,
        result: Result<Page, String>,
    ) -> Task<AppMessage> {
        if self.ui.route != route {
            return Task::none();
        }
        let fresh = match result {
            Ok(fresh) => fresh,
            Err(error) => {
                tracing::warn!("The open playlist could not be renewed: {error}");
                return Task::none();
            }
        };
        let Some(mut page) = self.ui.current_page.take() else {
            return Task::none();
        };
        page.renew(fresh);
        let mut tasks = Vec::new();
        self.light_page(light_sources(&route, &page), &mut tasks);
        tasks.push(self.show_page(page, &route));
        batch_tasks(tasks)
    }

    fn show_page(&mut self, page: Page, route: &Route) -> Task<AppMessage> {
        self.ui.page_loading = false;
        self.ui.page_error = None;
        let mut tasks = Vec::new();
        for url in first_pictures(&page) {
            self.enqueue_image_fetch(url, &mut tasks);
        }
        // Keep the library in the sidebar synced whenever its tabs load.
        let tab = match route {
            Route::Library { tab } => match tab {
                ytmusic_core::LibraryTab::Playlists => Some(SidebarLibraryTab::Playlists),
                ytmusic_core::LibraryTab::Albums => Some(SidebarLibraryTab::Albums),
                ytmusic_core::LibraryTab::Artists => Some(SidebarLibraryTab::Artists),
                _ => None,
            },
            _ => None,
        };
        if let Some(tab) = tab.filter(|_| page.more().is_none()) {
            self.apply_sidebar_library_page(tab, &page, &mut tasks);
        }
        if let Route::Browse { target } = route
            && let Some(header) = page.header.as_ref()
        {
            self.renew_pin(&target.id, header);
        }
        self.ui.current_page = Some(page);
        batch_tasks(tasks)
    }

    /// Covers of playlists change, and their old addresses stop working.
    fn renew_pin(&mut self, id: &str, header: &ytmusic_core::Header) {
        let Some(thumb) = best_thumbnail(&header.thumbs, 120) else {
            return;
        };
        let pin = self.ui.pins.iter_mut().find(|pin| pin.browse.id == id);
        if let Some(pin) = pin.filter(|pin| pin.thumb.as_deref() != Some(thumb)) {
            pin.thumb = Some(thumb.to_owned());
            let _ = self.services.storage.add_pin(pin);
        }
    }

    /// The pictures of what a link leads to, as far as they are known from anywhere.
    fn known_thumbs(&self, route: &Route) -> Vec<Thumbnail> {
        let Route::Browse { target } = route else {
            return Vec::new();
        };
        let leads_there = |browse: &Option<BrowseTarget>| {
            browse.as_ref().is_some_and(|other| other.id == target.id)
        };
        let of_album = |album: &Option<Link>| {
            album
                .as_ref()
                .is_some_and(|album| leads_there(&album.browse))
        };
        let one = |url: &str| {
            vec![Thumbnail {
                url: url.to_owned(),
                width: 0,
                height: 0,
            }]
        };

        let library = &self.ui.sidebar_library;
        let suggested = self.ui.search.suggestions.iter();
        let mut items = [&self.ui.current_page, &self.ui.related_page]
            .into_iter()
            .flatten()
            .flat_map(|page| page.sections.iter().flat_map(|section| &section.items))
            .chain(&library.playlists)
            .chain(&library.albums)
            .chain(&library.artists)
            .chain(suggested.filter_map(|suggestion| suggestion.item.as_ref()))
            .filter(|item| !item.thumbs.is_empty());
        if let Some(item) = items.find(|item| leads_there(&item.browse) || of_album(&item.album)) {
            return item.thumbs.clone();
        }
        if let Some(track) = self.ui.player.track.as_ref()
            && of_album(&track.album)
        {
            return track.thumbnails.clone();
        }
        let summary = &self.ui.listening.summary;
        let ranked = summary.top_albums.iter().chain(&summary.top_artists);
        let ranked = ranked.filter(|item| leads_there(&item.browse));
        let pinned = self.ui.pins.iter().filter(|pin| pin.browse.id == target.id);
        let downloaded = self.ui.downloads.collections.get(&target.id);
        ranked
            .filter_map(|item| item.thumb.as_deref())
            .chain(pinned.filter_map(|pin| pin.thumb.as_deref()))
            .chain(downloaded.and_then(|collection| collection.cover.as_deref()))
            .find(|url| !url.is_empty())
            .map(one)
            .unwrap_or_default()
    }

    // -----------------------------------------------------------------------
    // Pictures
    // -----------------------------------------------------------------------

    fn load_hero(
        &mut self,
        thumbs: &[Thumbnail],
        tasks: &mut Vec<Task<AppMessage>>,
    ) -> Option<String> {
        let url = hero_picture(thumbs)?;
        self.enqueue_image_fetch(url.clone(), tasks);
        Some(url)
    }

    /// Loads a picture and gets it ready to be drawn, unless that was done.
    pub(super) fn enqueue_image_fetch(&mut self, url: String, tasks: &mut Vec<Task<AppMessage>>) {
        let url = url.trim().to_owned();
        if url.is_empty() || self.ui.images.has_or_pending(&url) {
            return;
        }
        if self.ui.images.has(&url) {
            return tasks.push(self.make_ready(url));
        }
        let is_remote = url.starts_with("http://") || url.starts_with("https://");
        if is_remote && self.ui.config.downloads.offline_mode {
            self.ui.images.mark_failed(url, true);
            return;
        }
        self.ui.images.mark_pending(url.clone());
        let http = self.services.http.clone();
        tasks.push(Task::perform(
            services::fetch_picture(http, url.clone()),
            move |bytes| AppMessage::ImageFetched { url, bytes },
        ));
    }

    /// Puts a picture on the graphics card, where it stays as long as there is room.
    fn make_ready(&mut self, url: String) -> Task<AppMessage> {
        let Some(handle) = self.ui.images.peek(&url).cloned() else {
            return Task::none();
        };
        self.ui.images.mark_pending(url.clone());
        // Without a window there is no answer, and the list is empty
        iced_image::allocate(handle)
            .collect()
            .map(move |mut answers| AppMessage::PictureReady {
                url: url.clone(),
                ready: answers.pop(),
            })
    }

    pub(super) fn handle_image_fetched(
        &mut self,
        url: String,
        bytes: Result<Vec<u8>, services::NoPicture>,
    ) -> Task<AppMessage> {
        match bytes {
            Ok(bytes) => {
                let handle = iced_image::Handle::from_bytes(bytes);
                self.ui.images.insert(url.clone(), handle);
                self.make_ready(url)
            }
            Err(reason) => {
                let gone = reason == services::NoPicture::Gone;
                self.ui.images.mark_failed(url, gone);
                Task::none()
            }
        }
    }

    pub(super) fn handle_picture_ready(
        &mut self,
        url: String,
        ready: Option<Result<iced_image::Allocation, iced_image::Error>>,
    ) {
        if let Some(Err(error)) = ready {
            tracing::warn!("cannot draw {url}: {error}");
            self.ui.images.mark_failed(url, true);
            return;
        }
        self.ui.images.set_ready(&url, ready.and_then(Result::ok));

        // The player, the lyric card and the stage show the same cover in other sizes
        if let Some(track) = self.ui.player.track.as_ref()
            && (track.local_cover_path.as_deref() == Some(url.as_str())
                || track.thumbnails.iter().any(|thumb| thumb.url == url))
        {
            for thumb in &track.thumbnails {
                self.ui.images.alias(&url, &thumb.url);
            }
        }
    }

    pub(super) fn picture_bytes(&self, url: &str) -> Option<Vec<u8>> {
        match self.ui.images.peek(url)? {
            iced_image::Handle::Bytes(_, bytes) => Some(bytes.to_vec()),
            iced_image::Handle::Path(_, path) => std::fs::read(path).ok(),
            iced_image::Handle::Rgba { .. } => None,
        }
    }

    // -----------------------------------------------------------------------
    // Light and colours
    // -----------------------------------------------------------------------

    fn want_light(&mut self, url: &str, tasks: &mut Vec<Task<AppMessage>>) {
        let is_remote = url.starts_with("http://") || url.starts_with("https://");
        let known = match self.ui.images.peek(url) {
            Some(iced_image::Handle::Bytes(_, bytes)) => Some(bytes.to_vec()),
            _ => None,
        };
        if self.ui.images.has_ambient(url)
            || (known.is_none() && is_remote && self.ui.config.downloads.offline_mode)
            || !self.lights_on_their_way.insert(url.to_owned())
        {
            return;
        }
        let http = self.services.http.clone();
        let url = url.to_owned();
        tasks.push(Task::perform(
            services::fetch_light(http, url.clone(), known),
            move |light| AppMessage::LightReady { url, light },
        ));
    }

    pub(super) fn handle_light_ready(&mut self, url: String, light: Option<Arc<Light>>) {
        self.lights_on_their_way.remove(&url);
        if let Some(light) = light {
            self.ui.images.insert_light(url.clone(), &light);
        } else {
            self.page_lights.retain(|other| *other != url);
            self.ui.page_awaits_light &= !self.page_lights.is_empty();
        }
        if self.track_light.as_deref() == Some(url.as_str()) {
            self.light_from_track();
        }
        if self.spotlight.as_deref() == Some(url.as_str()) {
            self.light_from(url);
        } else if !self.is_page_lit {
            self.shine(false);
        }
    }

    pub(super) fn listening_light(&self) -> Vec<String> {
        let top = self.ui.listening.summary.top_tracks.first();
        let thumb = top.and_then(|track| track.thumb.as_deref());
        thumb
            .map(|url| sized_picture(url, 120))
            .into_iter()
            .collect()
    }

    /// A page that opens is in its own light from the start if that is known, and else in that of the
    /// window until it is.
    fn light_new_page(&mut self, sources: Vec<String>, tasks: &mut Vec<Task<AppMessage>>) {
        self.page_lights = sources;
        self.is_page_lit = false;
        self.ui.page_awaits_light = !self.page_lights.is_empty();
        self.spotlight = None;
        self.ui.page_seed = Seed::DEFAULT;
        for url in self.page_lights.clone() {
            self.want_light(&url, tasks);
        }
        if !self.shine(true) {
            self.ui.page_ambient_url = None;
            self.tint(true);
        }
    }

    /// The pointer came upon a sleeve that lights the page.
    pub(super) fn handle_light_page(&mut self, url: String) -> Task<AppMessage> {
        let mut tasks = Vec::new();
        if self.spotlight.as_ref() != Some(&url) && self.ui.config.appearance.colour_from_artwork {
            self.want_light(&url, &mut tasks);
            self.spotlight = Some(url.clone());
            self.light_from(url);
        }
        batch_tasks(tasks)
    }

    fn light_from(&mut self, sleeve: String) {
        if self.ui.images.has_ambient(&sleeve) {
            self.ui.page_ambient_url = Some(sleeve);
            self.light_room();
        }
    }

    /// The page that is there turned out to have another light.
    pub(super) fn light_page(&mut self, sources: Vec<String>, tasks: &mut Vec<Task<AppMessage>>) {
        if sources.is_empty() && lights_window(&self.ui.route) {
            self.ui.page_ambient_url = None;
            self.light_room();
        }
        if self.page_lights == sources {
            return;
        }
        self.page_lights = sources;
        self.is_page_lit = false;
        self.ui.page_awaits_light = !self.page_lights.is_empty();
        for url in self.page_lights.clone() {
            self.want_light(&url, tasks);
        }
        self.shine(false);
    }

    /// Lights the page once all that may do it are known.
    fn shine(&mut self, at_once: bool) -> bool {
        let images = &self.ui.images;
        let known = |url: &String| images.seed(url).filter(|_| images.has_ambient(url));
        let Some(seeds) = self
            .page_lights
            .iter()
            .map(|url| Some((url, known(url)?)))
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        // The first of those that are alike
        let brightest = seeds
            .into_iter()
            .rev()
            .max_by(|(_, a), (_, b)| a.ground.c.total_cmp(&b.ground.c));
        let Some((url, seed)) = brightest else {
            return false;
        };
        let url = url.clone();
        self.is_page_lit = true;
        self.ui.page_awaits_light = false;
        self.ui.page_seed = if has_own_colours(&self.ui.route) {
            seed
        } else {
            Seed::DEFAULT
        };
        if self.spotlight.is_none() {
            self.ui.page_ambient_url = Some(url);
        }
        self.light_room();
        self.tint(at_once);
        true
    }

    /// Whatever is playing lights the window, or else the page does.
    fn light_room(&mut self) {
        let light = match &self.track_light {
            Some(url) => {
                if !self.ui.images.has_ambient(url) {
                    return;
                }
                Some(url.clone())
            }
            None => self.ui.page_ambient_url.clone(),
        };
        if self.ui.current_ambient_url != light {
            self.ui.prev_room_ambient_url =
                std::mem::replace(&mut self.ui.current_ambient_url, light);
            let is_first = self.ui.prev_room_ambient_url.is_none();
            self.ui.room_ambient_blend = if is_first { 1.0 } else { 0.0 };
        }
    }

    /// The sleeve as large as the full screen player shows it.
    pub(super) fn enqueue_large_cover(&mut self, tasks: &mut Vec<Task<AppMessage>>) {
        if let Some(url) = self.ui.player.track.as_ref().and_then(large_cover) {
            self.enqueue_image_fetch(url, tasks);
        }
    }

    pub(super) fn enqueue_track_cover_and_queue_images(
        &mut self,
        tasks: &mut Vec<Task<AppMessage>>,
    ) {
        if let Some(track) = &mut self.ui.player.track {
            add_large_sleeve(&mut track.thumbnails, 600);
        }
        if self.ui.stage.open {
            self.enqueue_large_cover(tasks);
        }
        if let Some(track) = self.ui.player.track.clone() {
            let local = track.local_cover_path.filter(|path| !path.is_empty());
            if let Some(url) = best_thumbnail(&track.thumbnails, 600) {
                self.enqueue_image_fetch(url.to_owned(), tasks);
            }
            if let Some(path) = &local {
                self.enqueue_image_fetch(path.clone(), tasks);
            }
            let light = local.or_else(|| light_source(&track.thumbnails));
            if self.track_light != light {
                self.track_light = light;
                if let Some(url) = self.track_light.clone() {
                    self.want_light(&url, tasks);
                    self.light_from_track();
                }
            }
        }

        let queue_urls: Vec<String> = self
            .ui
            .player
            .queue
            .iter()
            .take(40)
            .filter_map(|q| {
                q.track
                    .local_cover_path
                    .clone()
                    .or_else(|| best_thumbnail(&q.track.thumbnails, 120).map(str::to_owned))
            })
            .collect();
        for url in queue_urls {
            self.enqueue_image_fetch(url, tasks);
        }
    }

    fn light_from_track(&mut self) {
        let Some(url) = self.track_light.clone() else {
            return;
        };
        if !self.ui.images.has_ambient(&url) {
            return;
        }
        self.light_room();
        self.apply_track_flow_grid(&url);
        if let Some(seed) = self.ui.images.seed(&url) {
            self.apply_track_seed(seed);
        }
    }

    pub(super) fn rebuild_palette(&mut self) {
        self.tint(false);
    }

    /// The window takes the colours of the song, and the page those of its own sleeve if it has any.
    fn tint(&mut self, page_at_once: bool) {
        let song = self.ui.track_seed;
        let page = self.ui.page_seed;
        self.shell_tint.slide_to(song);
        if self.verify_dir.is_some() {
            self.shell_tint = Tint::at(song);
        }
        if page == Seed::DEFAULT {
            if page_at_once || self.verify_dir.is_some() {
                self.page_tint = self.shell_tint;
            } else {
                self.page_tint.slide_to(song);
            }
        } else if page_at_once || self.verify_dir.is_some() {
            self.page_tint = Tint::at(page);
        } else {
            self.page_tint.slide_to(page);
        }
        self.paint();
    }

    pub(super) fn step_tints(&mut self, seconds: f32) {
        if self.shell_tint.is_sliding() || self.page_tint.is_sliding() {
            self.shell_tint.step(seconds);
            self.page_tint.step(seconds);
            self.paint();
        }
    }

    fn paint(&mut self) {
        let appearance = &self.ui.config.appearance;
        let palette = |seed| {
            Palette::from_scheme(
                seed,
                appearance.scheme,
                self.ui.system_dark,
                appearance.colour_from_artwork,
            )
        };
        let (shell, page) = (
            palette(self.shell_tint.shown),
            palette(self.page_tint.shown),
        );
        self.ui.shell_palette = shell;
        self.ui.palette = page;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thumb(url: &str, side: u32) -> Thumbnail {
        Thumbnail {
            url: url.to_owned(),
            width: side,
            height: side,
        }
    }

    #[test]
    fn hero_is_large_even_if_only_small_sizes_are_known() {
        let small = [thumb("https://g/a=w60-h60-l90-rj", 60)];
        assert_eq!(
            hero_picture(&small).unwrap(),
            "https://g/a=w544-h544-l90-rj"
        );
        let both = [
            thumb("https://g/a=w226-h226", 226),
            thumb("https://g/a=w500-h500", 500),
        ];
        assert_eq!(hero_picture(&both).unwrap(), "https://g/a=w500-h500");
        assert_eq!(hero_picture(&[thumb("/b.jpg", 0)]).unwrap(), "/b.jpg");
        assert!(hero_picture(&[]).is_none());
    }

    fn page(name: &str) -> Page {
        Page {
            header: None,
            chips: Vec::new(),
            sections: Vec::new(),
            continuation: Some(name.to_owned()),
        }
    }

    #[test]
    fn oldest_page_makes_room() {
        let mut pages = Pages::default();
        let start = Instant::now();
        for n in 0..=PAGES_KEPT {
            let since = start + Duration::from_millis(n as u64);
            pages.keep(format!("{n}"), page("a"), since);
        }
        assert_eq!(pages.kept.len(), PAGES_KEPT);
        assert!(pages.get("0").is_none() && pages.get("1").is_some());
    }

    #[test]
    fn changed_playlist_is_loaded_again() {
        for id in ["PL1", "VLPL1"] {
            let mut pages = Pages::default();
            pages.keep("browse:VLPL1:".to_owned(), page("a"), Instant::now());
            assert!(matches!(pages.get("browse:VLPL1:"), Some((_, false))));
            pages.playlist_changed(id);
            assert!(pages.get("browse:VLPL1:").is_none());
            assert!(pages.changed.contains("browse:VLPL1:"));
        }
    }

    #[test]
    fn tint_slides_and_stops() {
        let blue = Seed::plain(250.0, 0.1);
        let mut tint = Tint::default();
        assert!(!tint.is_sliding());
        tint.slide_to(blue);
        tint.step(Tint::SECONDS / 2.0);
        assert!(tint.is_sliding() && tint.shown != blue && tint.shown != Seed::DEFAULT);
        tint.step(Tint::SECONDS);
        assert!(!tint.is_sliding() && tint.shown == blue);
    }
}

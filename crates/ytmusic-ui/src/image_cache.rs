use iced::widget::image;
use std::collections::{HashMap, HashSet};

/// In-memory artwork handle cache passed read-only into Iced `view()` functions.
/// Supports both remote HTTPS URLs (resolved via async fetch tasks) and local file paths.
#[derive(Debug, Default, Clone)]
pub struct ImageCache {
    handles: HashMap<String, image::Handle>,
    failed: HashSet<String>,
    in_flight: HashSet<String>,
}

impl ImageCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, url: &str) -> Option<&image::Handle> {
        self.handles.get(url)
    }

    pub fn has_or_pending(&self, url: &str) -> bool {
        self.handles.contains_key(url) || self.in_flight.contains(url) || self.failed.contains(url)
    }

    pub fn mark_pending(&mut self, url: String) {
        self.in_flight.insert(url);
    }

    pub fn insert(&mut self, url: String, handle: image::Handle) {
        self.in_flight.remove(&url);
        self.failed.remove(&url);
        // Cap memory footprint cleanly (~600 thumbnails max)
        if self.handles.len() >= 600
            && let Some(evict_key) = self.handles.keys().next().cloned()
        {
            self.handles.remove(&evict_key);
        }
        self.handles.insert(url, handle);
    }

    pub fn mark_failed(&mut self, url: String) {
        self.in_flight.remove(&url);
        self.failed.insert(url);
    }

    pub fn clear_failures(&mut self) {
        self.failed.clear();
    }

    /// Insert a local filesystem cover art path directly (instant, zero HTTP).
    pub fn insert_local_path(&mut self, key: String, path: &std::path::Path) {
        if path.exists() {
            self.insert(key, image::Handle::from_path(path));
        }
    }
}

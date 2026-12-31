use iced::time::{Duration, Instant};
use iced::widget::image;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::theme::{Seed, seed_from_rgba};
use ytmusic_core::picture_base;

/// Width of pre-blurred ambient backdrop textures (`128x80`, matching Electron's
/// `256x160` 16:10 aspect ratio at half linear scale for <1ms pure-Rust blur).
pub const AMBIENT_WIDTH: u32 = 128;

/// Height of pre-blurred ambient backdrop textures.
pub const AMBIENT_HEIGHT: u32 = 80;

const AMBIENT_COVER_ZOOM: f32 = 1.24;
const AMBIENT_SATURATION: f32 = 1.75;
const AMBIENT_BLUR_RADIUS: usize = 5;
const AMBIENT_BLUR_PASSES: usize = 3;
const MAX_AMBIENT_ENTRIES: usize = 64;

/// Someone who has waited this long for a picture sees it fade in.
const WAITED: Duration = Duration::from_millis(60);

/// Room for the pictures of many pages, as they were downloaded.
const MOST_BYTES: usize = 128 << 20;
/// And for those that can be drawn at once, on the graphics card.
const MOST_READY: usize = 256 << 20;
/// When a picture that could not be loaded is worth another try.
const TRY_AGAIN: Duration = Duration::from_secs(60);

const ROOM_DARK_DIM: f32 = 0.66;
const ROOM_LIGHT_DIM: f32 = 1.0;
const PAGE_FADE_DARK_DIM: f32 = 0.62;
const PAGE_FADE_LIGHT_DIM: f32 = 1.0;

/// Fallback `8x8` flow grid color matching Electron `flow.ts`'s initial `#0a0909` texture.
const EMPTY_FLOW_CELL: [f32; 4] = [10.0 / 255.0, 9.0 / 255.0, 9.0 / 255.0, 1.0];

/// Cached pre-blurred ambient backdrop textures and `8x8` sleeve color grid for a single cover URL.
#[derive(Debug, Clone)]
struct AmbientEntry {
    room_dark: image::Handle,
    room_light: image::Handle,
    page_fade_dark: image::Handle,
    page_fade_light: image::Handle,
    flow_grid: [[f32; 4]; 64],
}

impl AmbientEntry {
    /// All 4 blurred variants and the `8x8` grid from raw RGBA8 pixels, with a single shared blur.
    fn of_rgba(rgba: &[u8], w: u32, h: u32) -> Option<Self> {
        let blurred = render_blurred_ambient_buf(rgba, w, h, 1.0)?;
        let variant = |dim, fade| {
            let (w, h) = (AMBIENT_WIDTH as usize, AMBIENT_HEIGHT as usize);
            let pixels = pack_ambient_rgba(&blurred, w, h, dim, fade);
            image::Handle::from_rgba(AMBIENT_WIDTH, AMBIENT_HEIGHT, pixels)
        };
        Some(Self {
            room_dark: variant(ROOM_DARK_DIM, false),
            room_light: variant(ROOM_LIGHT_DIM, false),
            page_fade_dark: variant(PAGE_FADE_DARK_DIM, true),
            page_fade_light: variant(PAGE_FADE_LIGHT_DIM, true),
            flow_grid: extract_flow_grid_from_buf(&blurred),
        })
    }
}

/// What a sleeve gives off: the colours for what is near it, and its blurred picture.
#[derive(Debug, Clone)]
pub struct Light {
    seed: Seed,
    ambient: AmbientEntry,
}

impl Light {
    /// Takes a few milliseconds.
    pub fn of(picture: &[u8]) -> Option<Self> {
        let picture = ::image::load_from_memory(picture).ok()?.to_rgba8();
        let (width, height) = picture.dimensions();
        Some(Self {
            seed: seed_from_rgba(&picture, width, height),
            ambient: AmbientEntry::of_rgba(&picture, width, height)?,
        })
    }
}

#[derive(Debug, Clone)]
struct Picture {
    handle: image::Handle,
    /// Keeps it on the graphics card. Iced lets go of what the last frame did not show, and then draws
    /// nothing for a few frames when it is back.
    ready: Option<image::Allocation>,
    /// When it came, if someone was waiting for it.
    came: Option<Instant>,
    /// The higher, the later it was last shown.
    shown: Cell<u64>,
}

impl Picture {
    fn bytes(&self) -> usize {
        match &self.handle {
            image::Handle::Path(..) => 0,
            image::Handle::Bytes(_, bytes) => bytes.len(),
            image::Handle::Rgba { pixels, .. } => pixels.len(),
        }
    }

    fn ready_bytes(&self) -> usize {
        self.ready.as_ref().map_or(0, |ready| {
            let size = ready.size();
            size.width as usize * size.height as usize * 4
        })
    }
}

/// In-memory artwork handle cache passed read-only into Iced `view()` functions.
/// Supports both remote HTTPS URLs (resolved via async fetch tasks) and local file paths,
/// plus an LRU cache of pre-blurred `Ambient` room/page washes and `8x8` `FlowShader` grids.
#[derive(Debug, Default, Clone)]
pub struct ImageCache {
    pictures: HashMap<String, Picture>,
    looks: Cell<u64>,
    /// Where the looks of the last frame began and ended.
    frame: Cell<(u64, u64)>,
    /// Whether what was looked at since then belongs to it as well.
    grown: Cell<bool>,
    /// When to try again, or never for one that is gone.
    failed: HashMap<String, Option<Instant>>,
    in_flight: HashSet<String>,
    /// What a view asked for and did not get, or not ready, and at which look.
    missing: RefCell<HashMap<String, u64>>,
    /// Since when a view is waiting for what is on its way.
    awaited: RefCell<HashMap<String, Instant>>,
    ambient: HashMap<String, (AmbientEntry, Cell<u64>)>,
    seeds: HashMap<String, Seed>,
}

impl ImageCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// The picture to show. One that is not there gets loaded, see [`Self::wanted`].
    pub fn get(&self, url: &str) -> Option<&image::Handle> {
        let look = self.look();
        let picture = self.pictures.get(url);
        if picture.is_none_or(|picture| picture.ready.is_none())
            && !url.is_empty()
            && !self.in_flight.contains(url)
        {
            let mut missing = self.missing.borrow_mut();
            if !missing.contains_key(url) {
                missing.insert(url.to_owned(), look);
            }
        }
        let picture = picture?;
        picture.shown.set(look);
        Some(&picture.handle)
    }

    /// The picture once it can be drawn at once, and when it came if someone was waiting for it.
    pub fn get_ready(&self, url: &str) -> Option<(image::Handle, Option<Instant>)> {
        let handle = self.get(url)?.clone();
        let picture = self.pictures.get(url)?;
        picture.ready.as_ref()?;
        Some((handle, picture.came))
    }

    /// The largest other version of a picture that can be shown right now.
    pub fn stand_in(&self, url: &str) -> Option<image::Handle> {
        let of = picture_base(url);
        self.pictures
            .iter()
            .filter(|(other, picture)| {
                picture.ready.is_some() && *other != url && picture_base(other) == of
            })
            .max_by_key(|(_, picture)| picture.ready_bytes())
            .map(|(_, picture)| picture.handle.clone())
    }

    /// Whether it could not be loaded, for now or for good.
    pub fn has_failed(&self, url: &str) -> bool {
        self.failed.contains_key(url)
    }

    /// The picture if it is there, without asking for it.
    pub fn peek(&self, url: &str) -> Option<&image::Handle> {
        self.pictures.get(url).map(|picture| &picture.handle)
    }

    pub fn has(&self, url: &str) -> bool {
        self.pictures.contains_key(url)
    }

    /// Whether it can be drawn in the next frame.
    pub fn is_ready(&self, url: &str) -> bool {
        self.pictures
            .get(url)
            .is_some_and(|picture| picture.ready.is_some())
    }

    fn look(&self) -> u64 {
        self.looks.set(self.looks.get() + 1);
        self.looks.get()
    }

    /// Notes that some more of the page has been built, while the rest of it is still on screen.
    pub fn more_of_the_page(&self) {
        self.grown.set(true);
    }

    /// What the views asked for in vain and can be loaded now, the first first, and when there will be
    /// more of it. To be called once for each frame.
    pub fn wanted(&self, now: Instant) -> (Vec<String>, Option<Instant>) {
        let (start, end) = self.frame.get();
        let grown = self.grown.take();
        if self.looks.get() != end {
            self.frame
                .set((if grown { start } else { end }, self.looks.get()));
        }

        let mut later: Option<Instant> = None;
        let mut urls = Vec::new();
        self.missing.borrow_mut().retain(|url, look| {
            if self.is_ready(url) || self.in_flight.contains(url) {
                return false;
            }
            match self.failed.get(url) {
                Some(None) => false,
                Some(Some(again)) if *again > now => {
                    later = Some(later.map_or(*again, |other| other.min(*again)));
                    true
                }
                _ => {
                    urls.push((*look, url.clone()));
                    false
                }
            }
        });
        urls.sort_unstable();
        let urls: Vec<String> = urls.into_iter().map(|(_, url)| url).collect();
        let mut awaited = self.awaited.borrow_mut();
        for url in &urls {
            awaited.entry(url.clone()).or_insert(now);
        }
        (urls, later)
    }

    /// Whether there is nothing to do for `url` at the moment.
    pub fn has_or_pending(&self, url: &str) -> bool {
        self.is_ready(url)
            || self.in_flight.contains(url)
            || self
                .failed
                .get(url)
                .is_some_and(|again| again.is_none_or(|again| again > Instant::now()))
    }

    /// Notes that `url` is being loaded or made ready, until it is inserted or has failed.
    pub fn mark_pending(&mut self, url: String) {
        self.in_flight.insert(url);
    }

    pub fn insert(&mut self, url: String, handle: image::Handle) {
        self.in_flight.remove(&url);
        self.failed.remove(&url);
        let picture = Picture {
            handle,
            ready: None,
            came: None,
            shown: Cell::new(self.look()),
        };
        self.pictures.insert(url, picture);
        self.make_room(MOST_BYTES, MOST_READY);
    }

    /// With what keeps a picture on the graphics card, see [`iced::widget::image::allocate`], or nothing
    /// if there was no window to draw it.
    pub fn set_ready(&mut self, url: &str, ready: Option<image::Allocation>) {
        self.in_flight.remove(url);
        let awaited = self.awaited.get_mut().remove(url);
        let Some(picture) = self.pictures.get_mut(url) else {
            return;
        };
        let Some(ready) = ready.filter(|ready| ready.handle().id() == picture.handle.id()) else {
            return;
        };
        let now = Instant::now();
        picture.ready = Some(ready);
        picture.came = awaited
            .filter(|since| now.duration_since(*since) > WAITED)
            .map(|_| now);
        self.make_room(MOST_BYTES, MOST_READY);
    }

    /// Shows the picture of `from` for `to` as well, unless that has its own.
    pub fn alias(&mut self, from: &str, to: &str) {
        if !to.is_empty()
            && !self.has(to)
            && let Some(picture) = self.pictures.get(from).cloned()
        {
            self.pictures.insert(to.to_owned(), picture);
        }
    }

    /// Drops what was not shown for the longest time, but never what the page needs at the moment.
    fn make_room(&mut self, most_bytes: usize, most_ready: usize) {
        let mut bytes: usize = self.pictures.values().map(Picture::bytes).sum();
        let mut ready: usize = self.pictures.values().map(Picture::ready_bytes).sum();
        if bytes <= most_bytes && ready <= most_ready {
            return;
        }
        let (frame, _) = self.frame.get();
        let mut oldest: Vec<(u64, String)> = self
            .pictures
            .iter()
            .map(|(url, picture)| (picture.shown.get(), url.clone()))
            .filter(|(shown, _)| *shown <= frame)
            .collect();
        oldest.sort_unstable();
        // Some more than needed, so this is not done again for every picture that comes in
        let (bytes_goal, ready_goal) = (most_bytes / 10 * 9, most_ready / 10 * 9);
        for (_, url) in oldest {
            if bytes <= bytes_goal && ready <= ready_goal {
                break;
            }
            let Some(picture) = self.pictures.get_mut(&url) else {
                continue;
            };
            ready -= picture.ready_bytes();
            picture.ready = None;
            if bytes > bytes_goal {
                bytes -= picture.bytes();
                self.pictures.remove(&url);
            }
        }
    }

    /// For a new window, which has nothing on the graphics card yet.
    pub fn forget_ready(&mut self) {
        for picture in self.pictures.values_mut() {
            picture.ready = None;
        }
    }

    /// Notes that `url` could not be loaded, and whether it ever can be.
    pub fn mark_failed(&mut self, url: String, gone: bool) {
        self.in_flight.remove(&url);
        self.pictures.remove(&url);
        let again = (!gone).then(|| Instant::now() + TRY_AGAIN);
        self.failed.insert(url, again);
    }

    pub fn clear_failures(&mut self) {
        self.failed.clear();
    }

    /// Insert a local filesystem cover art path directly (instant, zero HTTP).
    pub fn insert_local_path(&mut self, key: String, path: &Path) {
        let handle = image::Handle::from_path(path);
        if self.peek(&key).map(image::Handle::id) != Some(handle.id()) && path.exists() {
            self.insert(key, handle);
        }
    }

    /// Returns `true` if blurred ambient textures and flow grid are already cached for `url`.
    pub fn has_ambient(&self, url: &str) -> bool {
        self.ambient.contains_key(url)
    }

    /// Inserts the regular image handle from encoded image bytes AND generates/caches
    /// its blurred room/page ambient handles and `8x8` flow grid in a single decode pass.
    pub fn insert_with_ambient(&mut self, url: String, bytes: &[u8]) {
        self.insert(url.clone(), image::Handle::from_bytes(bytes.to_vec()));
        self.insert_ambient_from_bytes(&url, bytes);
    }

    /// Inserts the regular image handle from raw RGBA pixels AND generates/caches
    /// its blurred room/page ambient handles and `8x8` flow grid.
    pub fn insert_rgba_with_ambient(&mut self, url: String, rgba: Vec<u8>, w: u32, h: u32) {
        self.insert_ambient_from_rgba(&url, &rgba, w, h);
        self.insert(url, image::Handle::from_rgba(w, h, rgba));
    }

    /// Decodes encoded image bytes (PNG/JPEG/WebP) once and generates + caches
    /// `ambient_dark`, `ambient_light`, `ambient_fade_dark`, `ambient_fade_light`,
    /// and the `8x8` `FlowShader` color grid under `url`.
    pub fn insert_ambient_from_bytes(&mut self, url: &str, bytes: &[u8]) {
        if !url.is_empty()
            && let Some(light) = Light::of(bytes)
        {
            self.insert_light(url.to_owned(), &light);
        }
    }

    /// Generates and caches the blurred ambient variants and the `8x8` grid from raw RGBA8 pixels.
    pub fn insert_ambient_from_rgba(&mut self, url: &str, rgba: &[u8], w: u32, h: u32) {
        if !url.is_empty()
            && let Some(ambient) = AmbientEntry::of_rgba(rgba, w, h)
        {
            self.store_ambient_entry(url.to_owned(), ambient);
        }
    }

    pub fn insert_light(&mut self, url: String, light: &Light) {
        self.seeds.insert(url.clone(), light.seed);
        self.store_ambient_entry(url, light.ambient.clone());
    }

    /// The colours of a sleeve whose light is known.
    pub fn seed(&self, url: &str) -> Option<Seed> {
        self.seeds.get(url).copied()
    }

    /// Aliases an existing cached ambient entry from `from_url` onto `to_url` at zero CPU cost
    /// (e.g., sharing the active track's blurred backdrop across all thumbnail URL sizes).
    pub fn alias_ambient(&mut self, from_url: &str, to_url: &str) {
        if from_url.is_empty() || to_url.is_empty() || from_url == to_url {
            return;
        }
        if let Some((entry, _)) = self.ambient.get(from_url).cloned() {
            self.store_ambient_entry(to_url.to_owned(), entry);
        }
    }

    fn ambient(&self, url: &str) -> Option<&AmbientEntry> {
        let (entry, shown) = self.ambient.get(url)?;
        shown.set(self.look());
        Some(entry)
    }

    /// Returns the full-window blurred room ambient texture (`dim = 0.66` dark, `1.0` light).
    pub fn ambient_room(&self, url: &str, dark: bool) -> Option<image::Handle> {
        let entry = self.ambient(url)?;
        Some(if dark {
            entry.room_dark.clone()
        } else {
            entry.room_light.clone()
        })
    }

    /// Returns the top-of-page faded ambient wash texture (`dim = 0.62` dark, `1.0` light,
    /// with vertical alpha ramp `1.0 -> 0.55 @ 45% -> 0.0 @ 100%`).
    pub fn ambient_page_fade(&self, url: &str, dark: bool) -> Option<image::Handle> {
        let entry = self.ambient(url)?;
        Some(if dark {
            entry.page_fade_dark.clone()
        } else {
            entry.page_fade_light.clone()
        })
    }

    /// Returns the cached `8x8` saturated blurred sleeve color grid for `FlowShader`.
    pub fn flow_grid(&self, url: &str) -> Option<&[[f32; 4]; 64]> {
        self.ambient(url).map(|entry| &entry.flow_grid)
    }

    fn store_ambient_entry(&mut self, key: String, entry: AmbientEntry) {
        self.ambient.insert(key, (entry, Cell::new(self.look())));
        while self.ambient.len() > MAX_AMBIENT_ENTRIES {
            let oldest = self
                .ambient
                .iter()
                .min_by_key(|(_, (_, shown))| shown.get())
                .map(|(url, _)| url.clone());
            let Some(oldest) = oldest else {
                break;
            };
            self.ambient.remove(&oldest);
        }
    }
}

/// Generates a pre-blurred `128x80` RGBA8 ambient backdrop from raw album artwork pixels,
/// matching Electron's `glow.ts`:
/// - `1.24x` centered cover-crop into `128x80`
/// - Luma-preserving `saturate(1.75)` and `brightness(dim)`
/// - 3-pass separable clamp-to-edge box blur (`radius = 5`, equivalent to ~9.5px Gaussian on `256x160`)
/// - Optional vertical alpha fade (`y = 0.0 -> 1.0`, `y = 0.45 -> 0.55`, `y = 1.0 -> 0.0`)
pub fn generate_ambient_rgba(
    src_rgba: &[u8],
    src_w: u32,
    src_h: u32,
    dim: f32,
    fade: bool,
) -> (Vec<u8>, u32, u32) {
    let dst_w = AMBIENT_WIDTH;
    let dst_h = AMBIENT_HEIGHT;
    let Some(blurred) = render_blurred_ambient_buf(src_rgba, src_w, src_h, dim) else {
        return (
            vec![0u8; (dst_w as usize) * (dst_h as usize) * 4],
            dst_w,
            dst_h,
        );
    };
    let rgba = pack_ambient_rgba(&blurred, dst_w as usize, dst_h as usize, 1.0, fade);
    (rgba, dst_w, dst_h)
}

/// Extracts an `8x8` saturated, blurred color grid (`[[f32; 4]; 64]`, row-major) from
/// raw album artwork pixels (`dim = 1.0`, matching `flow.ts`'s `glowOf(url, { dim: 1 })`)
/// ready to upload directly into `FlowShader`'s uniform buffer for ink-in-water sampling.
pub fn extract_flow_grid(src_rgba: &[u8], src_w: u32, src_h: u32) -> [[f32; 4]; 64] {
    let Some(blurred) = render_blurred_ambient_buf(src_rgba, src_w, src_h, 1.0) else {
        return [EMPTY_FLOW_CELL; 64];
    };
    extract_flow_grid_from_buf(&blurred)
}

fn extract_flow_grid_from_buf(blurred: &[[f32; 4]]) -> [[f32; 4]; 64] {
    let w = AMBIENT_WIDTH as usize; // 128
    let h = AMBIENT_HEIGHT as usize; // 80
    let cell_w = w / 8; // 16
    let cell_h = h / 8; // 10
    let inv_area = 1.0 / (cell_w * cell_h) as f32;

    let mut grid = [EMPTY_FLOW_CELL; 64];
    for gy in 0..8 {
        for gx in 0..8 {
            let mut r = 0.0_f32;
            let mut g = 0.0_f32;
            let mut b = 0.0_f32;
            let y_start = gy * cell_h;
            let x_start = gx * cell_w;
            for y in y_start..(y_start + cell_h) {
                let row = y * w;
                for x in x_start..(x_start + cell_w) {
                    let px = blurred[row + x];
                    r += px[0];
                    g += px[1];
                    b += px[2];
                }
            }
            grid[gy * 8 + gx] = [
                (r * inv_area).clamp(0.0, 1.0),
                (g * inv_area).clamp(0.0, 1.0),
                (b * inv_area).clamp(0.0, 1.0),
                1.0,
            ];
        }
    }
    grid
}

fn render_blurred_ambient_buf(
    src_rgba: &[u8],
    src_w: u32,
    src_h: u32,
    dim: f32,
) -> Option<Vec<[f32; 4]>> {
    if src_w == 0 || src_h == 0 {
        return None;
    }
    let expected = (src_w as usize)
        .checked_mul(src_h as usize)?
        .checked_mul(4)?;
    if src_rgba.len() < expected {
        return None;
    }

    let dim = if dim.is_finite() {
        dim.clamp(0.0, 4.0)
    } else {
        ROOM_DARK_DIM
    };

    let dst_w = AMBIENT_WIDTH as usize;
    let dst_h = AMBIENT_HEIGHT as usize;
    let sw = src_w as f32;
    let sh = src_h as f32;
    let dw = dst_w as f32;
    let dh = dst_h as f32;

    // 1.24x centered cover-crop matching `glow.ts`:
    // `scale = 1.24 * Math.max(width / naturalWidth, height / naturalHeight)`
    let scale = AMBIENT_COVER_ZOOM * (dw / sw).max(dh / sh);
    let drawn_w = sw * scale;
    let drawn_h = sh * scale;
    let offset_x = (dw - drawn_w) * 0.5;
    let offset_y = (dh - drawn_h) * 0.5;
    let inv_scale = 1.0 / scale;

    let mut buf_a = vec![[0.0_f32; 4]; dst_w * dst_h];

    for dy in 0..dst_h {
        let py0 = dy as f32 + 0.25;
        let py1 = dy as f32 + 0.75;
        let sy0 = (py0 - offset_y) * inv_scale;
        let sy1 = (py1 - offset_y) * inv_scale;
        let row = dy * dst_w;

        for dx in 0..dst_w {
            let px0 = dx as f32 + 0.25;
            let px1 = dx as f32 + 0.75;
            let sx0 = (px0 - offset_x) * inv_scale;
            let sx1 = (px1 - offset_x) * inv_scale;

            // 2x2 bilinear super-sample avoids aliasing at any source resolution.
            let s00 = sample_bilinear_rgba(src_rgba, src_w, src_h, sx0, sy0);
            let s10 = sample_bilinear_rgba(src_rgba, src_w, src_h, sx1, sy0);
            let s01 = sample_bilinear_rgba(src_rgba, src_w, src_h, sx0, sy1);
            let s11 = sample_bilinear_rgba(src_rgba, src_w, src_h, sx1, sy1);

            let r = (s00[0] + s10[0] + s01[0] + s11[0]) * 0.25;
            let g = (s00[1] + s10[1] + s01[1] + s11[1]) * 0.25;
            let b = (s00[2] + s10[2] + s01[2] + s11[2]) * 0.25;
            let a = (s00[3] + s10[3] + s01[3] + s11[3]) * 0.25;

            // Luma-preserving saturate(1.75) followed by brightness(dim).
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let sr =
                ((luma + (r - luma) * AMBIENT_SATURATION).clamp(0.0, 1.0) * dim).clamp(0.0, 1.0);
            let sg =
                ((luma + (g - luma) * AMBIENT_SATURATION).clamp(0.0, 1.0) * dim).clamp(0.0, 1.0);
            let sb =
                ((luma + (b - luma) * AMBIENT_SATURATION).clamp(0.0, 1.0) * dim).clamp(0.0, 1.0);

            buf_a[row + dx] = [sr, sg, sb, a.clamp(0.0, 1.0)];
        }
    }

    // 3-pass separable clamp-to-edge box blur (radius 5 on 128x80).
    let mut buf_b = vec![[0.0_f32; 4]; dst_w * dst_h];
    for _ in 0..AMBIENT_BLUR_PASSES {
        box_blur_horizontal(&buf_a, &mut buf_b, dst_w, dst_h, AMBIENT_BLUR_RADIUS);
        box_blur_vertical(&buf_b, &mut buf_a, dst_w, dst_h, AMBIENT_BLUR_RADIUS);
    }

    Some(buf_a)
}

#[inline]
fn sample_bilinear_rgba(src_rgba: &[u8], src_w: u32, src_h: u32, sx: f32, sy: f32) -> [f32; 4] {
    let max_x = (src_w - 1) as f32;
    let max_y = (src_h - 1) as f32;
    let fx = (sx - 0.5).clamp(0.0, max_x);
    let fy = (sy - 0.5).clamp(0.0, max_y);

    let x0 = fx.floor() as u32;
    let y0 = fy.floor() as u32;
    let x1 = (x0 + 1).min(src_w - 1);
    let y1 = (y0 + 1).min(src_h - 1);

    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let w = src_w as usize;
    let i00 = (y0 as usize * w + x0 as usize) * 4;
    let i10 = (y0 as usize * w + x1 as usize) * 4;
    let i01 = (y1 as usize * w + x0 as usize) * 4;
    let i11 = (y1 as usize * w + x1 as usize) * 4;

    let w00 = (1.0 - tx) * (1.0 - ty);
    let w10 = tx * (1.0 - ty);
    let w01 = (1.0 - tx) * ty;
    let w11 = tx * ty;

    const INV_255: f32 = 1.0 / 255.0;
    [
        (src_rgba[i00] as f32 * w00
            + src_rgba[i10] as f32 * w10
            + src_rgba[i01] as f32 * w01
            + src_rgba[i11] as f32 * w11)
            * INV_255,
        (src_rgba[i00 + 1] as f32 * w00
            + src_rgba[i10 + 1] as f32 * w10
            + src_rgba[i01 + 1] as f32 * w01
            + src_rgba[i11 + 1] as f32 * w11)
            * INV_255,
        (src_rgba[i00 + 2] as f32 * w00
            + src_rgba[i10 + 2] as f32 * w10
            + src_rgba[i01 + 2] as f32 * w01
            + src_rgba[i11 + 2] as f32 * w11)
            * INV_255,
        (src_rgba[i00 + 3] as f32 * w00
            + src_rgba[i10 + 3] as f32 * w10
            + src_rgba[i01 + 3] as f32 * w01
            + src_rgba[i11 + 3] as f32 * w11)
            * INV_255,
    ]
}

fn box_blur_horizontal(src: &[[f32; 4]], dst: &mut [[f32; 4]], w: usize, h: usize, radius: usize) {
    if w == 0 || h == 0 {
        return;
    }
    let inv_window = 1.0 / (2 * radius + 1) as f32;
    let max_x = w - 1;

    for y in 0..h {
        let row = y * w;
        let first = src[row];
        let mut sum = [
            first[0] * (radius + 1) as f32,
            first[1] * (radius + 1) as f32,
            first[2] * (radius + 1) as f32,
            first[3] * (radius + 1) as f32,
        ];
        for k in 1..=radius {
            let p = src[row + k.min(max_x)];
            sum[0] += p[0];
            sum[1] += p[1];
            sum[2] += p[2];
            sum[3] += p[3];
        }
        for x in 0..w {
            dst[row + x] = [
                sum[0] * inv_window,
                sum[1] * inv_window,
                sum[2] * inv_window,
                sum[3] * inv_window,
            ];
            let remove_x = x.saturating_sub(radius);
            let add_x = (x + radius + 1).min(max_x);
            let rem = src[row + remove_x];
            let add = src[row + add_x];
            sum[0] += add[0] - rem[0];
            sum[1] += add[1] - rem[1];
            sum[2] += add[2] - rem[2];
            sum[3] += add[3] - rem[3];
        }
    }
}

fn box_blur_vertical(src: &[[f32; 4]], dst: &mut [[f32; 4]], w: usize, h: usize, radius: usize) {
    if w == 0 || h == 0 {
        return;
    }
    let inv_window = 1.0 / (2 * radius + 1) as f32;
    let max_y = h - 1;

    for x in 0..w {
        let first = src[x];
        let mut sum = [
            first[0] * (radius + 1) as f32,
            first[1] * (radius + 1) as f32,
            first[2] * (radius + 1) as f32,
            first[3] * (radius + 1) as f32,
        ];
        for k in 1..=radius {
            let p = src[k.min(max_y) * w + x];
            sum[0] += p[0];
            sum[1] += p[1];
            sum[2] += p[2];
            sum[3] += p[3];
        }
        for y in 0..h {
            dst[y * w + x] = [
                sum[0] * inv_window,
                sum[1] * inv_window,
                sum[2] * inv_window,
                sum[3] * inv_window,
            ];
            let remove_y = y.saturating_sub(radius);
            let add_y = (y + radius + 1).min(max_y);
            let rem = src[remove_y * w + x];
            let add = src[add_y * w + x];
            sum[0] += add[0] - rem[0];
            sum[1] += add[1] - rem[1];
            sum[2] += add[2] - rem[2];
            sum[3] += add[3] - rem[3];
        }
    }
}

/// How much of the light on top of a page is left at `t`, from its top (0) to its end (1), as in
/// Electron's `glow.ts`. Iced mixes colours like a browser here (`web-colors`), so nothing is corrected.
#[inline]
fn vertical_fade_alpha(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.45 {
        1.0 - (t / 0.45) * (1.0 - 0.55)
    } else {
        0.55 * (1.0 - (t - 0.45) / (1.0 - 0.45))
    }
}

fn pack_ambient_rgba(buf: &[[f32; 4]], w: usize, h: usize, dim_scale: f32, fade: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * h * 4);
    let denom = h.saturating_sub(1).max(1) as f32;
    for y in 0..h {
        let fade_mul = if fade {
            vertical_fade_alpha(y as f32 / denom)
        } else {
            1.0
        };
        let row = y * w;
        for x in 0..w {
            let px = buf[row + x];
            out.push(((px[0] * dim_scale).clamp(0.0, 1.0) * 255.0).round() as u8);
            out.push(((px[1] * dim_scale).clamp(0.0, 1.0) * 255.0).round() as u8);
            out.push(((px[2] * dim_scale).clamp(0.0, 1.0) * 255.0).round() as u8);
            out.push(((px[3] * fade_mul).clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn picture(bytes: usize) -> image::Handle {
        image::Handle::from_bytes(vec![0_u8; bytes])
    }

    #[test]
    fn room_is_made_at_the_cost_of_what_was_not_shown_for_longest() {
        let mut images = ImageCache::new();
        for n in 0..40 {
            images.insert(format!("{n}"), picture(1000));
        }
        images.wanted(Instant::now());
        // The first ones are on screen
        for n in 0..10 {
            assert!(images.get(&format!("{n}")).is_some());
        }
        images.wanted(Instant::now());
        images.make_room(20_000, MOST_READY);
        assert!(images.pictures.len() <= 20);
        for n in 0..10 {
            assert!(images.has(&format!("{n}")), "{n} was on screen");
        }
        assert!(!images.has("10") && images.has("39"));
    }

    #[test]
    fn what_is_on_the_page_stays_even_if_it_is_too_much() {
        let mut images = ImageCache::new();
        let now = Instant::now();
        images.insert("before".to_owned(), picture(1000));
        images.wanted(now);
        for n in 0..10 {
            images.insert(format!("{n}"), picture(1000));
            assert!(images.get(&format!("{n}")).is_some());
        }
        images.wanted(now);
        // Another frame of the same page
        images.wanted(now);
        images.make_room(5000, MOST_READY);
        assert!(!images.has("before"));
        assert_eq!(images.pictures.len(), 10);
    }

    #[test]
    fn what_a_view_did_not_get_is_wanted_until_it_is_on_its_way() {
        let mut images = ImageCache::new();
        let now = Instant::now();
        for url in ["b", "a", "c", "a"] {
            assert!(images.get(url).is_none());
        }
        assert!(images.peek("d").is_none());
        let in_the_order_of_the_page = ["b", "a", "c"].map(str::to_owned).to_vec();
        assert_eq!(images.wanted(now), (in_the_order_of_the_page, None));

        images.mark_pending("a".to_owned());
        assert!(images.get("a").is_none());
        assert_eq!(images.wanted(now), (Vec::new(), None));

        // It can be shown, but iced would let go of it
        images.insert("a".to_owned(), picture(10));
        assert!(images.get("a").is_some() && !images.is_ready("a"));
        assert_eq!(images.wanted(now).0, ["a"]);
    }

    #[test]
    fn failed_picture_is_wanted_again_later_unless_it_is_gone() {
        let mut images = ImageCache::new();
        for (url, gone) in [("refused", false), ("gone", true)] {
            images.mark_failed(url.to_owned(), gone);
            assert!(images.get(url).is_none());
            assert!(images.has_or_pending(url));
        }
        let (urls, again) = images.wanted(Instant::now());
        assert!(urls.is_empty());
        let again = again.expect("another try");
        assert_eq!(images.wanted(again), (vec!["refused".to_owned()], None));

        images.clear_failures();
        assert!(images.get("gone").is_none());
        assert_eq!(images.wanted(again).0, ["gone"]);
    }

    fn solid_rgba(w: u32, h: u32, pixel: [u8; 4]) -> Vec<u8> {
        let mut buf = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            buf.extend_from_slice(&pixel);
        }
        buf
    }

    #[test]
    fn generate_ambient_rgba_outputs_128x80_with_saturation_and_dim() {
        // Warm muted coral: luma = 0.2126*0.7 + 0.7152*0.4 + 0.0722*0.3 ≈ 0.4566
        let src = solid_rgba(64, 64, [179, 102, 77, 255]);
        let (rgba_full, w, h) = generate_ambient_rgba(&src, 64, 64, 1.0, false);
        assert_eq!((w, h), (AMBIENT_WIDTH, AMBIENT_HEIGHT));
        assert_eq!(
            rgba_full.len(),
            (AMBIENT_WIDTH * AMBIENT_HEIGHT * 4) as usize
        );

        // Center pixel should be noticeably more saturated than input (red up, blue down)
        let mid = ((40 * AMBIENT_WIDTH + 64) * 4) as usize;
        assert!(
            rgba_full[mid] > 210,
            "expected saturated red, got {}",
            rgba_full[mid]
        );
        assert!(
            rgba_full[mid + 2] < 55,
            "expected saturated blue drop, got {}",
            rgba_full[mid + 2]
        );
        assert_eq!(rgba_full[mid + 3], 255);

        // Dimmed variant (0.66) should scale RGB down proportionally while preserving alpha
        let (rgba_dark, _, _) = generate_ambient_rgba(&src, 64, 64, 0.66, false);
        let expected_r = (rgba_full[mid] as f32 * 0.66).round() as i32;
        assert!((rgba_dark[mid] as i32 - expected_r).abs() <= 2);
        assert_eq!(rgba_dark[mid + 3], 255);
    }

    #[test]
    fn generate_ambient_rgba_fade_follows_exact_vertical_ramp() {
        let src = solid_rgba(32, 32, [200, 120, 60, 255]);
        let (rgba, w, h) = generate_ambient_rgba(&src, 32, 32, 0.62, true);
        assert_eq!((w, h), (128, 80));

        let top_alpha = rgba[64 * 4 + 3];
        let mid_row = (0.45 * (h - 1) as f32).round() as usize;
        let mid_alpha = rgba[(mid_row * w as usize + 64) * 4 + 3];
        let bottom_alpha = rgba[((h as usize - 1) * w as usize + 64) * 4 + 3];

        assert_eq!(top_alpha, 255);
        assert!(
            (mid_alpha as i32 - (0.55 * 255.0_f32).round() as i32).abs() <= 4,
            "expected ~140 alpha at 45% height, got {mid_alpha}"
        );
        assert_eq!(bottom_alpha, 0);
    }

    #[test]
    fn generate_ambient_rgba_blurs_hard_step_edge_smoothly() {
        // Left half bright red, right half deep blue
        let mut src = Vec::with_capacity(64 * 64 * 4);
        for _y in 0..64 {
            for x in 0..64 {
                if x < 32 {
                    src.extend_from_slice(&[240, 20, 20, 255]);
                } else {
                    src.extend_from_slice(&[20, 20, 240, 255]);
                }
            }
        }
        let (rgba, w, _h) = generate_ambient_rgba(&src, 64, 64, 1.0, false);
        let left_mid = (40 * w as usize + 10) * 4;
        let center = (40 * w as usize + 64) * 4;
        let right_mid = (40 * w as usize + 118) * 4;

        // Left stays red-dominant, right stays blue-dominant, center is smoothly blended
        assert!(rgba[left_mid] > rgba[left_mid + 2] + 100);
        assert!(rgba[right_mid + 2] > rgba[right_mid] + 100);
        assert!(
            (rgba[center] as i32 - rgba[center + 2] as i32).abs() < 45,
            "expected smooth purple blend across seam, got R={} B={}",
            rgba[center],
            rgba[center + 2]
        );
    }

    #[test]
    fn generate_ambient_rgba_handles_empty_input_gracefully() {
        let (rgba, w, h) = generate_ambient_rgba(&[], 0, 0, 0.66, true);
        assert_eq!((w, h), (128, 80));
        assert_eq!(rgba.len(), 128 * 80 * 4);
        assert!(rgba.iter().all(|&b| b == 0));
    }

    #[test]
    fn extract_flow_grid_preserves_spatial_quadrant_colors() {
        // 4 distinct colored quadrants (64x64): TL red, TR green, BL blue, BR yellow
        let mut src = Vec::with_capacity(64 * 64 * 4);
        for y in 0..64 {
            for x in 0..64 {
                let px = match (x < 32, y < 32) {
                    (true, true) => [230, 30, 30, 255],
                    (false, true) => [30, 220, 40, 255],
                    (true, false) => [30, 50, 235, 255],
                    (false, false) => [235, 210, 30, 255],
                };
                src.extend_from_slice(&px);
            }
        }
        let grid = extract_flow_grid(&src, 64, 64);

        // Top-left cell (0, 0) red-dominant
        assert!(grid[0][0] > grid[0][1] && grid[0][0] > grid[0][2]);
        // Top-right cell (7, 0) green-dominant
        assert!(grid[7][1] > grid[7][0] && grid[7][1] > grid[7][2]);
        // Bottom-left cell (0, 7) blue-dominant
        assert!(grid[7 * 8][2] > grid[7 * 8][0] && grid[7 * 8][2] > grid[7 * 8][1]);
        // Bottom-right cell (7, 7) warm yellow (R & G both > B)
        let br = grid[63];
        assert!(br[0] > br[2] && br[1] > br[2]);

        for cell in grid {
            assert_eq!(cell[3], 1.0);
            for ch in cell {
                assert!((0.0..=1.0).contains(&ch));
            }
        }
    }

    #[test]
    fn extract_flow_grid_empty_returns_dark_room_fallback() {
        let grid = extract_flow_grid(&[], 0, 0);
        assert_eq!(grid[0], EMPTY_FLOW_CELL);
        assert_eq!(grid[63], EMPTY_FLOW_CELL);
    }

    #[test]
    fn image_cache_ambient_methods_decode_alias_and_evict_lru() {
        let mut cache = ImageCache::new();

        // Encode a small PNG and test insert_ambient_from_bytes
        let mut img = ::image::RgbaImage::new(32, 32);
        for pixel in img.pixels_mut() {
            *pixel = ::image::Rgba([40, 140, 220, 255]);
        }
        let mut png_bytes = Vec::new();
        ::image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut png_bytes), ::image::ImageFormat::Png)
            .expect("encode png");

        cache.insert_ambient_from_bytes("https://example.test/cover.png", &png_bytes);
        assert!(cache.has_ambient("https://example.test/cover.png"));
        assert!(
            cache
                .ambient_room("https://example.test/cover.png", true)
                .is_some()
        );
        assert!(
            cache
                .ambient_room("https://example.test/cover.png", false)
                .is_some()
        );
        assert!(
            cache
                .ambient_page_fade("https://example.test/cover.png", true)
                .is_some()
        );
        assert!(
            cache
                .ambient_page_fade("https://example.test/cover.png", false)
                .is_some()
        );
        let grid = cache
            .flow_grid("https://example.test/cover.png")
            .expect("flow grid cached");
        assert!(grid[0][2] > grid[0][0], "expected blue-dominant flow grid");

        // Aliasing shares ambient entry without re-blurring
        cache.alias_ambient(
            "https://example.test/cover.png",
            "https://example.test/thumb.png",
        );
        assert!(
            cache
                .ambient_room("https://example.test/thumb.png", true)
                .is_some()
        );

        // Past MAX_AMBIENT_ENTRIES, those that were not shown for longest go
        let rgba = solid_rgba(16, 16, [200, 80, 60, 255]);
        for i in 0..(MAX_AMBIENT_ENTRIES + 5) {
            cache.insert_ambient_from_rgba(&format!("https://example.test/{i}.png"), &rgba, 16, 16);
            assert!(
                cache
                    .ambient_room("https://example.test/thumb.png", true)
                    .is_some(),
                "it lights the room all the time"
            );
        }
        assert!(!cache.has_ambient("https://example.test/cover.png"));
        assert!(cache.has_ambient(&format!(
            "https://example.test/{}.png",
            MAX_AMBIENT_ENTRIES + 4
        )));
        assert_eq!(cache.ambient.len(), MAX_AMBIENT_ENTRIES);
    }
}

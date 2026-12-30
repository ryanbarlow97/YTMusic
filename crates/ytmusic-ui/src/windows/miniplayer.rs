//! Floating Miniplayer second-window view for `ytmusic-ui`.
//!
//! Renders an always-dark, artwork-tinted frameless miniplayer matching
//! Electron's `miniplayer/Index.vue` across all three responsive modes derived
//! from `state.miniplayer_size`:
//!
//! - [`MiniplayerMode::Strip`] (`height <= 140.0`): luminous `FlowShader`
//!   ambient backdrop, rounded `10px` left cover art (automatically hidden below
//!   `280px` width), `15px` Bold title + `13px` muted artist paired with compact
//!   `Prev / white Play disc / Next` transport, a full-width sleek bottom seek
//!   strip, and stacked vertical corner `Pin` + `Expand` controls.
//! - [`MiniplayerMode::CompactSquare`] (`width <= 270.0 && height <= 270.0`):
//!   edge-to-edge full-bleed cover art beneath a smooth bottom vignette scrim
//!   (`linear-gradient(transparent, rgb(0 0 0 / 0.88))`), floating frosted
//!   top-right `.corner` pill (`rgb(0 0 0 / 0.42)`, `12px` radius) housing `Pin`
//!   and `Expand`, bold white title + muted artist, `Heart / Prev / white Play
//!   disc / Next / Mute` transport, and a sleek bottom seek strip.
//! - [`MiniplayerMode::StandardCard`] (default, e.g. `320×360` / `340×380`, plus
//!   wide landscape `>= 400px` at `>= 1.4` aspect ratio): rich luminous
//!   `FlowShader` ambient glow backdrop (never flat black), floating frosted
//!   top-right `.corner` pill (`Pin` + `Expand`), elevated `14px`-radius cover
//!   art with crisp `--rim` and `--shadow-sleeve`, `17.5px` ExtraBold title +
//!   `13.5px` muted artist, balanced `Heart / Prev / 42px white Play disc / Next
//!   / Mute` transport, and a sleek bottom seek strip with subtle tabular
//!   timestamps (or red `LIVE` badge).

use std::borrow::Cow;
use std::path::Path;

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{Column, Row, button, container, image, mouse_area, space, stack, text};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Font, Gradient, Length, Padding,
    Radians, Shadow, Theme, Vector, border, gradient,
};
use ytmusic_core::{LikeStatus, Track, best_thumbnail, clock};

use crate::icons;
use crate::root::frameless_resize_handles;
use crate::shaders::{FlowShader, color_to_f32, flow_widget_with_grids};
use crate::state::{UiMessage, UiState};
use crate::theme::{
    FONT_BOLD, FONT_EXTRABOLD, FONT_MEDIUM, FONT_SEMIBOLD, Palette, Seed, oklch_to_color,
};
use crate::widgets::controls::{
    SeekBarProps, seek_bar, solid_pause_glyph, solid_play_glyph, solid_skip_next_glyph,
    solid_skip_prev_glyph,
};

const STRIP_MAX_HEIGHT: f32 = 140.0;
const COMPACT_MAX_WIDTH: f32 = 270.0;
const COMPACT_MAX_HEIGHT: f32 = 270.0;

const DEFAULT_MINI_WIDTH: f32 = 320.0;
const DEFAULT_MINI_HEIGHT: f32 = 360.0;

/// Responsive layout variant selected from `state.miniplayer_size`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiniplayerMode {
    /// Wide horizontal bar (`height <= 140.0`).
    Strip,
    /// Full-bleed square artwork overlay (`width <= 270.0 && height <= 270.0`).
    CompactSquare,
    /// Standard vertical card (default, e.g. `320×360`) or wide horizontal card.
    StandardCard,
}

impl MiniplayerMode {
    /// Selects the miniplayer layout mode for a window of `(width, height)` logical pixels.
    #[must_use]
    pub fn from_size(width: f32, height: f32) -> Self {
        let (w, h) = sanitize_size((width, height));
        if h <= STRIP_MAX_HEIGHT {
            Self::Strip
        } else if w <= COMPACT_MAX_WIDTH && h <= COMPACT_MAX_HEIGHT {
            Self::CompactSquare
        } else {
            Self::StandardCard
        }
    }
}

/// Resolves the preferred artwork source key for a track, checking
/// `track.local_cover_path` first (so downloaded tracks always render offline)
/// before falling back to `best_thumbnail(&track.thumbnails, 320)`.
#[must_use]
pub fn resolve_track_cover_source(track: &Track) -> Option<&str> {
    track
        .local_cover_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .or_else(|| best_thumbnail(&track.thumbnails, 320))
}

/// Renders the complete Floating Miniplayer second-window view.
///
/// Always uses a forced dark OKLCH palette (`Palette::forced_dark`) so luminous
/// ambient lighting, artwork scrims, and crisp white controls stay legible even
/// while the main application window is in Light Mode.
#[allow(clippy::needless_lifetimes)]
pub fn miniplayer_view<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let dark = forced_dark_palette(state);
    let (w, h) = sanitize_size(state.miniplayer_size);
    let mode = MiniplayerMode::from_size(w, h);

    let Some(track) = state.player.track.as_ref() else {
        return empty_view(state, dark, h, mode);
    };

    let ctx = MiniContext::new(state, track, dark, w, h);
    match mode {
        MiniplayerMode::Strip => strip_view(ctx),
        MiniplayerMode::CompactSquare => compact_square_view(ctx),
        MiniplayerMode::StandardCard => standard_card_view(ctx),
    }
}

// ---------------------------------------------------------------------------
// Internal view context & helpers
// ---------------------------------------------------------------------------

struct MiniContext<'a> {
    state: &'a UiState,
    track: &'a Track,
    dark: Palette,
    width: f32,
    height: f32,
    artist: String,
    cover_handle: Option<image::Handle>,
    position_secs: f64,
    duration_secs: f64,
    seek_disabled: bool,
    playing: bool,
    pinned: bool,
    muted: bool,
    liked: bool,
    offline_mode: bool,
}

impl<'a> MiniContext<'a> {
    fn new(state: &'a UiState, track: &'a Track, dark: Palette, width: f32, height: f32) -> Self {
        let duration_secs = effective_duration_secs(state, track);
        let position_secs = state.effective_position();
        let seek_disabled = track.is_live || duration_secs <= 0.0;
        let liked = state.effective_like(&track.id, track.like_status) == LikeStatus::Like;

        Self {
            state,
            track,
            dark,
            width,
            height,
            artist: format_track_artists(track),
            cover_handle: resolve_track_cover_handle(track, state),
            position_secs,
            duration_secs,
            seek_disabled,
            playing: state.is_playing(),
            pinned: state.config.window.mini_always_on_top,
            muted: state.player.muted,
            liked,
            offline_mode: state.config.downloads.offline_mode,
        }
    }

    fn is_wide_card(&self) -> bool {
        self.height >= 176.0 && self.width >= 400.0 && self.width >= self.height * 1.4
    }
}

fn forced_dark_palette(state: &UiState) -> Palette {
    let seed = if state.config.appearance.colour_from_artwork {
        state.track_seed
    } else {
        Seed::DEFAULT
    };
    Palette::forced_dark(seed)
}

fn sanitize_size((width, height): (f32, f32)) -> (f32, f32) {
    let w = if width.is_finite() && width > 0.0 {
        width
    } else {
        DEFAULT_MINI_WIDTH
    };
    let h = if height.is_finite() && height > 0.0 {
        height
    } else {
        DEFAULT_MINI_HEIGHT
    };
    (w, h)
}

fn effective_duration_secs(state: &UiState, track: &Track) -> f64 {
    if track.is_live {
        0.0
    } else if state.player.duration_secs.is_finite() && state.player.duration_secs > 0.0 {
        state.player.duration_secs
    } else {
        f64::from(track.duration_seconds)
    }
}

fn format_track_artists(track: &Track) -> String {
    let joined: Vec<&str> = track
        .artists
        .iter()
        .map(|link| link.text.trim())
        .filter(|name| !name.is_empty())
        .collect();
    if !joined.is_empty() {
        return joined.join(", ");
    }

    let author = track.author.trim();
    if !author.is_empty() {
        return author.to_owned();
    }

    if let Some(album) = track
        .album
        .as_ref()
        .map(|link| link.text.trim())
        .filter(|name| !name.is_empty())
    {
        return album.to_owned();
    }

    String::new()
}

fn resolve_track_cover_handle(track: &Track, state: &UiState) -> Option<image::Handle> {
    // 1. Prefer track.local_cover_path (cached or direct local file) for crisp offline art.
    if let Some(local) = track
        .local_cover_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        && let Some(handle) = lookup_local_cover(local, &state.downloads.directory, state)
    {
        return Some(handle);
    }

    // 2. Fall back to any locally cached cover in the Downloads registry for this track.
    if let Some(dl_cover) = state
        .downloads
        .tracks
        .get(&track.id)
        .and_then(|dl| dl.cover.as_deref())
        .map(str::trim)
        .filter(|path| !path.is_empty())
        && let Some(handle) = lookup_local_cover(dl_cover, &state.downloads.directory, state)
    {
        return Some(handle);
    }

    // 3. Fall back to best_thumbnail(&track.thumbnails, 320) from ImageCache.
    best_thumbnail(&track.thumbnails, 320)
        .and_then(|url| state.images.get(url))
        .cloned()
}

fn lookup_local_cover(
    raw_path: &str,
    downloads_dir: &str,
    state: &UiState,
) -> Option<image::Handle> {
    if let Some(cached) = state.images.get(raw_path) {
        return Some(cached.clone());
    }
    if raw_path.starts_with("http://") || raw_path.starts_with("https://") {
        return None;
    }

    let direct = Path::new(raw_path);
    if direct.is_file() {
        return Some(image::Handle::from_path(direct));
    }

    if !direct.is_absolute() && !downloads_dir.trim().is_empty() {
        let joined = Path::new(downloads_dir).join(direct);
        if let Some(joined_str) = joined.to_str()
            && let Some(cached) = state.images.get(joined_str)
        {
            return Some(cached.clone());
        }
        if joined.is_file() {
            return Some(image::Handle::from_path(joined));
        }
    }

    None
}

/// Builds a rich, luminous 3-color artwork glow triad matching Electron's
/// `<Ambient :src="light" :dim="0.6" dark />` (`blur + saturate(1.75)`),
/// keeping the miniplayer backdrop velvety and radiant instead of pitch black.
fn miniplayer_glow_triad(state: &UiState, dark: Palette, has_track: bool) -> [[f32; 4]; 3] {
    if !has_track {
        let idle = [
            oklch_to_color(0.28, 0.025, 18.0, 1.0),
            oklch_to_color(0.24, 0.020, 46.0, 1.0),
            oklch_to_color(0.22, 0.020, 350.0, 1.0),
        ];
        return [
            color_to_f32(idle[0]),
            color_to_f32(idle[1]),
            color_to_f32(idle[2]),
        ];
    }

    let seed = dark.seed;
    let h = if seed.hue.is_finite() {
        seed.hue.rem_euclid(360.0)
    } else {
        18.0
    };
    let neutral = !state.config.appearance.colour_from_artwork || seed.chroma < 0.012;

    if neutral {
        let c0 = oklch_to_color(0.32, 0.028, 18.0, 1.0);
        let c1 = oklch_to_color(0.28, 0.022, 46.0, 1.0);
        let c2 = oklch_to_color(0.24, 0.020, 350.0, 1.0);
        [color_to_f32(c0), color_to_f32(c1), color_to_f32(c2)]
    } else {
        let glow_c = (seed.chroma * 1.45).clamp(0.11, 0.22);
        let c0 = oklch_to_color(0.58, glow_c, h, 1.0);
        let c1 = oklch_to_color(0.52, glow_c * 0.90, (h + 30.0).rem_euclid(360.0), 1.0);
        let c2 = oklch_to_color(0.46, glow_c * 0.82, (h - 30.0).rem_euclid(360.0), 1.0);
        [color_to_f32(c0), color_to_f32(c1), color_to_f32(c2)]
    }
}

fn miniplayer_ambient_backdrop<'a>(
    state: &'a UiState,
    dark: Palette,
    has_track: bool,
) -> Element<'a, UiMessage> {
    if has_track && state.config.appearance.colour_from_artwork {
        let cover_url = state.current_ambient_url.as_deref().or_else(|| {
            state
                .player
                .track
                .as_ref()
                .and_then(resolve_track_cover_source)
        });
        if let Some(handle) = cover_url.and_then(|url| state.images.ambient_room(url, true)) {
            return image(handle)
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(ContentFit::Cover)
                .opacity(0.95_f32)
                .into();
        }
    }

    let triad = miniplayer_glow_triad(state, dark, has_track);
    let energy = if has_track {
        (state.spectrum.rms * 0.65).max(0.24)
    } else {
        0.12
    };
    let bass = if has_track {
        state.spectrum.kick * 0.35
    } else {
        0.0
    };

    let flow_grid = if has_track && state.config.appearance.colour_from_artwork {
        state.stage.target_flow_grid
    } else {
        None
    };

    flow_widget_with_grids(
        FlowShader {
            colors_a: triad,
            colors_b: triad,
            blend: 1.0,
            time: state.anim_time * 0.55,
            bass,
            energy,
            dark: true,
        },
        flow_grid,
        flow_grid,
    )
}

fn soft_backdrop_tint<'a>(alpha: f32) -> Element<'a, UiMessage> {
    container(space())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, alpha))),
            ..container::Style::default()
        })
        .into()
}

fn root_dark_shell<'a>(content: Element<'a, UiMessage>, dark: Palette) -> Element<'a, UiMessage> {
    let draggable = mouse_area(
        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                text_color: Some(dark.ink),
                background: Some(Background::Color(Color::from_rgb(
                    17.0 / 255.0,
                    15.0 / 255.0,
                    16.0 / 255.0,
                ))),
                ..container::Style::default()
            }),
    )
    .on_press(UiMessage::MiniplayerDrag);

    stack![
        draggable,
        frameless_resize_handles(UiMessage::MiniplayerDragResize),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// Elevated rounded cover box styled with `--rim` and `--shadow-sleeve` / `--shadow-float`.
fn rounded_cover_box<'a>(
    handle: Option<image::Handle>,
    size: f32,
    radius: f32,
    dark: Palette,
    elevated: bool,
) -> Element<'a, UiMessage> {
    let side = size.max(16.0);
    let corner = radius.clamp(0.0, side * 0.5);
    let shadow = if elevated {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.52),
            offset: Vector::new(0.0, 14.0),
            blur_radius: 38.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.38),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 22.0,
        }
    };
    let rim = Border {
        color: Color::from_rgba(1.0, 1.0, 1.0, if elevated { 0.09 } else { 0.06 }),
        width: 1.0,
        radius: border::radius(corner),
    };

    if let Some(img_handle) = handle {
        let art = image(img_handle)
            .width(Length::Fixed(side))
            .height(Length::Fixed(side))
            .content_fit(ContentFit::Cover)
            .border_radius(border::radius(corner));

        container(art)
            .width(Length::Fixed(side))
            .height(Length::Fixed(side))
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::TRANSPARENT)),
                border: rim,
                shadow,
                ..container::Style::default()
            })
            .into()
    } else {
        let glyph_size = (side * 0.34).clamp(16.0, 52.0);
        container(icons::music(glyph_size, dark.ink3))
            .center_x(Length::Fixed(side))
            .center_y(Length::Fixed(side))
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.08))),
                border: rim,
                shadow,
                ..container::Style::default()
            })
            .into()
    }
}

/// Borderless circular icon button tuned for the always-dark miniplayer:
/// transparent at rest (`white @ 0.86`), subtle `white @ 0.14` hover wash,
/// `white @ 0.22` press wash, and pure `dark.accent` glyph tint when active.
fn mini_icon_button<'a>(
    icon: Element<'a, UiMessage>,
    size: f32,
    active: bool,
    dark: Palette,
    on_press: Option<UiMessage>,
) -> Element<'a, UiMessage> {
    button(container(icon).center(Length::Fill))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .padding(0.0)
        .on_press_maybe(on_press)
        .style(move |_theme: &Theme, status| {
            let border = Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(999.0),
            };
            let rest_fg = if active {
                dark.accent
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.86)
            };
            let hover_fg = if active {
                dark.accent_hover
            } else {
                Color::WHITE
            };

            match status {
                button::Status::Active => button::Style {
                    background: None,
                    text_color: rest_fg,
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14))),
                    text_color: hover_fg,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.22))),
                    text_color: hover_fg,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: None,
                    text_color: rest_fg.scale_alpha(0.32),
                    border,
                    ..button::Style::default()
                },
            }
        })
        .into()
}

/// Pure `#ffffff` circular play/pause disc with `#000000` glyph matching
/// `miniplayer/Index.vue`'s `.play { background: #fff; color: #000; }`.
fn mini_play_button<'a>(
    playing: bool,
    diameter: f32,
    on_press: Option<UiMessage>,
) -> Element<'a, UiMessage> {
    let diameter = if diameter.is_finite() && diameter > 0.0 {
        diameter
    } else {
        42.0
    };
    let icon_size = (diameter * 0.44).round().clamp(14.0, 24.0);
    let icon_color = if on_press.is_some() {
        Color::BLACK
    } else {
        Color::from_rgba(0.0, 0.0, 0.0, 0.45)
    };

    let glyph: Element<'a, UiMessage> = if playing {
        solid_pause_glyph(icon_size, icon_color)
    } else {
        solid_play_glyph(icon_size, icon_color)
    };

    button(container(glyph).center(Length::Fill))
        .width(Length::Fixed(diameter))
        .height(Length::Fixed(diameter))
        .padding(0.0)
        .on_press_maybe(on_press)
        .style(move |_theme: &Theme, status| {
            let border = Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(999.0),
            };
            let rest_shadow = Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.34),
                offset: Vector::new(0.0, 4.0),
                blur_radius: 14.0,
            };
            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(Color::WHITE)),
                    text_color: Color::BLACK,
                    border,
                    shadow: rest_shadow,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.90))),
                    text_color: Color::BLACK,
                    border,
                    shadow: Shadow {
                        color: Color::from_rgba(0.0, 0.0, 0.0, 0.40),
                        offset: Vector::new(0.0, 6.0),
                        blur_radius: 18.0,
                    },
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.80))),
                    text_color: Color::BLACK,
                    border,
                    shadow: Shadow {
                        color: Color::from_rgba(0.0, 0.0, 0.0, 0.24),
                        offset: Vector::new(0.0, 2.0),
                        blur_radius: 8.0,
                    },
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.32))),
                    text_color: Color::from_rgba(0.0, 0.0, 0.0, 0.45),
                    border,
                    shadow: Shadow::default(),
                    ..button::Style::default()
                },
            }
        })
        .into()
}

fn pin_window_button<'a>(
    pinned: bool,
    size: f32,
    icon_size: f32,
    dark: Palette,
) -> Element<'a, UiMessage> {
    let glyph: Element<'a, UiMessage> = if pinned {
        icons::pin(icon_size, dark.accent).into()
    } else {
        icons::pin_off(icon_size, Color::from_rgba(1.0, 1.0, 1.0, 0.84)).into()
    };

    mini_icon_button(
        glyph,
        size,
        pinned,
        dark,
        Some(UiMessage::ToggleMiniplayerAlwaysOnTop),
    )
}

fn expand_window_button<'a>(size: f32, icon_size: f32, dark: Palette) -> Element<'a, UiMessage> {
    let glyph: Element<'a, UiMessage> =
        icons::maximize(icon_size, Color::from_rgba(1.0, 1.0, 1.0, 0.86)).into();

    mini_icon_button(glyph, size, false, dark, Some(UiMessage::ToggleMiniplayer))
}

/// Floating frosted top-right `.corner` pill (`rgb(0 0 0 / 0.42)`, `12px`
/// radius, `2px` padding) matching `miniplayer/Index.vue`.
fn corner_controls_pill<'a>(pinned: bool, dark: Palette) -> Element<'a, UiMessage> {
    container(
        Row::new()
            .spacing(2.0)
            .align_y(Alignment::Center)
            .push(pin_window_button(pinned, 30.0, 15.0, dark))
            .push(expand_window_button(30.0, 15.0, dark)),
    )
    .padding(2.0)
    .style(move |_theme: &Theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.42))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.07),
            width: 1.0,
            radius: border::radius(12.0),
        },
        ..container::Style::default()
    })
    .into()
}

fn offline_mode_badge<'a>(dark: Palette) -> Element<'a, UiMessage> {
    container(icons::wifi_off(12.0, dark.accent))
        .center_x(Length::Fixed(28.0))
        .center_y(Length::Fixed(28.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.42))),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.07),
                width: 1.0,
                radius: border::radius(999.0),
            },
            ..container::Style::default()
        })
        .into()
}

fn top_corner_overlay<'a>(
    pinned: bool,
    offline_mode: bool,
    dark: Palette,
    inset: f32,
) -> Element<'a, UiMessage> {
    let mut top_row: Row<'a, UiMessage> = Row::new()
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .spacing(6.0);

    if offline_mode {
        top_row = top_row.push(offline_mode_badge(dark));
    }

    top_row = top_row
        .push(space().width(Length::Fill))
        .push(corner_controls_pill(pinned, dark));

    container(top_row)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Vertical::Top)
        .padding(Padding {
            top: inset,
            right: inset,
            bottom: 0.0,
            left: inset,
        })
        .into()
}

fn mute_transport_button<'a>(
    muted: bool,
    size: f32,
    icon_size: f32,
    dark: Palette,
) -> Element<'a, UiMessage> {
    let glyph: Element<'a, UiMessage> = if muted {
        icons::volume_mute(icon_size, dark.accent).into()
    } else {
        icons::volume_high(icon_size, Color::from_rgba(1.0, 1.0, 1.0, 0.86)).into()
    };

    mini_icon_button(glyph, size, muted, dark, Some(UiMessage::ToggleMute))
}

fn mini_seek_bar<'a>(ctx: &MiniContext<'a>, height: f32) -> Element<'a, UiMessage> {
    seek_bar(
        SeekBarProps {
            position_secs: if ctx.track.is_live {
                0.0
            } else {
                ctx.position_secs
            },
            duration_secs: ctx.duration_secs,
            disabled: ctx.seek_disabled,
            loop_a: if ctx.track.is_live {
                None
            } else {
                ctx.state.sound.loop_a
            },
            loop_b: if ctx.track.is_live {
                None
            } else {
                ctx.state.sound.loop_b
            },
            show_hover_time: !ctx.seek_disabled,
            height,
            palette: ctx.dark,
        },
        UiMessage::ScrubPreview,
        UiMessage::SeekCommit,
    )
}

fn seek_timestamps_row<'a>(ctx: &MiniContext<'a>) -> Element<'a, UiMessage> {
    let time_muted = Color::from_rgba(1.0, 1.0, 1.0, 0.54);
    let elapsed_el = text(clock(ctx.position_secs))
        .size(11.0)
        .font(Font::MONOSPACE)
        .color(time_muted);

    let danger = ctx.dark.danger;
    let total_el: Element<'a, UiMessage> = if ctx.track.is_live {
        let dot = container(space())
            .width(Length::Fixed(5.0))
            .height(Length::Fixed(5.0))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(danger)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: border::radius(2.5),
                },
                ..container::Style::default()
            });
        Row::new()
            .spacing(5.0)
            .align_y(Alignment::Center)
            .push(dot)
            .push(text("LIVE").size(10.5).font(FONT_BOLD).color(danger))
            .into()
    } else {
        text(clock(ctx.duration_secs))
            .size(11.0)
            .font(Font::MONOSPACE)
            .color(time_muted)
            .into()
    };

    Row::new()
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .padding(Padding {
            top: 0.0,
            right: 6.0,
            bottom: 0.0,
            left: 6.0,
        })
        .push(elapsed_el)
        .push(space().width(Length::Fill))
        .push(total_el)
        .into()
}

fn standard_cover_size(width: f32, height: f32) -> f32 {
    let max_cap = if height > 420.0 { 200.0 } else { 168.0 };
    (height - 168.0).min(width - 48.0).clamp(48.0, max_cap)
}

// ---------------------------------------------------------------------------
// Mode 1: Strip mode (height <= 140.0) — mirrors Index.vue max-height: 175px
// ---------------------------------------------------------------------------

fn strip_view<'a>(ctx: MiniContext<'a>) -> Element<'a, UiMessage> {
    let dark = ctx.dark;
    let backdrop = miniplayer_ambient_backdrop(ctx.state, dark, true);
    let scrim = soft_backdrop_tint(0.24);

    let narrow = ctx.width <= 280.0;
    let show_cover = !narrow;
    let cover_size = (ctx.height - 16.0).min(ctx.width * 0.24).clamp(42.0, 96.0);

    let transport_btn_size = if narrow { 32.0 } else { 34.0 };
    let play_size = if narrow { 36.0 } else { 40.0 };
    let skip_icon_size = if narrow { 16.0 } else { 18.0 };

    let reserved_w = if show_cover {
        cover_size + 186.0
    } else {
        164.0
    };
    let text_budget = (ctx.width - reserved_w).max(52.0);
    let title_str = ellipsize_for_width(&ctx.track.title, text_budget, 15.0).into_owned();
    let artist_str = ellipsize_for_width(&ctx.artist, text_budget, 13.0).into_owned();

    let title_el = text(title_str)
        .size(15.0)
        .font(FONT_BOLD)
        .line_height(1.18_f32)
        .color(Color::WHITE)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::None);

    let mut words_col: Column<'a, UiMessage> = Column::new()
        .spacing(1.5)
        .width(Length::Fill)
        .push(title_el);

    if !artist_str.is_empty() {
        let mut artist_row: Row<'a, UiMessage> = Row::new()
            .spacing(5.0)
            .align_y(Alignment::Center)
            .width(Length::Fill);

        if ctx.offline_mode {
            artist_row = artist_row.push(icons::wifi_off(11.0, dark.accent));
        }

        artist_row = artist_row.push(
            text(artist_str)
                .size(13.0)
                .font(FONT_MEDIUM)
                .line_height(1.18_f32)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.72))
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );

        words_col = words_col.push(artist_row);
    }

    let words_box = container(words_col).width(Length::Fill).clip(true);

    let icon_white = Color::from_rgba(1.0, 1.0, 1.0, 0.88);
    let transport: Row<'a, UiMessage> = Row::new()
        .spacing(2.0)
        .align_y(Alignment::Center)
        .push(mini_icon_button(
            solid_skip_prev_glyph(skip_icon_size, icon_white),
            transport_btn_size,
            false,
            dark,
            Some(UiMessage::PreviousTrack),
        ))
        .push(mini_play_button(
            ctx.playing,
            play_size,
            Some(UiMessage::TogglePlayPause),
        ))
        .push(mini_icon_button(
            solid_skip_next_glyph(skip_icon_size, icon_white),
            transport_btn_size,
            false,
            dark,
            Some(UiMessage::NextTrack),
        ));

    let sheet_top: Row<'a, UiMessage> = Row::new()
        .spacing(8.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .push(words_box)
        .push(transport);

    let sheet: Column<'a, UiMessage> = Column::new()
        .spacing(2.0)
        .width(Length::Fill)
        .push(sheet_top)
        .push(mini_seek_bar(&ctx, 12.0));

    // Stacked vertical corner controls matching Index.vue strip `.corner { flex-direction: column; }`.
    let corner_col: Column<'a, UiMessage> = Column::new()
        .spacing(2.0)
        .align_x(Alignment::Center)
        .push(pin_window_button(ctx.pinned, 28.0, 14.0, dark))
        .push(expand_window_button(28.0, 14.0, dark));

    let mut strip_row: Row<'a, UiMessage> = Row::new()
        .spacing(10.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 6.0,
            right: 6.0,
            bottom: 6.0,
            left: 8.0,
        });

    if show_cover {
        strip_row = strip_row.push(rounded_cover_box(
            ctx.cover_handle.clone(),
            cover_size,
            10.0,
            dark,
            false,
        ));
    }

    let foreground: Element<'a, UiMessage> = strip_row
        .push(container(sheet).width(Length::Fill).center_y(Length::Fill))
        .push(corner_col)
        .into();

    let layered: Element<'a, UiMessage> = stack![backdrop, scrim, foreground]
        .width(Length::Fill)
        .height(Length::Fill)
        .into();

    root_dark_shell(layered, dark)
}

// ---------------------------------------------------------------------------
// Mode 2: Compact square mode (width <= 270.0 && height <= 270.0)
// ---------------------------------------------------------------------------

fn compact_square_view<'a>(ctx: MiniContext<'a>) -> Element<'a, UiMessage> {
    let dark = ctx.dark;

    // Edge-to-edge full-bleed cover art ("The sleeve is the window").
    let cover_layer: Element<'a, UiMessage> = if let Some(handle) = ctx.cover_handle.clone() {
        image(handle)
            .width(Length::Fill)
            .height(Length::Fill)
            .content_fit(ContentFit::Cover)
            .into()
    } else {
        let glow = miniplayer_ambient_backdrop(ctx.state, dark, true);
        let placeholder: Element<'a, UiMessage> =
            container(icons::music(48.0, dark.ink3.scale_alpha(0.55)))
                .center(Length::Fill)
                .into();
        stack![glow, placeholder]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    // Smooth dark bottom vignette scrim matching Index.vue `linear-gradient(transparent, rgb(0 0 0 / 0.8) 62%)`.
    let scrim_grad = gradient::Linear::new(Radians(std::f32::consts::PI))
        .add_stop(0.0, Color::TRANSPARENT)
        .add_stop(0.32, Color::TRANSPARENT)
        .add_stop(0.62, Color::from_rgba(0.0, 0.0, 0.0, 0.56))
        .add_stop(0.84, Color::from_rgba(0.0, 0.0, 0.0, 0.82))
        .add_stop(1.0, Color::from_rgba(0.0, 0.0, 0.0, 0.90));

    let scrim_layer: Element<'a, UiMessage> = container(space())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Gradient(Gradient::Linear(scrim_grad))),
            ..container::Style::default()
        })
        .into();

    let text_budget = (ctx.width - 32.0).max(76.0);
    let title_str = ellipsize_for_width(&ctx.track.title, text_budget, 16.5).into_owned();
    let title_el = container(
        text(title_str)
            .size(16.5)
            .font(FONT_EXTRABOLD)
            .line_height(1.18_f32)
            .color(Color::WHITE)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true);

    let mut words_col: Column<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .spacing(2.0)
        .push(title_el);

    if !ctx.artist.is_empty() && ctx.height >= 176.0 {
        let artist_str = ellipsize_for_width(&ctx.artist, text_budget, 13.0).into_owned();
        let artist_el = container(
            text(artist_str)
                .size(13.0)
                .font(FONT_MEDIUM)
                .line_height(1.18_f32)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.72))
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true);
        words_col = words_col.push(artist_el);
    }

    let control_white = Color::from_rgba(1.0, 1.0, 1.0, 0.88);
    let transport: Element<'a, UiMessage> = if ctx.width >= 216.0 {
        Row::new()
            .width(Length::Fill)
            .align_y(Alignment::Center)
            .push(mini_icon_button(
                icons::heart(
                    18.0,
                    if ctx.liked {
                        dark.accent
                    } else {
                        control_white
                    },
                )
                .into(),
                34.0,
                ctx.liked,
                dark,
                Some(UiMessage::ToggleLikeCurrent),
            ))
            .push(space().width(Length::Fill))
            .push(mini_icon_button(
                solid_skip_prev_glyph(18.5, control_white),
                34.0,
                false,
                dark,
                Some(UiMessage::PreviousTrack),
            ))
            .push(space().width(Length::Fill))
            .push(mini_play_button(
                ctx.playing,
                42.0,
                Some(UiMessage::TogglePlayPause),
            ))
            .push(space().width(Length::Fill))
            .push(mini_icon_button(
                solid_skip_next_glyph(18.5, control_white),
                34.0,
                false,
                dark,
                Some(UiMessage::NextTrack),
            ))
            .push(space().width(Length::Fill))
            .push(mute_transport_button(ctx.muted, 34.0, 18.0, dark))
            .into()
    } else {
        container(
            Row::new()
                .spacing(12.0)
                .align_y(Alignment::Center)
                .push(mini_icon_button(
                    solid_skip_prev_glyph(17.5, control_white),
                    34.0,
                    false,
                    dark,
                    Some(UiMessage::PreviousTrack),
                ))
                .push(mini_play_button(
                    ctx.playing,
                    40.0,
                    Some(UiMessage::TogglePlayPause),
                ))
                .push(mini_icon_button(
                    solid_skip_next_glyph(17.5, control_white),
                    34.0,
                    false,
                    dark,
                    Some(UiMessage::NextTrack),
                )),
        )
        .width(Length::Fill)
        .align_x(Horizontal::Center)
        .into()
    };

    let bottom_sheet: Column<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .spacing(7.0)
        .padding(Padding {
            top: 0.0,
            right: 14.0,
            bottom: 8.0,
            left: 14.0,
        })
        .push(words_col)
        .push(transport)
        .push(mini_seek_bar(&ctx, 12.0));

    let sheet_layer: Element<'a, UiMessage> = container(bottom_sheet)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Vertical::Bottom)
        .into();

    let corner_layer = top_corner_overlay(ctx.pinned, ctx.offline_mode, dark, 6.0);

    let layered: Element<'a, UiMessage> =
        stack![cover_layer, scrim_layer, sheet_layer, corner_layer]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();

    root_dark_shell(layered, dark)
}

// ---------------------------------------------------------------------------
// Mode 3: Standard card mode (320×360 / 340×380 vertical card + wide landscape)
// ---------------------------------------------------------------------------

fn standard_card_view<'a>(ctx: MiniContext<'a>) -> Element<'a, UiMessage> {
    if ctx.is_wide_card() {
        return wide_card_view(ctx);
    }

    let dark = ctx.dark;
    let backdrop = miniplayer_ambient_backdrop(ctx.state, dark, true);

    let pad_x = if ctx.width >= 300.0 { 18.0 } else { 14.0 };
    let pad_top = if ctx.width < 280.0 {
        42.0
    } else if ctx.height >= 344.0 {
        26.0
    } else {
        16.0
    };
    let pad_bottom = if ctx.height >= 344.0 { 14.0 } else { 10.0 };

    let cover_size = standard_cover_size(ctx.width, ctx.height);
    let cover_radius = if cover_size >= 110.0 { 14.0 } else { 10.0 };
    let cover_el = rounded_cover_box(
        ctx.cover_handle.clone(),
        cover_size,
        cover_radius,
        dark,
        true,
    );

    let text_budget = (ctx.width - pad_x * 2.0 - 8.0).max(110.0);
    let title_str = ellipsize_for_width(&ctx.track.title, text_budget, 17.5).into_owned();
    let artist_str = ellipsize_for_width(&ctx.artist, text_budget, 13.5).into_owned();

    let title_el = container(
        text(title_str)
            .size(17.5)
            .font(FONT_EXTRABOLD)
            .line_height(1.18_f32)
            .color(Color::WHITE)
            .align_x(Horizontal::Center)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .align_x(Horizontal::Center)
    .clip(true);

    let mut meta_col: Column<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .align_x(Alignment::Center)
        .spacing(3.0)
        .push(title_el);

    if !artist_str.is_empty() {
        let artist_el = container(
            text(artist_str)
                .size(13.5)
                .font(FONT_MEDIUM)
                .line_height(1.2_f32)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.72))
                .align_x(Horizontal::Center)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .align_x(Horizontal::Center)
        .clip(true);
        meta_col = meta_col.push(artist_el);
    }

    let icon_muted = Color::from_rgba(1.0, 1.0, 1.0, 0.86);
    let icon_bright = Color::from_rgba(1.0, 1.0, 1.0, 0.92);

    let like_btn = mini_icon_button(
        icons::heart(18.5, if ctx.liked { dark.accent } else { icon_muted }).into(),
        36.0,
        ctx.liked,
        dark,
        Some(UiMessage::ToggleLikeCurrent),
    );
    let prev_btn = mini_icon_button(
        solid_skip_prev_glyph(19.0, icon_bright),
        36.0,
        false,
        dark,
        Some(UiMessage::PreviousTrack),
    );
    let play_btn = mini_play_button(ctx.playing, 42.0, Some(UiMessage::TogglePlayPause));
    let next_btn = mini_icon_button(
        solid_skip_next_glyph(19.0, icon_bright),
        36.0,
        false,
        dark,
        Some(UiMessage::NextTrack),
    );
    let mute_btn = mute_transport_button(ctx.muted, 36.0, 18.5, dark);

    let transport_row = container(
        Row::new()
            .width(Length::Fill)
            .align_y(Alignment::Center)
            .push(like_btn)
            .push(space().width(Length::Fill))
            .push(prev_btn)
            .push(space().width(Length::Fill))
            .push(play_btn)
            .push(space().width(Length::Fill))
            .push(next_btn)
            .push(space().width(Length::Fill))
            .push(mute_btn),
    )
    .width(Length::Fill)
    .max_width(256.0);

    let seek_section: Column<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .spacing(1.0)
        .push(mini_seek_bar(&ctx, 14.0))
        .push(seek_timestamps_row(&ctx));

    let foreground: Element<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .padding(Padding {
            top: pad_top,
            right: pad_x,
            bottom: pad_bottom,
            left: pad_x,
        })
        .push(space().height(Length::FillPortion(2)))
        .push(cover_el)
        .push(space().height(Length::FillPortion(2)))
        .push(meta_col)
        .push(space().height(Length::FillPortion(1)))
        .push(transport_row)
        .push(space().height(Length::Fixed(6.0)))
        .push(seek_section)
        .into();

    let corner_layer = top_corner_overlay(ctx.pinned, ctx.offline_mode, dark, 8.0);

    let layered: Element<'a, UiMessage> = stack![backdrop, foreground, corner_layer]
        .width(Length::Fill)
        .height(Length::Fill)
        .into();

    root_dark_shell(layered, dark)
}

/// Wide horizontal card matching `miniplayer/Index.vue`
/// `@media (min-height: 176px) and (min-width: 400px) and (min-aspect-ratio: 14 / 10)`.
fn wide_card_view<'a>(ctx: MiniContext<'a>) -> Element<'a, UiMessage> {
    let dark = ctx.dark;
    let backdrop = miniplayer_ambient_backdrop(ctx.state, dark, true);
    let scrim = soft_backdrop_tint(0.18);

    let cover_size = (ctx.height - 36.0)
        .min(ctx.width * 0.42 - 24.0)
        .clamp(80.0, 260.0);
    let cover_el = rounded_cover_box(ctx.cover_handle.clone(), cover_size, 14.0, dark, true);

    let title_size = (ctx.width * 0.044).clamp(18.0, 32.0);
    let text_budget = (ctx.width - cover_size - 64.0).max(120.0);
    let title_str =
        ellipsize_for_width(&ctx.track.title, text_budget * 1.9, title_size).into_owned();
    let title_el = container(
        text(title_str)
            .size(title_size)
            .font(FONT_EXTRABOLD)
            .line_height(1.08_f32)
            .color(Color::WHITE)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .width(Length::Fill)
    .clip(true);

    let mut words_col: Column<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .spacing(4.0)
        .push(title_el);

    if !ctx.artist.is_empty() {
        let artist_str = ellipsize_for_width(&ctx.artist, text_budget, 14.5).into_owned();
        words_col = words_col.push(
            container(
                text(artist_str)
                    .size(14.5)
                    .font(FONT_MEDIUM)
                    .line_height(1.2_f32)
                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.72))
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
        );
    }

    let icon_muted = Color::from_rgba(1.0, 1.0, 1.0, 0.86);
    let icon_bright = Color::from_rgba(1.0, 1.0, 1.0, 0.92);
    let transport_gap = (ctx.width * 0.01).clamp(4.0, 8.0);

    let transport_row: Row<'a, UiMessage> = Row::new()
        .spacing(transport_gap)
        .align_y(Alignment::Center)
        .push(mini_icon_button(
            icons::heart(19.0, if ctx.liked { dark.accent } else { icon_muted }).into(),
            36.0,
            ctx.liked,
            dark,
            Some(UiMessage::ToggleLikeCurrent),
        ))
        .push(mini_icon_button(
            solid_skip_prev_glyph(19.5, icon_bright),
            36.0,
            false,
            dark,
            Some(UiMessage::PreviousTrack),
        ))
        .push(mini_play_button(
            ctx.playing,
            42.0,
            Some(UiMessage::TogglePlayPause),
        ))
        .push(mini_icon_button(
            solid_skip_next_glyph(19.5, icon_bright),
            36.0,
            false,
            dark,
            Some(UiMessage::NextTrack),
        ))
        .push(mute_transport_button(ctx.muted, 36.0, 19.0, dark));

    let seek_section: Column<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .spacing(1.0)
        .push(mini_seek_bar(&ctx, 14.0))
        .push(seek_timestamps_row(&ctx));

    let sheet_gap = (ctx.height * 0.025).clamp(8.0, 14.0);
    let sheet: Column<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .spacing(sheet_gap)
        .push(words_col)
        .push(transport_row)
        .push(seek_section);

    let content_gap = (ctx.width * 0.03).clamp(14.0, 24.0);
    let foreground: Element<'a, UiMessage> = Row::new()
        .spacing(content_gap)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 18.0,
            right: 22.0,
            bottom: 18.0,
            left: 18.0,
        })
        .push(cover_el)
        .push(container(sheet).width(Length::Fill).center_y(Length::Fill))
        .into();

    let corner_layer = top_corner_overlay(ctx.pinned, ctx.offline_mode, dark, 8.0);

    let layered: Element<'a, UiMessage> = stack![backdrop, scrim, foreground, corner_layer]
        .width(Length::Fill)
        .height(Length::Fill)
        .into();

    root_dark_shell(layered, dark)
}

// ---------------------------------------------------------------------------
// Empty state (state.player.track.is_none())
// ---------------------------------------------------------------------------

fn empty_view(
    state: &UiState,
    dark: Palette,
    height: f32,
    mode: MiniplayerMode,
) -> Element<'_, UiMessage> {
    let backdrop = miniplayer_ambient_backdrop(state, dark, false);
    let pinned = state.config.window.mini_always_on_top;

    let open_btn = button(
        text("Open YTMusic")
            .size(12.5)
            .font(FONT_SEMIBOLD)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .padding([7.0_f32, 16.0_f32])
    .on_press(UiMessage::ToggleMiniplayer)
    .style(inverted_cta_button_style(dark));

    let foreground: Element<'_, UiMessage> = if mode == MiniplayerMode::Strip {
        let icon_badge = container(icons::music(20.0, dark.ink3))
            .center_x(Length::Fixed(44.0))
            .center_y(Length::Fixed(44.0))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.08))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: border::radius(10.0),
                },
                ..container::Style::default()
            });

        let labels: Column<'_, UiMessage> = Column::new()
            .spacing(2.0)
            .width(Length::Fill)
            .push(
                text("Nothing is playing")
                    .size(14.0)
                    .font(FONT_SEMIBOLD)
                    .color(Color::WHITE)
                    .wrapping(text::Wrapping::None),
            )
            .push(
                text("Pick a track in YTMusic")
                    .size(12.0)
                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.72))
                    .wrapping(text::Wrapping::None),
            );

        Row::new()
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Alignment::Center)
            .spacing(10.0)
            .padding([8.0_f32, 10.0_f32])
            .push(icon_badge)
            .push(container(labels).width(Length::Fill).clip(true))
            .push(open_btn)
            .push(pin_window_button(pinned, 28.0, 14.0, dark))
            .into()
    } else {
        let badge_side = if mode == MiniplayerMode::CompactSquare {
            48.0
        } else {
            58.0
        };
        let icon_badge = container(icons::music(badge_side * 0.44, dark.ink3))
            .center_x(Length::Fixed(badge_side))
            .center_y(Length::Fixed(badge_side))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.08))),
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.06),
                    width: 1.0,
                    radius: border::radius(badge_side * 0.5),
                },
                ..container::Style::default()
            });

        let mut center_col: Column<'_, UiMessage> = Column::new()
            .align_x(Alignment::Center)
            .spacing(8.0)
            .push(icon_badge)
            .push(
                text("Nothing is playing")
                    .size(if mode == MiniplayerMode::CompactSquare {
                        15.0
                    } else {
                        17.0
                    })
                    .font(FONT_BOLD)
                    .color(Color::WHITE)
                    .align_x(Horizontal::Center)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            );

        if height >= 260.0 {
            center_col = center_col.push(
                text("Play a song in the main window to control it here.")
                    .size(12.5)
                    .line_height(1.35_f32)
                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.72))
                    .align_x(Horizontal::Center)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            );
        }

        center_col = center_col.push(container(open_btn).padding(Padding {
            top: 4.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));

        let corner_layer =
            top_corner_overlay(pinned, state.config.downloads.offline_mode, dark, 8.0);

        stack![
            container(center_col)
                .center(Length::Fill)
                .padding([16.0_f32, 18.0_f32]),
            corner_layer,
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    };

    let layered = stack![backdrop, foreground]
        .width(Length::Fill)
        .height(Length::Fill)
        .into();

    root_dark_shell(layered, dark)
}

fn inverted_cta_button_style(dark: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(999.0),
        };
        let bg = match status {
            button::Status::Active => Color::WHITE,
            button::Status::Hovered => Color::from_rgba(1.0, 1.0, 1.0, 0.88),
            button::Status::Pressed => Color::from_rgba(1.0, 1.0, 1.0, 0.78),
            button::Status::Disabled => Color::from_rgba(1.0, 1.0, 1.0, 0.35),
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: dark.well,
            border,
            ..button::Style::default()
        }
    }
}

// ---------------------------------------------------------------------------
// Single-line truncation helper
// ---------------------------------------------------------------------------

fn ellipsize_for_width(input: &str, max_width_px: f32, font_size: f32) -> Cow<'_, str> {
    let trimmed = input.trim();
    if trimmed.is_empty() || !max_width_px.is_finite() || max_width_px <= 0.0 || font_size <= 0.0 {
        return Cow::Borrowed(trimmed);
    }

    let char_width = |ch: char| -> f32 {
        match ch {
            'i' | 'l' | 'I' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' | ' ' | '·' => {
                font_size * 0.32
            }
            'm' | 'w' | 'M' | 'W' | '@' | '%' => font_size * 0.82,
            c if is_wide_glyph(c) => font_size * 1.0,
            c if c.is_ascii_uppercase() => font_size * 0.64,
            _ => font_size * 0.54,
        }
    };

    let total_px: f32 = trimmed.chars().map(char_width).sum();
    if total_px <= max_width_px {
        return Cow::Borrowed(trimmed);
    }

    let ellipsis_px = font_size * 0.72;
    let budget = (max_width_px - ellipsis_px).max(0.0);
    let mut used = 0.0_f32;
    let mut end_byte = 0usize;

    for (idx, ch) in trimmed.char_indices() {
        let w = char_width(ch);
        if used + w > budget && end_byte > 0 {
            break;
        }
        used += w;
        end_byte = idx + ch.len_utf8();
        if used >= budget {
            break;
        }
    }

    let prefix = trimmed[..end_byte].trim_end();
    if prefix.is_empty() {
        Cow::Borrowed("…")
    } else {
        let mut out = String::with_capacity(prefix.len() + 3);
        out.push_str(prefix);
        out.push('…');
        Cow::Owned(out)
    }
}

fn is_wide_glyph(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytmusic_core::{
        AppearanceScheme, DownloadedTrack, Link, PlaybackState, RepeatMode, Thumbnail, VideoType,
    };

    fn sample_track() -> Track {
        Track {
            id: "vid123".to_owned(),
            title: "Midnight Resonance (Extended Album Version)".to_owned(),
            author: "Fallback Author".to_owned(),
            artists: vec![
                Link {
                    text: "Solaris".to_owned(),
                    browse: None,
                },
                Link {
                    text: "Echoes".to_owned(),
                    browse: None,
                },
            ],
            album: Some(Link {
                text: "Nocturne".to_owned(),
                browse: None,
            }),
            channel_id: None,
            duration_seconds: 245,
            thumbnails: vec![
                Thumbnail {
                    url: "https://example.invalid/small.jpg".to_owned(),
                    width: 120,
                    height: 120,
                },
                Thumbnail {
                    url: "https://example.invalid/medium.jpg".to_owned(),
                    width: 360,
                    height: 360,
                },
                Thumbnail {
                    url: "https://example.invalid/large.jpg".to_owned(),
                    width: 720,
                    height: 720,
                },
            ],
            like_status: LikeStatus::Indifferent,
            video_type: VideoType::MusicAudio,
            is_live: false,
            local_path: None,
            local_cover_path: None,
            playlist_id: None,
        }
    }

    #[test]
    fn mode_selection_matches_responsive_breakpoints() {
        // Strip mode takes precedence whenever height <= 140.0
        assert_eq!(
            MiniplayerMode::from_size(460.0, 96.0),
            MiniplayerMode::Strip
        );
        assert_eq!(
            MiniplayerMode::from_size(360.0, 140.0),
            MiniplayerMode::Strip
        );
        assert_eq!(
            MiniplayerMode::from_size(240.0, 120.0),
            MiniplayerMode::Strip
        );

        // Compact square mode when width <= 270.0 && height <= 270.0 (and height > 140.0)
        assert_eq!(
            MiniplayerMode::from_size(240.0, 240.0),
            MiniplayerMode::CompactSquare
        );
        assert_eq!(
            MiniplayerMode::from_size(270.0, 270.0),
            MiniplayerMode::CompactSquare
        );
        assert_eq!(
            MiniplayerMode::from_size(200.0, 160.0),
            MiniplayerMode::CompactSquare
        );

        // Standard card mode otherwise (including defaults and non-finite inputs)
        assert_eq!(
            MiniplayerMode::from_size(320.0, 360.0),
            MiniplayerMode::StandardCard
        );
        assert_eq!(
            MiniplayerMode::from_size(320.0, 320.0),
            MiniplayerMode::StandardCard
        );
        assert_eq!(
            MiniplayerMode::from_size(260.0, 300.0),
            MiniplayerMode::StandardCard
        );
        assert_eq!(
            MiniplayerMode::from_size(f32::NAN, -10.0),
            MiniplayerMode::StandardCard
        );
    }

    #[test]
    fn miniplayer_always_forces_dark_palette_even_in_light_mode() {
        let seed = Seed {
            hue: 210.0,
            chroma: 0.16,
            vivid: true,
        };
        let mut state = UiState {
            track_seed: seed,
            system_dark: false,
            palette: Palette::build(seed, false),
            ..UiState::default()
        };
        state.config.appearance.scheme = AppearanceScheme::Light;
        state.config.appearance.colour_from_artwork = true;

        assert!(!state.palette.dark);
        let dark = forced_dark_palette(&state);
        assert!(dark.dark);
        assert_eq!(dark, Palette::forced_dark(seed));

        state.config.appearance.colour_from_artwork = false;
        let neutral_dark = forced_dark_palette(&state);
        assert!(neutral_dark.dark);
        assert_eq!(neutral_dark, Palette::forced_dark(Seed::DEFAULT));
    }

    #[test]
    fn ambient_glow_triad_is_luminous_and_never_pitch_black() {
        let seed = Seed {
            hue: 18.0,
            chroma: 0.16,
            vivid: true,
        };
        let mut state = UiState {
            track_seed: seed,
            ..UiState::default()
        };
        state.config.appearance.colour_from_artwork = true;
        let dark = forced_dark_palette(&state);
        let triad = miniplayer_glow_triad(&state, dark, true);
        let peak_ch = triad[0][0].max(triad[0][1]).max(triad[0][2]);
        assert!(
            peak_ch >= 0.45,
            "chromatic ambient glow should be luminous, got peak {peak_ch}"
        );

        let idle = miniplayer_glow_triad(&state, dark, false);
        let idle_peak = idle[0][0].max(idle[0][1]).max(idle[0][2]);
        assert!(
            idle_peak >= 0.12,
            "idle glow should remain softly illuminated, got {idle_peak}"
        );
    }

    #[test]
    fn local_cover_art_takes_priority_over_remote_thumbnails() {
        let mut track = sample_track();
        assert_eq!(
            resolve_track_cover_source(&track),
            Some("https://example.invalid/medium.jpg")
        );

        // Blank local path falls back cleanly to best_thumbnail(&track.thumbnails, 320)
        track.local_cover_path = Some("   ".to_owned());
        assert_eq!(
            resolve_track_cover_source(&track),
            Some("https://example.invalid/medium.jpg")
        );

        // Non-empty local_cover_path wins immediately
        track.local_cover_path = Some("/offline/covers/vid123.jpg".to_owned());
        assert_eq!(
            resolve_track_cover_source(&track),
            Some("/offline/covers/vid123.jpg")
        );

        // Cached local cover resolves ahead of cached remote thumbnail
        let mut state = UiState::default();
        state.images.insert(
            "/offline/covers/vid123.jpg".to_owned(),
            image::Handle::from_rgba(1, 1, vec![10, 20, 30, 255]),
        );
        state.images.insert(
            "https://example.invalid/medium.jpg".to_owned(),
            image::Handle::from_rgba(1, 1, vec![200, 200, 200, 255]),
        );
        assert!(resolve_track_cover_handle(&track, &state).is_some());

        // Download registry fallback also works when track.local_cover_path is None
        track.local_cover_path = None;
        state.images.insert(
            "covers/dl_vid123.jpg".to_owned(),
            image::Handle::from_rgba(1, 1, vec![40, 50, 60, 255]),
        );
        state.downloads.tracks.insert(
            "vid123".to_owned(),
            DownloadedTrack {
                video_id: "vid123".to_owned(),
                title: track.title.clone(),
                artists: track.artists.clone(),
                album: track.album.clone(),
                duration_seconds: 245,
                duration_text: "4:05".to_owned(),
                file: "vid123.opus".to_owned(),
                cover: Some("covers/dl_vid123.jpg".to_owned()),
                size_bytes: 1024,
                format: "opus".to_owned(),
                bitrate_kbps: Some(160),
                added_at_ms: 0,
                collection_ids: Vec::new(),
            },
        );
        assert!(resolve_track_cover_handle(&track, &state).is_some());
    }

    #[test]
    fn standard_cover_size_hits_168_at_default_card_and_avoids_clipping() {
        assert_eq!(standard_cover_size(320.0, 360.0), 168.0);
        assert_eq!(standard_cover_size(340.0, 380.0), 168.0);
        let compact_card_cover = standard_cover_size(320.0, 320.0);
        assert!((48.0..=168.0).contains(&compact_card_cover));
        assert!(compact_card_cover <= 320.0 - 160.0);
    }

    #[test]
    fn ellipsize_handles_long_ascii_and_unicode_safely() {
        assert_eq!(ellipsize_for_width("Short", 200.0, 14.0), "Short");
        let truncated = ellipsize_for_width(
            "An Extraordinarily Long Track Title That Must Truncate Cleanly",
            120.0,
            14.0,
        );
        assert!(truncated.ends_with('…'));
        assert!(truncated.len() < 40);

        let cjk = ellipsize_for_width("日本語のとても長い曲のタイトルテスト文字列", 80.0, 14.0);
        assert!(cjk.ends_with('…'));
    }

    #[test]
    fn miniplayer_view_builds_cleanly_across_all_modes_and_states() {
        let mut state = UiState::default();
        state.config.appearance.scheme = AppearanceScheme::Light;
        state.palette = Palette::build(Seed::DEFAULT, false);

        // Empty state across all 3 sizes
        for size in [(420.0, 100.0), (240.0, 240.0), (320.0, 360.0)] {
            state.miniplayer_size = size;
            let _view = miniplayer_view(&state);
        }

        // Active track across Strip, CompactSquare, StandardCard (portrait & wide),
        // repeat/mute/pin/offline states, and live stream
        let mut track = sample_track();
        track.local_cover_path = Some("/offline/vid123.jpg".to_owned());
        state.images.insert(
            "/offline/vid123.jpg".to_owned(),
            image::Handle::from_rgba(2, 2, vec![128; 16]),
        );
        state.player.track = Some(track);
        state.player.state = PlaybackState::Playing;
        state.player.position_secs = 64.0;
        state.player.duration_secs = 245.0;
        state
            .like_overrides
            .insert("vid123".to_owned(), LikeStatus::Like);

        for size in [
            (440.0, 96.0),
            (260.0, 96.0),
            (240.0, 240.0),
            (196.0, 196.0),
            (320.0, 360.0),
            (340.0, 380.0),
            (320.0, 320.0),
            (520.0, 260.0),
        ] {
            state.miniplayer_size = size;
            for repeat in [RepeatMode::None, RepeatMode::All, RepeatMode::One] {
                state.player.repeat = repeat;
                state.player.muted = repeat == RepeatMode::All;
                state.config.window.mini_always_on_top = repeat != RepeatMode::None;
                state.config.downloads.offline_mode = repeat == RepeatMode::One;
                let _view = miniplayer_view(&state);
            }
        }

        if let Some(t) = state.player.track.as_mut() {
            t.is_live = true;
        }
        state.miniplayer_size = (340.0, 380.0);
        let _live_view = miniplayer_view(&state);
    }
}

//! Floating Miniplayer second-window view for `ytmusic-ui`.
//!
//! Renders an always-dark, artwork-tinted miniplayer window that adapts
//! seamlessly across three responsive layouts based on `state.miniplayer_size`:
//!
//! - [`MiniplayerMode::Strip`] (`height <= 140.0`): sleek horizontal transport bar
//!   with `GlowShader` ambient backdrop, 64×64 rounded artwork, truncated metadata,
//!   compact transport controls, thin bottom seek bar, and window controls.
//! - [`MiniplayerMode::CompactSquare`] (`width <= 270.0 && height <= 270.0`):
//!   full-bleed square cover art layered via `stack!` beneath a dark translucent
//!   scrim, floating top-right pin & expand buttons, and bottom transport + seek bar.
//! - [`MiniplayerMode::StandardCard`] (default, e.g. `320×360`): `GlowShader`
//!   living ambient backdrop, top status bar (always-on-top pin badge,
//!   `"Miniplayer"` / offline badge, expand/close button), centered `160×160`
//!   rounded cover art, bold centered title & artist, seek bar with elapsed/total
//!   timestamps, and full 5-button transport row (Like, Prev, Play/Pause, Next, Repeat).

use std::borrow::Cow;
use std::path::Path;

use iced::alignment::Horizontal;
use iced::widget::{Column, Row, button, container, image, space, stack, text};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Font, Gradient, Length, Padding,
    Radians, Shadow, Theme, Vector, border, font, gradient,
};
use ytmusic_core::{LikeStatus, RepeatMode, Track, best_thumbnail, clock};

use crate::icons;
use crate::shaders::{GlowShader, color_to_f32, glow_widget};
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette, Seed};
use crate::widgets::controls::{SeekBarProps, icon_button, play_disc_button, seek_bar};
use crate::widgets::media::playing_bars;

const STRIP_MAX_HEIGHT: f32 = 140.0;
const COMPACT_MAX_WIDTH: f32 = 270.0;
const COMPACT_MAX_HEIGHT: f32 = 270.0;

const DEFAULT_MINI_WIDTH: f32 = 320.0;
const DEFAULT_MINI_HEIGHT: f32 = 360.0;

const FONT_MEDIUM: Font = Font {
    weight: font::Weight::Medium,
    ..Font::DEFAULT
};

const FONT_SEMIBOLD: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};

const FONT_BOLD: Font = Font {
    weight: font::Weight::Bold,
    ..Font::DEFAULT
};

/// Responsive layout variant selected from `state.miniplayer_size`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiniplayerMode {
    /// Wide horizontal bar (`height <= 140.0`).
    Strip,
    /// Full-bleed square artwork overlay (`width <= 270.0 && height <= 270.0`).
    CompactSquare,
    /// Standard vertical card (default, e.g. `320×360`).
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
/// Always uses a forced dark OKLCH palette (`Palette::forced_dark`) so dark
/// glass controls, artwork scrims, and ambient glow stay crisp and legible
/// even while the main application window is in Light Mode.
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
    offline_mode: bool,
    is_local: bool,
}

impl<'a> MiniContext<'a> {
    fn new(state: &'a UiState, track: &'a Track, dark: Palette, width: f32, height: f32) -> Self {
        let duration_secs = effective_duration_secs(state, track);
        let position_secs = state.effective_position();
        let seek_disabled = track.is_live || duration_secs <= 0.0;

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
            offline_mode: state.config.downloads.offline_mode,
            is_local: state.player.is_local
                || track.local_path.is_some()
                || state.is_track_downloaded(&track.id),
        }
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

fn miniplayer_glow_backdrop(
    state: &UiState,
    dark: Palette,
    has_track: bool,
) -> Element<'_, UiMessage> {
    let intensity = if !has_track {
        0.28
    } else if state.config.appearance.colour_from_artwork {
        0.85
    } else {
        0.35
    };

    glow_widget(GlowShader {
        well: color_to_f32(dark.well),
        colors: [
            color_to_f32(dark.glow[0]),
            color_to_f32(dark.glow[1]),
            color_to_f32(dark.glow[2]),
        ],
        intensity,
        dark: true,
        time: state.anim_time,
    })
}

fn root_dark_shell<'a>(content: Element<'a, UiMessage>, dark: Palette) -> Element<'a, UiMessage> {
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true)
        .style(move |_theme: &Theme| container::Style {
            text_color: Some(dark.ink),
            background: Some(Background::Color(dark.well)),
            ..container::Style::default()
        })
        .into()
}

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
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.46),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 26.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.30),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        }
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
                background: Some(Background::Color(dark.raise)),
                border: Border {
                    color: dark.border_strong.scale_alpha(0.55),
                    width: 1.0,
                    radius: border::radius(corner),
                },
                shadow,
                ..container::Style::default()
            })
            .into()
    } else {
        let glyph_size = (side * 0.36).clamp(16.0, 56.0);
        container(icons::music(glyph_size, dark.ink3))
            .center_x(Length::Fixed(side))
            .center_y(Length::Fixed(side))
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(dark.raise)),
                border: Border {
                    color: dark.border,
                    width: 1.0,
                    radius: border::radius(corner),
                },
                shadow,
                ..container::Style::default()
            })
            .into()
    }
}

fn pin_window_button<'a>(
    pinned: bool,
    size: f32,
    icon_size: f32,
    dark: Palette,
    over_scrim: bool,
) -> Element<'a, UiMessage> {
    let glyph: Element<'a, UiMessage> = if pinned {
        icons::pin(icon_size, dark.accent).into()
    } else {
        let muted = if over_scrim {
            dark.ink.scale_alpha(0.84)
        } else {
            dark.ink2
        };
        icons::pin_off(icon_size, muted).into()
    };

    if over_scrim {
        scrim_icon_button(
            glyph,
            size,
            pinned,
            dark,
            Some(UiMessage::ToggleMiniplayerAlwaysOnTop),
        )
    } else {
        icon_button(
            glyph,
            size,
            pinned,
            dark,
            Some(UiMessage::ToggleMiniplayerAlwaysOnTop),
        )
    }
}

fn expand_window_button<'a>(
    size: f32,
    icon_size: f32,
    dark: Palette,
    over_scrim: bool,
) -> Element<'a, UiMessage> {
    let color = if over_scrim { dark.ink } else { dark.ink2 };
    let glyph: Element<'a, UiMessage> = icons::maximize(icon_size, color).into();

    if over_scrim {
        scrim_icon_button(glyph, size, false, dark, Some(UiMessage::ToggleMiniplayer))
    } else {
        icon_button(glyph, size, false, dark, Some(UiMessage::ToggleMiniplayer))
    }
}

fn scrim_icon_button<'a>(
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
            let radius = border::radius(999.0);
            if active {
                let (bg, border_c) = match status {
                    button::Status::Active => (
                        Color::from_rgba(0.05, 0.05, 0.08, 0.74),
                        dark.accent.scale_alpha(0.68),
                    ),
                    button::Status::Hovered => (
                        Color::from_rgba(0.10, 0.10, 0.15, 0.86),
                        dark.accent_hover.scale_alpha(0.88),
                    ),
                    button::Status::Pressed => (
                        Color::from_rgba(0.04, 0.04, 0.06, 0.92),
                        dark.accent.scale_alpha(0.88),
                    ),
                    button::Status::Disabled => (
                        Color::from_rgba(0.05, 0.05, 0.08, 0.42),
                        dark.accent.scale_alpha(0.28),
                    ),
                };
                button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: dark.accent,
                    border: Border {
                        color: border_c,
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                }
            } else {
                let (bg, border_c, text_c) = match status {
                    button::Status::Active => (
                        Color::from_rgba(0.05, 0.05, 0.08, 0.58),
                        Color::from_rgba(1.0, 1.0, 1.0, 0.16),
                        dark.ink,
                    ),
                    button::Status::Hovered => (
                        Color::from_rgba(0.11, 0.11, 0.15, 0.80),
                        Color::from_rgba(1.0, 1.0, 1.0, 0.28),
                        dark.ink,
                    ),
                    button::Status::Pressed => (
                        Color::from_rgba(0.04, 0.04, 0.06, 0.90),
                        Color::from_rgba(1.0, 1.0, 1.0, 0.22),
                        dark.ink,
                    ),
                    button::Status::Disabled => (
                        Color::from_rgba(0.05, 0.05, 0.08, 0.30),
                        Color::from_rgba(1.0, 1.0, 1.0, 0.06),
                        dark.ink3.scale_alpha(0.45),
                    ),
                };
                button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: text_c,
                    border: Border {
                        color: border_c,
                        width: 1.0,
                        radius,
                    },
                    ..button::Style::default()
                }
            }
        })
        .into()
}

fn mini_seek_bar<'a>(ctx: &MiniContext<'a>, height: f32) -> Element<'a, UiMessage> {
    seek_bar(
        SeekBarProps {
            position_secs: ctx.position_secs,
            duration_secs: ctx.duration_secs,
            disabled: ctx.seek_disabled,
            loop_a: ctx.state.sound.loop_a,
            loop_b: ctx.state.sound.loop_b,
            show_hover_time: true,
            height,
            palette: ctx.dark,
        },
        UiMessage::ScrubPreview,
        UiMessage::SeekCommit,
    )
}

fn standard_cover_size(width: f32, height: f32) -> f32 {
    let max_cap = if height > 390.0 { 200.0 } else { 160.0 };
    (height - 168.0).min(width - 48.0).clamp(48.0, max_cap)
}

// ---------------------------------------------------------------------------
// Mode 1: Strip mode (height <= 140.0)
// ---------------------------------------------------------------------------

fn strip_view<'a>(ctx: MiniContext<'a>) -> Element<'a, UiMessage> {
    let dark = ctx.dark;
    let backdrop = miniplayer_glow_backdrop(ctx.state, dark, true);

    let cover_size = (ctx.height - 24.0).clamp(44.0, 64.0);
    let cover_el = rounded_cover_box(ctx.cover_handle.clone(), cover_size, 8.0, dark, false);

    let text_budget = (ctx.width - cover_size - 208.0).max(48.0);
    let title_str = ellipsize_for_width(&ctx.track.title, text_budget, 13.5).into_owned();
    let artist_str = ellipsize_for_width(&ctx.artist, text_budget, 11.5).into_owned();

    let title_el = text(title_str)
        .size(13.5)
        .font(FONT_SEMIBOLD)
        .line_height(1.2_f32)
        .color(dark.ink)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::None);

    let mut meta_col: Column<'a, UiMessage> = Column::new()
        .spacing(2.0)
        .width(Length::Fill)
        .push(title_el);

    if !artist_str.is_empty() {
        let mut artist_row: Row<'a, UiMessage> = Row::new()
            .spacing(5.0)
            .align_y(Alignment::Center)
            .width(Length::Fill);

        if ctx.offline_mode {
            artist_row = artist_row.push(icons::wifi_off(10.5, dark.accent));
        } else if ctx.is_local {
            artist_row = artist_row.push(icons::check_circle(10.5, dark.success));
        }

        artist_row = artist_row.push(
            text(artist_str)
                .size(11.5)
                .font(FONT_MEDIUM)
                .line_height(1.2_f32)
                .color(dark.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );

        meta_col = meta_col.push(artist_row);
    }

    let meta_box = container(meta_col).width(Length::Fill).clip(true);

    let transport: Row<'a, UiMessage> = Row::new()
        .spacing(4.0)
        .align_y(Alignment::Center)
        .push(icon_button(
            icons::skip_back(15.0, dark.ink).into(),
            28.0,
            false,
            dark,
            Some(UiMessage::PreviousTrack),
        ))
        .push(play_disc_button(
            ctx.playing,
            34.0,
            dark,
            Some(UiMessage::TogglePlayPause),
        ))
        .push(icon_button(
            icons::skip_forward(15.0, dark.ink).into(),
            28.0,
            false,
            dark,
            Some(UiMessage::NextTrack),
        ));

    let divider = container(space())
        .width(Length::Fixed(1.0))
        .height(Length::Fixed(20.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(dark.border_strong)),
            ..container::Style::default()
        });

    let utility: Row<'a, UiMessage> = Row::new()
        .spacing(2.0)
        .align_y(Alignment::Center)
        .push(pin_window_button(ctx.pinned, 26.0, 13.0, dark, false))
        .push(expand_window_button(26.0, 13.0, dark, false));

    let main_row: Row<'a, UiMessage> = Row::new()
        .spacing(10.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 6.0,
            right: 10.0,
            bottom: 2.0,
            left: 10.0,
        })
        .push(cover_el)
        .push(meta_box)
        .push(transport)
        .push(divider)
        .push(utility);

    let seek_strip = container(mini_seek_bar(&ctx, 12.0))
        .width(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: 6.0,
            bottom: 4.0,
            left: 6.0,
        });

    let foreground: Element<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .push(main_row)
        .push(seek_strip)
        .into();

    let layered: Element<'a, UiMessage> = stack![backdrop, foreground]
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

    let cover_layer: Element<'a, UiMessage> = if let Some(handle) = ctx.cover_handle.clone() {
        image(handle)
            .width(Length::Fill)
            .height(Length::Fill)
            .content_fit(ContentFit::Cover)
            .into()
    } else {
        let glow = miniplayer_glow_backdrop(ctx.state, dark, true);
        let placeholder: Element<'a, UiMessage> =
            container(icons::music(48.0, dark.ink3.scale_alpha(0.55)))
                .center(Length::Fill)
                .into();
        stack![glow, placeholder]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    let scrim_grad = gradient::Linear::new(Radians(std::f32::consts::PI))
        .add_stop(0.0, Color::from_rgba(0.03, 0.03, 0.05, 0.56))
        .add_stop(0.24, Color::from_rgba(0.03, 0.03, 0.05, 0.08))
        .add_stop(0.44, Color::from_rgba(0.03, 0.03, 0.05, 0.0))
        .add_stop(0.68, Color::from_rgba(0.03, 0.03, 0.05, 0.68))
        .add_stop(1.0, Color::from_rgba(0.03, 0.03, 0.05, 0.94));

    let scrim_layer: Element<'a, UiMessage> = container(space())
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Gradient(Gradient::Linear(scrim_grad))),
            ..container::Style::default()
        })
        .into();

    let mut top_row: Row<'a, UiMessage> = Row::new()
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .spacing(6.0);

    if ctx.offline_mode || ctx.is_local {
        let badge_icon = if ctx.offline_mode {
            icons::wifi_off(11.0, dark.accent)
        } else {
            icons::check_circle(11.0, dark.success)
        };
        let offline_dot = container(badge_icon)
            .center_x(Length::Fixed(24.0))
            .center_y(Length::Fixed(24.0))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.05, 0.05, 0.08, 0.62))),
                border: Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
                    width: 1.0,
                    radius: border::radius(999.0),
                },
                ..container::Style::default()
            });
        top_row = top_row.push(offline_dot);
    }

    top_row = top_row
        .push(space().width(Length::Fill))
        .push(pin_window_button(ctx.pinned, 28.0, 13.0, dark, true))
        .push(expand_window_button(28.0, 13.0, dark, true));

    let text_budget = (ctx.width - 24.0).max(76.0);
    let title_str = ellipsize_for_width(&ctx.track.title, text_budget, 13.5).into_owned();
    let title_el = container(
        text(title_str)
            .size(13.5)
            .font(FONT_BOLD)
            .line_height(1.2_f32)
            .color(dark.ink)
            .align_x(Horizontal::Center)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    )
    .width(Length::Fill)
    .align_x(Horizontal::Center)
    .clip(true);

    let mut bottom_col: Column<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .align_x(Alignment::Center)
        .spacing(4.0)
        .push(title_el);

    if !ctx.artist.is_empty() && ctx.height >= 200.0 {
        let artist_str = ellipsize_for_width(&ctx.artist, text_budget, 11.5).into_owned();
        let artist_el = container(
            text(artist_str)
                .size(11.5)
                .font(FONT_MEDIUM)
                .line_height(1.2_f32)
                .color(dark.ink2)
                .align_x(Horizontal::Center)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .align_x(Horizontal::Center)
        .clip(true);
        bottom_col = bottom_col.push(artist_el);
    }

    let transport: Row<'a, UiMessage> = Row::new()
        .spacing(12.0)
        .align_y(Alignment::Center)
        .push(icon_button(
            icons::skip_back(16.0, dark.ink).into(),
            32.0,
            false,
            dark,
            Some(UiMessage::PreviousTrack),
        ))
        .push(play_disc_button(
            ctx.playing,
            40.0,
            dark,
            Some(UiMessage::TogglePlayPause),
        ))
        .push(icon_button(
            icons::skip_forward(16.0, dark.ink).into(),
            32.0,
            false,
            dark,
            Some(UiMessage::NextTrack),
        ));

    bottom_col = bottom_col
        .push(container(transport).padding(Padding {
            top: 2.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }))
        .push(mini_seek_bar(&ctx, 14.0));

    let overlay_controls: Element<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 10.0,
            right: 10.0,
            bottom: 8.0,
            left: 10.0,
        })
        .push(top_row)
        .push(space().height(Length::Fill))
        .push(bottom_col)
        .into();

    let layered: Element<'a, UiMessage> = stack![cover_layer, scrim_layer, overlay_controls]
        .width(Length::Fill)
        .height(Length::Fill)
        .into();

    root_dark_shell(layered, dark)
}

// ---------------------------------------------------------------------------
// Mode 3: Standard card mode (default, e.g. 320x360)
// ---------------------------------------------------------------------------

fn standard_card_view<'a>(ctx: MiniContext<'a>) -> Element<'a, UiMessage> {
    let dark = ctx.dark;
    let backdrop = miniplayer_glow_backdrop(ctx.state, dark, true);

    let pad_y = if ctx.height >= 344.0 { 12.0 } else { 8.0 };
    let pad_x = if ctx.width >= 300.0 { 16.0 } else { 12.0 };
    let cover_size = standard_cover_size(ctx.width, ctx.height);
    let cover_radius = if cover_size >= 120.0 { 14.0 } else { 10.0 };

    let top_row: Row<'a, UiMessage> = Row::new()
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .spacing(8.0)
        .push(pin_window_button(ctx.pinned, 28.0, 13.5, dark, false))
        .push(space().width(Length::Fill))
        .push(standard_status_badge(&ctx))
        .push(space().width(Length::Fill))
        .push(expand_window_button(28.0, 13.5, dark, false));

    let cover_el = rounded_cover_box(
        ctx.cover_handle.clone(),
        cover_size,
        cover_radius,
        dark,
        true,
    );

    let text_budget = (ctx.width - pad_x * 2.0 - 8.0).max(110.0);
    let title_str = ellipsize_for_width(&ctx.track.title, text_budget, 15.0).into_owned();
    let artist_str = ellipsize_for_width(&ctx.artist, text_budget, 12.5).into_owned();

    let title_el = container(
        text(title_str)
            .size(15.0)
            .font(FONT_BOLD)
            .line_height(1.2_f32)
            .color(dark.ink)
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
                .size(12.5)
                .font(FONT_MEDIUM)
                .line_height(1.2_f32)
                .color(dark.ink2)
                .align_x(Horizontal::Center)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .align_x(Horizontal::Center)
        .clip(true);
        meta_col = meta_col.push(artist_el);
    }

    let elapsed_el = text(clock(ctx.position_secs))
        .size(10.5)
        .font(Font::MONOSPACE)
        .color(dark.ink3);

    let total_el = if ctx.track.is_live {
        text("LIVE").size(10.5).font(FONT_BOLD).color(dark.danger)
    } else {
        text(clock(ctx.duration_secs))
            .size(10.5)
            .font(Font::MONOSPACE)
            .color(dark.ink3)
    };

    let timestamps: Row<'a, UiMessage> = Row::new()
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
        .push(total_el);

    let seek_section: Column<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .spacing(1.0)
        .push(mini_seek_bar(&ctx, 18.0))
        .push(timestamps);

    let liked = ctx
        .state
        .effective_like(&ctx.track.id, ctx.track.like_status)
        == LikeStatus::Like;
    let like_btn = icon_button(
        icons::heart(15.0, if liked { dark.accent } else { dark.ink2 }).into(),
        32.0,
        liked,
        dark,
        Some(UiMessage::ToggleLikeCurrent),
    );

    let prev_btn = icon_button(
        icons::skip_back(17.0, dark.ink).into(),
        34.0,
        false,
        dark,
        Some(UiMessage::PreviousTrack),
    );

    let play_btn = play_disc_button(ctx.playing, 42.0, dark, Some(UiMessage::TogglePlayPause));

    let next_btn = icon_button(
        icons::skip_forward(17.0, dark.ink).into(),
        34.0,
        false,
        dark,
        Some(UiMessage::NextTrack),
    );

    let repeat = ctx.state.player.repeat;
    let repeat_active = repeat != RepeatMode::None;
    let repeat_color = if repeat_active {
        dark.accent
    } else {
        dark.ink2
    };
    let repeat_glyph: Element<'a, UiMessage> = match repeat {
        RepeatMode::One => icons::repeat_one(15.0, repeat_color).into(),
        RepeatMode::None | RepeatMode::All => icons::repeat(15.0, repeat_color).into(),
    };
    let repeat_btn = icon_button(
        repeat_glyph,
        32.0,
        repeat_active,
        dark,
        Some(UiMessage::CycleRepeat),
    );

    let transport_gap = if ctx.width < 268.0 { 4.0 } else { 10.0 };
    let transport_row: Row<'a, UiMessage> = Row::new()
        .spacing(transport_gap)
        .align_y(Alignment::Center)
        .push(like_btn)
        .push(prev_btn)
        .push(play_btn)
        .push(next_btn)
        .push(repeat_btn);

    let foreground: Element<'a, UiMessage> = Column::new()
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .padding([pad_y, pad_x])
        .push(top_row)
        .push(space().height(Length::FillPortion(2)))
        .push(cover_el)
        .push(space().height(Length::FillPortion(2)))
        .push(meta_col)
        .push(space().height(Length::FillPortion(1)))
        .push(seek_section)
        .push(space().height(Length::Fixed(4.0)))
        .push(transport_row)
        .into();

    let layered: Element<'a, UiMessage> = stack![backdrop, foreground]
        .width(Length::Fill)
        .height(Length::Fill)
        .into();

    root_dark_shell(layered, dark)
}

fn standard_status_badge<'a>(ctx: &MiniContext<'a>) -> Element<'a, UiMessage> {
    let dark = ctx.dark;

    let (lead, label_text, label_color, border_color): (
        Element<'a, UiMessage>,
        &'static str,
        Color,
        Color,
    ) = if ctx.offline_mode {
        (
            icons::wifi_off(11.0, dark.accent).into(),
            "Offline",
            dark.accent,
            dark.accent.scale_alpha(0.32),
        )
    } else if ctx.is_local {
        (
            icons::check_circle(11.0, dark.success).into(),
            "Offline",
            dark.success,
            dark.success.scale_alpha(0.32),
        )
    } else {
        let lead_el: Element<'a, UiMessage> = if ctx.playing {
            playing_bars(ctx.state.anim_time, true, dark.accent, 11.0)
        } else {
            icons::pip(11.0, dark.ink2).into()
        };
        (lead_el, "Miniplayer", dark.ink2, dark.border)
    };

    let pill_content: Row<'a, UiMessage> = Row::new()
        .spacing(6.0)
        .align_y(Alignment::Center)
        .push(lead)
        .push(
            text(label_text)
                .size(11.0)
                .font(FONT_SEMIBOLD)
                .color(label_color)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );

    container(pill_content)
        .padding([4.0_f32, 10.0_f32])
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(dark.surface.scale_alpha(0.72))),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: border::radius(999.0),
            },
            ..container::Style::default()
        })
        .into()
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
    let backdrop = miniplayer_glow_backdrop(state, dark, false);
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
    .style(theme::accent_button_style(dark));

    let foreground: Element<'_, UiMessage> = if mode == MiniplayerMode::Strip {
        let icon_badge = container(icons::music(20.0, dark.ink3))
            .center_x(Length::Fixed(44.0))
            .center_y(Length::Fixed(44.0))
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(dark.raise)),
                border: Border {
                    color: dark.border,
                    width: 1.0,
                    radius: border::radius(10.0),
                },
                ..container::Style::default()
            });

        let labels: Column<'_, UiMessage> = Column::new()
            .spacing(2.0)
            .width(Length::Fill)
            .push(
                text("Nothing playing")
                    .size(13.5)
                    .font(FONT_SEMIBOLD)
                    .color(dark.ink)
                    .wrapping(text::Wrapping::None),
            )
            .push(
                text("Pick a track in YTMusic")
                    .size(11.5)
                    .color(dark.ink2)
                    .wrapping(text::Wrapping::None),
            );

        Row::new()
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(Alignment::Center)
            .spacing(10.0)
            .padding([8.0_f32, 12.0_f32])
            .push(icon_badge)
            .push(container(labels).width(Length::Fill).clip(true))
            .push(open_btn)
            .push(pin_window_button(pinned, 28.0, 13.0, dark, false))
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
                background: Some(Background::Color(dark.raise)),
                border: Border {
                    color: dark.border,
                    width: 1.0,
                    radius: border::radius(badge_side * 0.5),
                },
                ..container::Style::default()
            });

        let top_bar: Row<'_, UiMessage> = Row::new()
            .width(Length::Fill)
            .align_y(Alignment::Center)
            .spacing(6.0)
            .push(pin_window_button(pinned, 28.0, 13.0, dark, false))
            .push(space().width(Length::Fill))
            .push(expand_window_button(28.0, 13.0, dark, false));

        let mut center_col: Column<'_, UiMessage> = Column::new()
            .align_x(Alignment::Center)
            .spacing(8.0)
            .push(icon_badge)
            .push(
                text("Nothing playing")
                    .size(if mode == MiniplayerMode::CompactSquare {
                        14.5
                    } else {
                        16.5
                    })
                    .font(FONT_BOLD)
                    .color(dark.ink)
                    .align_x(Horizontal::Center)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            );

        if height >= 260.0 {
            center_col = center_col.push(
                text("Play a song in the main window to control it here.")
                    .size(12.0)
                    .line_height(1.35_f32)
                    .color(dark.ink2)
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

        Column::new()
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .padding(12.0)
            .push(top_bar)
            .push(
                container(center_col)
                    .center(Length::Fill)
                    .padding([0.0_f32, 8.0_f32]),
            )
            .into()
    };

    let layered = stack![backdrop, foreground]
        .width(Length::Fill)
        .height(Length::Fill)
        .into();

    root_dark_shell(layered, dark)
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
        AppearanceScheme, DownloadedTrack, Link, PlaybackState, Thumbnail, VideoType,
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
    fn standard_cover_size_hits_160_at_default_card_and_avoids_clipping() {
        assert_eq!(standard_cover_size(320.0, 360.0), 160.0);
        let compact_card_cover = standard_cover_size(320.0, 320.0);
        assert!((48.0..=160.0).contains(&compact_card_cover));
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

        // Active track across all 3 modes, repeat modes, offline/local, and live stream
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
            (240.0, 240.0),
            (320.0, 360.0),
            (320.0, 320.0),
        ] {
            state.miniplayer_size = size;
            for repeat in [RepeatMode::None, RepeatMode::All, RepeatMode::One] {
                state.player.repeat = repeat;
                state.config.window.mini_always_on_top = repeat != RepeatMode::None;
                state.config.downloads.offline_mode = repeat == RepeatMode::One;
                let _view = miniplayer_view(&state);
            }
        }

        if let Some(t) = state.player.track.as_mut() {
            t.is_live = true;
        }
        state.miniplayer_size = (320.0, 360.0);
        let _live_view = miniplayer_view(&state);
    }
}

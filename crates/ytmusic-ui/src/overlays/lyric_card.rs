//! Lyric Card picker modal overlay and pure-Rust 1080×1350 RGBA PNG renderer
//! for `ytmusic-ui`.
//!
//! - [`lyric_card_overlay`]: Frosted-glass modal letting listeners select up to
//!   4 lyric lines, previewing a live dark gradient poster card with artwork and
//!   track metadata, and exporting a shareable PNG via `LyricsExportCardPng`.
//! - [`render_lyric_card_png`]: Zero-system-font-dependency 1080×1350 RGBA PNG
//!   poster renderer built on `image::RgbaImage` + `image::codecs::png::PngEncoder`
//!   with smooth diagonal artwork-tinted gradients, anti-aliased rounded cover
//!   art compositing, decorative accent bars, and a built-in proportional
//!   anti-aliased 8×16 bitmap font renderer smoothly upscaled 3×–4×.

use iced::alignment::{Horizontal, Vertical};
use iced::border;
use iced::font;
use iced::gradient;
use iced::mouse;
use iced::widget::{
    Column, Row, button, center, column, container, mouse_area, opaque, row, rule, scrollable,
    space, stack, text,
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Gradient, Length, Padding, Radians,
    Shadow, Theme, Vector,
};
use image::codecs::png::PngEncoder;
use image::imageops::{self, FilterType};
use image::{ExtendedColorType, ImageEncoder, Rgba, RgbaImage};
use ytmusic_core::{Lyrics, Track, best_thumbnail};

use crate::icons;
use crate::image_cache::ImageCache;
use crate::state::{UiMessage, UiState};
use crate::theme::{self, Palette};
use crate::widgets::media::cover;
use crate::widgets::smooth_scroll::smooth;

/// Maximum number of lyric lines selectable for a single exported Lyric Card.
pub const MAX_LYRIC_CARD_LINES: usize = 4;

const CARD_PNG_W: u32 = 1080;
const CARD_PNG_H: u32 = 1350;

const MODAL_SCRIM: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.62);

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

// ---------------------------------------------------------------------------
// 1. Lyric Card Modal Overlay
// ---------------------------------------------------------------------------

/// Renders the frosted-glass Lyric Card picker & live preview modal when
/// `state.lyrics.card_picker_open` is `true`.
pub fn lyric_card_overlay<'a>(state: &'a UiState) -> Option<Element<'a, UiMessage>> {
    if !state.lyrics.card_picker_open {
        return None;
    }

    let palette = state.shell_palette;
    let card_dark = Palette::forced_dark(state.track_seed);
    let vw = sanitize_dim(state.viewport_w, 1280.0);
    let vh = sanitize_dim(state.viewport_h, 800.0);

    let all_lines: Vec<(usize, String)> = state
        .lyrics
        .lyrics
        .as_ref()
        .map(extract_selectable_lines)
        .unwrap_or_default();

    let selected_indices = &state.lyrics.card_selected_lines;
    let selected_count = selected_indices.len();
    let exporting = state.lyrics.card_exporting;

    // Preserve song order in the live card preview regardless of click order.
    let preview_lines = ordered_selected_texts(&all_lines, selected_indices);

    let modal_width = (vw - 48.0).clamp(360.0, 840.0);
    let side_by_side = modal_width >= 720.0;
    let list_max_height = if side_by_side {
        (vh - 260.0).clamp(240.0, 400.0)
    } else {
        (vh * 0.28).clamp(150.0, 240.0)
    };

    let header = build_modal_header(selected_count, palette);
    let picker_pane = build_line_picker(
        &all_lines,
        selected_indices,
        state.lyrics.loading,
        exporting,
        list_max_height,
        palette,
    );
    let preview_pane = build_live_card_preview(state, &preview_lines, card_dark);
    let footer = build_modal_footer(selected_count, exporting, palette);

    let body: Element<'a, UiMessage> = if side_by_side {
        row![
            container(picker_pane)
                .width(Length::FillPortion(6))
                .height(Length::Shrink),
            container(preview_pane)
                .width(Length::FillPortion(5))
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center),
        ]
        .spacing(24.0)
        .align_y(Alignment::Start)
        .width(Length::Fill)
        .into()
    } else {
        column![
            container(preview_pane)
                .width(Length::Fill)
                .align_x(Horizontal::Center),
            picker_pane,
        ]
        .spacing(16.0)
        .width(Length::Fill)
        .into()
    };

    let card = container(
        column![
            header,
            hairline(palette.border),
            body,
            hairline(palette.border),
            footer,
        ]
        .spacing(16.0)
        .width(Length::Fill),
    )
    .width(Length::Fixed(modal_width))
    .padding(22.0)
    .style(move |_theme: &Theme| modal_card_style(palette));

    let backdrop = mouse_area(
        container(space())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(MODAL_SCRIM)),
                ..container::Style::default()
            }),
    )
    .on_press(UiMessage::LyricsToggleCardPicker)
    .interaction(mouse::Interaction::Idle);

    let centered_modal = center(opaque(card)).padding(24.0);

    Some(
        stack![backdrop, centered_modal]
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    )
}

fn build_modal_header<'a>(selected_count: usize, palette: Palette) -> Element<'a, UiMessage> {
    let counter_badge = container(
        text(format!(
            "{selected_count} / {MAX_LYRIC_CARD_LINES} selected"
        ))
        .size(11.5)
        .font(FONT_SEMIBOLD)
        .color(if selected_count > 0 {
            palette.accent
        } else {
            palette.ink3
        })
        .wrapping(text::Wrapping::None),
    )
    .padding([4.0, 10.0])
    .style(move |_theme: &Theme| {
        let (bg, rim) = if selected_count > 0 {
            (
                palette
                    .accent
                    .scale_alpha(if palette.dark { 0.16 } else { 0.12 }),
                palette.accent.scale_alpha(0.36),
            )
        } else {
            (palette.raise, palette.border)
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: rim,
                width: 1.0,
                radius: border::radius(999.0),
            },
            ..container::Style::default()
        }
    });

    let title_block = column![
        row![
            icons::sparkles(18.0, palette.accent),
            text("Share lyric card")
                .size(18.0)
                .font(FONT_SEMIBOLD)
                .color(palette.ink),
            counter_badge,
        ]
        .spacing(10.0)
        .align_y(Alignment::Center),
        text("Pick up to 4 lyric lines to render a crisp 1080×1350 PNG card.")
            .size(13.0)
            .color(palette.ink3)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .spacing(4.0)
    .width(Length::Fill);

    let close_btn = button(center(icons::close(16.0, palette.ink2)))
        .width(Length::Fixed(32.0))
        .height(Length::Fixed(32.0))
        .padding(0.0)
        .style(theme::ghost_button_style(palette))
        .on_press(UiMessage::LyricsToggleCardPicker);

    row![title_block, close_btn]
        .spacing(12.0)
        .align_y(Alignment::Start)
        .width(Length::Fill)
        .into()
}

fn build_line_picker<'a>(
    lines: &[(usize, String)],
    selected_indices: &[usize],
    loading: bool,
    exporting: bool,
    max_height: f32,
    palette: Palette,
) -> Element<'a, UiMessage> {
    if loading && lines.is_empty() {
        return container(
            column![
                icons::lyrics(24.0, palette.ink3),
                text("Loading lyrics…").size(13.5).color(palette.ink3),
            ]
            .spacing(8.0)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fixed(max_height.min(220.0)))
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .into();
    }

    if lines.is_empty() {
        return container(
            column![
                icons::lyrics(24.0, palette.ink3),
                text("No lyrics available")
                    .size(14.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.ink2),
                text("Play a track with lyrics to build a shareable lyric card.")
                    .size(12.5)
                    .color(palette.ink3)
                    .align_x(Horizontal::Center)
                    .wrapping(text::Wrapping::WordOrGlyph),
            ]
            .spacing(6.0)
            .align_x(Alignment::Center)
            .max_width(280.0),
        )
        .width(Length::Fill)
        .height(Length::Fixed(max_height.min(220.0)))
        .align_x(Horizontal::Center)
        .align_y(Vertical::Center)
        .into();
    }

    let at_limit = selected_indices.len() >= MAX_LYRIC_CARD_LINES;
    let mut rows: Column<'a, UiMessage> = Column::with_capacity(lines.len())
        .spacing(6.0)
        .width(Length::Fill);

    for (idx, line_text) in lines {
        let is_selected = selected_indices.contains(idx);
        let disabled = exporting || (at_limit && !is_selected);

        let checkbox: Element<'a, UiMessage> = if is_selected {
            container(icons::check(13.0, palette.on_accent))
                .width(Length::Fixed(22.0))
                .height(Length::Fixed(22.0))
                .center(Length::Fixed(22.0))
                .style(move |_theme: &Theme| container::Style {
                    background: Some(Background::Color(palette.accent)),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: border::radius(6.0),
                    },
                    ..container::Style::default()
                })
                .into()
        } else {
            container(space())
                .width(Length::Fixed(22.0))
                .height(Length::Fixed(22.0))
                .style(move |_theme: &Theme| container::Style {
                    background: None,
                    border: Border {
                        color: if disabled {
                            palette.border.scale_alpha(0.5)
                        } else {
                            palette.border_strong
                        },
                        width: 1.5,
                        radius: border::radius(6.0),
                    },
                    ..container::Style::default()
                })
                .into()
        };

        let text_color = if is_selected {
            palette.ink
        } else if disabled {
            palette.ink3.scale_alpha(0.6)
        } else {
            palette.ink2
        };

        let line_row = row![
            checkbox,
            text(line_text.clone())
                .size(13.5)
                .font(if is_selected {
                    FONT_SEMIBOLD
                } else {
                    FONT_MEDIUM
                })
                .line_height(1.35)
                .color(text_color)
                .width(Length::Fill)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

        let item_btn = button(line_row)
            .width(Length::Fill)
            .padding([9.0, 12.0])
            .style(line_row_button_style(palette, is_selected))
            .on_press_maybe((!disabled).then_some(UiMessage::LyricsToggleCardLine(*idx)));

        rows = rows.push(item_btn);
    }

    container(smooth(
        scrollable(container(rows).padding(Padding {
            top: 2.0,
            right: 10.0,
            bottom: 2.0,
            left: 2.0,
        }))
        .width(Length::Fill)
        .height(Length::Shrink)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(6.0)
                .scroller_width(6.0)
                .margin(2.0),
        ))
        .style(theme::subtle_scrollable_style(palette)),
    ))
    .width(Length::Fill)
    .max_height(max_height)
    .into()
}

fn build_live_card_preview<'a>(
    state: &'a UiState,
    preview_lines: &[String],
    card_dark: Palette,
) -> Element<'a, UiMessage> {
    let track = state.player.track.as_ref();
    let title = track.map_or("Untitled track", |t| t.title.as_str());
    let artist = track.map_or_else(|| "Unknown artist".to_owned(), track_artist_summary);
    let thumb_url = track.and_then(|t| preview_cover_url(t, &state.images));

    let artwork = cover(thumb_url, 46.0, 8.0, false, &state.images, card_dark);
    let framed_art = container(artwork)
        .width(Length::Fixed(46.0))
        .height(Length::Fixed(46.0))
        .clip(true)
        .style(move |_theme: &Theme| container::Style {
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.18),
                width: 1.0,
                radius: border::radius(8.0),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.40),
                offset: Vector::new(0.0, 4.0),
                blur_radius: 12.0,
            },
            ..container::Style::default()
        });

    let header_meta = column![
        text(truncate_preview(title, 34))
            .size(13.0)
            .font(FONT_BOLD)
            .color(Color::WHITE)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph),
        text(truncate_preview(&artist, 36))
            .size(11.0)
            .font(FONT_MEDIUM)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.72))
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(2.0)
    .width(Length::Fill);

    let card_header = row![framed_art, header_meta]
        .spacing(10.0)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    // Decorative accent bar matching the PNG renderer.
    let g0 = card_dark.glow[0];
    let g1 = card_dark.glow[1];
    let accent_pill = container(space())
        .width(Length::Fixed(42.0))
        .height(Length::Fixed(3.0))
        .style(move |_theme: &Theme| {
            let grad = gradient::Linear::new(Radians(std::f32::consts::FRAC_PI_2))
                .add_stop(0.0, brighten_color(g0, 0.35))
                .add_stop(1.0, brighten_color(g1, 0.45));
            container::Style {
                background: Some(Background::Gradient(Gradient::Linear(grad))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: border::radius(999.0),
                },
                ..container::Style::default()
            }
        });

    let header_divider = row![
        accent_pill,
        container(space())
            .width(Length::Fill)
            .height(Length::Fixed(1.0))
            .style(|_theme: &Theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.14))),
                ..container::Style::default()
            }),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let lyrics_body: Element<'a, UiMessage> = if preview_lines.is_empty() {
        container(
            text("Select up to 4 lyric lines to preview your card")
                .size(13.0)
                .line_height(1.4)
                .color(Color::from_rgba(1.0, 1.0, 1.0, 0.50))
                .wrapping(text::Wrapping::WordOrGlyph),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Vertical::Center)
        .into()
    } else {
        let font_size = match preview_lines.len() {
            1 => 18.0,
            2 => 16.5,
            3 => 15.0,
            _ => 13.5,
        };
        let mut lines_col: Column<'a, UiMessage> = Column::with_capacity(preview_lines.len())
            .spacing(8.0)
            .width(Length::Fill);
        for line in preview_lines {
            lines_col = lines_col.push(
                text(line.clone())
                    .size(font_size)
                    .font(FONT_BOLD)
                    .line_height(1.26)
                    .color(Color::from_rgba(1.0, 1.0, 1.0, 0.97))
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::WordOrGlyph),
            );
        }

        let est_rows: usize = preview_lines
            .iter()
            .map(|l| (l.chars().count() / 24).max(1))
            .sum();
        let bar_h = (est_rows as f32 * (font_size * 1.32)
            + preview_lines.len().saturating_sub(1) as f32 * 8.0)
            .clamp(28.0, 168.0);

        let vertical_bar = container(space())
            .width(Length::Fixed(3.0))
            .height(Length::Fixed(bar_h))
            .style(move |_theme: &Theme| {
                let grad = gradient::Linear::new(Radians(std::f32::consts::PI))
                    .add_stop(0.0, brighten_color(g0, 0.38))
                    .add_stop(1.0, brighten_color(g1, 0.28));
                container::Style {
                    background: Some(Background::Gradient(Gradient::Linear(grad))),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: border::radius(999.0),
                    },
                    ..container::Style::default()
                }
            });

        container(
            row![vertical_bar, lines_col]
                .spacing(10.0)
                .align_y(Alignment::Center)
                .width(Length::Fill)
                .height(Length::Shrink),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(Vertical::Center)
        .clip(true)
        .into()
    };

    let card_footer = row![
        text("LYRIC CARD")
            .size(9.0)
            .font(FONT_SEMIBOLD)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.50)),
        space::horizontal(),
        text("YTMusic")
            .size(9.5)
            .font(FONT_SEMIBOLD)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.62)),
    ]
    .align_y(Alignment::Center)
    .width(Length::Fill);

    // 4:5 portrait ratio mirroring the 1080×1350 PNG export.
    let preview_card = container(
        column![
            card_header,
            header_divider,
            lyrics_body,
            container(space())
                .width(Length::Fill)
                .height(Length::Fixed(1.0))
                .style(|_theme: &Theme| container::Style {
                    background: Some(Background::Color(Color::from_rgba(1.0, 1.0, 1.0, 0.12))),
                    ..container::Style::default()
                }),
            card_footer,
        ]
        .spacing(12.0)
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fixed(276.0))
    .height(Length::Fixed(345.0))
    .padding(20.0)
    .style(move |_theme: &Theme| preview_poster_style(card_dark.glow));

    column![
        preview_card,
        text("Live preview · 1080 × 1350 PNG")
            .size(11.0)
            .color(state.shell_palette.ink3),
    ]
    .spacing(8.0)
    .align_x(Alignment::Center)
    .into()
}

fn build_modal_footer<'a>(
    selected_count: usize,
    exporting: bool,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let can_export = !exporting && selected_count > 0;
    let export_label = if exporting { "Saving…" } else { "Export PNG" };

    let export_content: Row<'a, UiMessage> = row![
        icons::download(
            15.0,
            if can_export {
                palette.on_accent
            } else {
                palette.on_accent.scale_alpha(0.55)
            },
        ),
        text(export_label).size(13.5).font(FONT_SEMIBOLD),
    ]
    .spacing(8.0)
    .align_y(Alignment::Center);

    let close_btn = button(text("Close").size(13.5).font(FONT_MEDIUM))
        .padding([9.0, 18.0])
        .style(secondary_button_style(palette))
        .on_press(UiMessage::LyricsToggleCardPicker);

    let export_btn = button(export_content)
        .padding([9.0, 20.0])
        .style(theme::accent_button_style(palette))
        .on_press_maybe(can_export.then_some(UiMessage::LyricsExportCardPng));

    let hint = if selected_count == 0 {
        "Choose at least 1 lyric line to export"
    } else if selected_count >= MAX_LYRIC_CARD_LINES {
        "Maximum of 4 lines selected"
    } else {
        "Click lines on the left to add or remove"
    };

    row![
        text(hint).size(12.0).color(palette.ink3),
        space::horizontal(),
        close_btn,
        export_btn,
    ]
    .spacing(10.0)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

// ---------------------------------------------------------------------------
// 2. Pure-Rust 1080×1350 RGBA PNG Renderer
// ---------------------------------------------------------------------------

/// Renders a standalone 1080×1350 RGBA PNG lyric card entirely in pure Rust
/// with zero system font dependencies.
///
/// Visual structure:
/// - Smooth diagonal gradient from `glow[0]` -> `glow[1]` -> deep dark base
///   with subtle ambient radial light lobes, luminance ceiling for guaranteed
///   high-contrast white typography, and fine anti-banding dithering.
/// - Resized 160×160 anti-aliased rounded cover artwork embedded top-left
///   when `artwork_bytes` decodes cleanly (or a tinted music emblem fallback).
/// - Bold anti-aliased track title & artist metadata beside the cover art.
/// - Clean glowing horizontal and vertical decorative accent bars.
/// - Word-wrapped, vertically centered lyric lines rendered via a built-in
///   proportional 8×16 anti-aliased bitmap font smoothly scaled 3×–4×.
pub fn render_lyric_card_png(
    title: &str,
    artist: &str,
    lines: &[String],
    artwork_bytes: Option<&[u8]>,
    glow: [Color; 3],
) -> Result<Vec<u8>, String> {
    let mut img = RgbaImage::new(CARD_PNG_W, CARD_PNG_H);

    // 1. Render smooth diagonal gradient backdrop with ambient glow & dithering.
    draw_card_backdrop(&mut img, glow);

    // 2. Subtle frosted gallery frame inset.
    draw_rounded_rect_fill(&mut img, 44.0, 44.0, 992.0, 1262.0, 44.0, [0, 0, 0, 44]);
    draw_rounded_rect_stroke(
        &mut img,
        44.0,
        44.0,
        992.0,
        1262.0,
        44.0,
        1.5,
        [255, 255, 255, 28],
    );

    // 3. Top-left 160×160 rounded cover artwork (or music emblem fallback).
    let art_x = 88.0_f32;
    let art_y = 92.0_f32;
    let art_size = 160u32;
    let art_radius = 24.0_f32;

    draw_soft_rounded_shadow(
        &mut img,
        art_x,
        art_y + 10.0,
        art_size as f32,
        art_size as f32,
        art_radius,
        18.0,
        0.48,
    );

    if let Some(bytes) = artwork_bytes
        && let Ok(decoded) = image::load_from_memory(bytes)
    {
        let cover_rgba = prepare_square_cover(&decoded, art_size);
        composite_rounded_image(
            &mut img,
            &cover_rgba,
            art_x as i32,
            art_y as i32,
            art_radius,
        );
    } else {
        draw_fallback_artwork(&mut img, art_x, art_y, art_size as f32, art_radius, glow);
    }

    draw_rounded_rect_stroke(
        &mut img,
        art_x,
        art_y,
        art_size as f32,
        art_size as f32,
        art_radius,
        1.5,
        [255, 255, 255, 48],
    );

    // 4. Track title & artist metadata beside the cover art.
    let meta_x = art_x + art_size as f32 + 36.0;
    let meta_max_w = (CARD_PNG_W as f32 - 88.0 - meta_x).max(200.0);

    let clean_title = fold_to_font_ascii(if title.trim().is_empty() {
        "Untitled Track"
    } else {
        title.trim()
    });
    let clean_artist = fold_to_font_ascii(if artist.trim().is_empty() {
        "Unknown Artist"
    } else {
        artist.trim()
    });

    let title_scale = if measure_text_width(&clean_title, 3.25) <= meta_max_w {
        3.25
    } else {
        2.85
    };
    let title_lines = wrap_and_clamp_lines(&clean_title, meta_max_w, title_scale, 2);
    let artist_scale = 2.15;
    let artist_line = truncate_to_width(&clean_artist, meta_max_w, artist_scale);

    let title_line_h = 16.0 * title_scale * 1.16;
    let artist_h = 16.0 * artist_scale;
    let block_h = title_lines.len() as f32 * title_line_h + 10.0 + artist_h;
    let mut cursor_y = art_y + ((art_size as f32 - block_h) * 0.5).max(0.0);

    for tline in &title_lines {
        draw_text_aa(
            &mut img,
            tline,
            meta_x,
            cursor_y + 2.0,
            title_scale,
            true,
            [0, 0, 0, 96],
        );
        draw_text_aa(
            &mut img,
            tline,
            meta_x,
            cursor_y,
            title_scale,
            true,
            [255, 255, 255, 250],
        );
        cursor_y += title_line_h;
    }

    cursor_y += 10.0;
    draw_text_aa(
        &mut img,
        &artist_line,
        meta_x,
        cursor_y,
        artist_scale,
        false,
        [232, 236, 245, 200],
    );

    // 5. Decorative glowing horizontal accent bar + subtle divider hairline.
    let bar_y = 296.0_f32;
    let accent_a = color_to_rgb_f32(brighten_color(glow[0], 0.36));
    let accent_b = color_to_rgb_f32(brighten_color(glow[1], 0.42));
    draw_gradient_pill(
        &mut img, 88.0, bar_y, 156.0, 8.0, 4.0, accent_a, accent_b, true,
    );
    draw_rounded_rect_fill(
        &mut img,
        264.0,
        bar_y + 3.0,
        728.0,
        2.0,
        1.0,
        [255, 255, 255, 30],
    );

    // 6. Lyric lines showcase with vertical accent bar & responsive 3×–4× smooth scaling.
    let sanitized_lines: Vec<String> = lines
        .iter()
        .map(|l| fold_to_font_ascii(l.trim()))
        .filter(|l| !l.is_empty())
        .collect();

    let display_lines = if sanitized_lines.is_empty() {
        vec![clean_title.clone()]
    } else {
        sanitized_lines
    };

    let lyric_area_top = 356.0_f32;
    let lyric_area_bottom = 1178.0_f32;
    let lyric_area_h = lyric_area_bottom - lyric_area_top;
    let lyric_x = 128.0_f32;
    let lyric_max_w = CARD_PNG_W as f32 - 88.0 - lyric_x;

    let (lyric_scale, wrapped_stanzas) =
        fit_lyrics_layout(&display_lines, lyric_max_w, lyric_area_h);

    let line_step = 16.0 * lyric_scale * 1.24;
    let stanza_gap = 16.0 * lyric_scale * 0.42;

    let total_rows: usize = wrapped_stanzas.iter().map(Vec::len).sum();
    let total_gaps = wrapped_stanzas.len().saturating_sub(1);
    let content_h = (total_rows as f32 * line_step) + (total_gaps as f32 * stanza_gap)
        - (line_step - 16.0 * lyric_scale);

    let start_y = (lyric_area_top + (lyric_area_h - content_h).max(0.0) * 0.5)
        .clamp(lyric_area_top, lyric_area_bottom - 48.0);

    // Sleek vertical luminous accent bar aligned neatly with the lyric block.
    let vbar_top = (start_y + 2.0 * lyric_scale).max(lyric_area_top);
    let vbar_h = (content_h - 2.0 * lyric_scale).clamp(64.0, lyric_area_h);
    draw_gradient_pill(
        &mut img, 88.0, vbar_top, 9.0, vbar_h, 4.5, accent_a, accent_b, false,
    );

    let mut y = start_y;
    for (stanza_idx, stanza) in wrapped_stanzas.iter().enumerate() {
        if stanza_idx > 0 {
            y += stanza_gap;
        }
        for line in stanza {
            if y + 16.0 * lyric_scale > lyric_area_bottom + 8.0 {
                break;
            }
            // Soft depth shadow for maximum clarity over vibrant gradient regions.
            draw_text_aa(
                &mut img,
                line,
                lyric_x,
                y + 3.5,
                lyric_scale,
                true,
                [0, 0, 0, 108],
            );
            draw_text_aa(
                &mut img,
                line,
                lyric_x,
                y,
                lyric_scale,
                true,
                [255, 255, 255, 248],
            );
            y += line_step;
        }
    }

    // 7. Footer hairline & subtle clean caption.
    draw_rounded_rect_fill(&mut img, 88.0, 1220.0, 904.0, 2.0, 1.0, [255, 255, 255, 32]);
    draw_gradient_pill(
        &mut img, 88.0, 1258.0, 14.0, 14.0, 7.0, accent_a, accent_b, true,
    );
    draw_text_aa(
        &mut img,
        "LYRIC CARD",
        116.0,
        1251.0,
        1.75,
        false,
        [255, 255, 255, 138],
    );

    let brand = "YTMusic";
    let brand_scale = 1.85;
    let brand_w = measure_text_width(brand, brand_scale);
    draw_text_aa(
        &mut img,
        brand,
        (CARD_PNG_W as f32 - 88.0 - brand_w).max(540.0),
        1250.0,
        brand_scale,
        true,
        [255, 255, 255, 168],
    );

    // 8. Encode RGBA buffer to PNG bytes.
    let mut out = Vec::with_capacity(256 * 1024);
    let encoder = PngEncoder::new(&mut out);
    encoder
        .write_image(
            img.as_raw(),
            CARD_PNG_W,
            CARD_PNG_H,
            ExtendedColorType::Rgba8,
        )
        .map_err(|err| format!("Failed to encode lyric card PNG: {err}"))?;

    Ok(out)
}

// ---------------------------------------------------------------------------
// Backdrop, Geometry, Artwork Compositing & Anti-Aliased Font Rasterizer
// ---------------------------------------------------------------------------

fn draw_card_backdrop(img: &mut RgbaImage, glow: [Color; 3]) {
    let c0 = clamp_backdrop_source(glow[0]);
    let c1 = clamp_backdrop_source(glow[1]);
    let c2 = clamp_backdrop_source(glow[2]);

    // Deep dark base subtly harmonized with the track's chromatic triad.
    let deep_base = [
        0.042 + c2[0] * 0.14,
        0.040 + c2[1] * 0.14,
        0.052 + c2[2] * 0.16,
    ];

    let w_denom = (CARD_PNG_W - 1) as f32;
    let h_denom = (CARD_PNG_H - 1) as f32;

    for y in 0..CARD_PNG_H {
        let ny = y as f32 / h_denom;
        for x in 0..CARD_PNG_W {
            let nx = x as f32 / w_denom;

            // Smooth diagonal gradient: glow[0] (top-left) -> glow[1] (mid) -> deep dark base.
            let diag = (0.44 * nx + 0.56 * ny).clamp(0.0, 1.0);
            let mut rgb = if diag < 0.48 {
                let t = smoothstep(0.0, 0.48, diag);
                lerp_rgb(c0, c1, t)
            } else {
                let t = smoothstep(0.48, 1.0, diag);
                lerp_rgb(c1, deep_base, t)
            };

            // Soft organic radial blooms for depth without harsh banding.
            let dx0 = (nx - 0.16) * 1.10;
            let dy0 = (ny - 0.14) * 1.25;
            let lobe0 = (-(dx0 * dx0 + dy0 * dy0) * 3.2).exp() * 0.24;

            let dx1 = (nx - 0.86) * 1.15;
            let dy1 = (ny - 0.78) * 1.15;
            let lobe1 = (-(dx1 * dx1 + dy1 * dy1) * 3.0).exp() * 0.22;

            for ch in 0..3 {
                rgb[ch] = rgb[ch] * (1.0 - lobe0) + c0[ch] * 1.22 * lobe0;
                rgb[ch] = rgb[ch] * (1.0 - lobe1) + c2[ch] * 1.12 * lobe1;
            }

            // Subtle outer edge vignette.
            let vx = (nx - 0.5) * 1.15;
            let vy = (ny - 0.5) * 1.15;
            let vdist = (vx * vx + vy * vy).sqrt();
            let vignette = 1.0 - 0.30 * smoothstep(0.38, 0.92, vdist);
            for c in &mut rgb {
                *c = (*c * vignette).max(0.0);
            }

            // Smooth luminance shoulder guarantees high WCAG contrast for crisp white text.
            let lum = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
            let knee = 0.24;
            let ceiling = 0.40;
            if lum > knee {
                let span = ceiling - knee;
                let excess = lum - knee;
                let target = knee + span * (excess / (excess + span));
                let scale = target / lum;
                for c in &mut rgb {
                    *c *= scale;
                }
            }

            // Fine interleaved gradient noise dithering eliminates 8-bit gradient banding.
            let dither = (interleaved_gradient_noise(x as f32, y as f32) - 0.5) / 255.0;
            let r = to_u8(rgb[0] + dither);
            let g = to_u8(rgb[1] + dither);
            let b = to_u8(rgb[2] + dither);
            img.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }
}

fn prepare_square_cover(decoded: &image::DynamicImage, target_size: u32) -> RgbaImage {
    let rgba = decoded.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return RgbaImage::new(target_size, target_size);
    }

    let side = w.min(h);
    let crop_x = (w - side) / 2;
    let crop_y = (h - side) / 2;
    let cropped = imageops::crop_imm(&rgba, crop_x, crop_y, side, side).to_image();

    if side == target_size {
        cropped
    } else {
        imageops::resize(&cropped, target_size, target_size, FilterType::Lanczos3)
    }
}

fn composite_rounded_image(
    dst: &mut RgbaImage,
    src: &RgbaImage,
    offset_x: i32,
    offset_y: i32,
    radius: f32,
) {
    let (sw, sh) = src.dimensions();
    let half_w = sw as f32 * 0.5;
    let half_h = sh as f32 * 0.5;
    let r = radius.clamp(0.0, half_w.min(half_h));

    for sy in 0..sh {
        let dy = offset_y + sy as i32;
        if dy < 0 || dy >= dst.height() as i32 {
            continue;
        }
        let py = sy as f32 + 0.5 - half_h;
        for sx in 0..sw {
            let dx = offset_x + sx as i32;
            if dx < 0 || dx >= dst.width() as i32 {
                continue;
            }
            let px = sx as f32 + 0.5 - half_w;
            let dist = rounded_box_sdf(px, py, half_w, half_h, r);
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let sp = src.get_pixel(sx, sy).0;
            let alpha = (f32::from(sp[3]) / 255.0) * cov;
            blend_pixel(dst, dx as u32, dy as u32, sp[0], sp[1], sp[2], alpha);
        }
    }
}

fn draw_fallback_artwork(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    size: f32,
    radius: f32,
    glow: [Color; 3],
) {
    let c0 = color_to_rgb_f32(glow[0]);
    let fill = [
        to_u8(0.10 + c0[0] * 0.28),
        to_u8(0.10 + c0[1] * 0.28),
        to_u8(0.12 + c0[2] * 0.28),
        235,
    ];
    draw_rounded_rect_fill(img, x, y, size, size, radius, fill);

    // Centered crisp musical note glyph inside the emblem box.
    let note_scale = 4.2;
    let note_w = measure_text_width("♪", note_scale);
    let note_h = 16.0 * note_scale;
    draw_text_aa(
        img,
        "♪",
        x + (size - note_w) * 0.5,
        y + (size - note_h) * 0.5,
        note_scale,
        true,
        [255, 255, 255, 190],
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_soft_rounded_shadow(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    spread: f32,
    max_alpha: f32,
) {
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let half_w = w * 0.5;
    let half_h = h * 0.5;
    let r = radius.clamp(0.0, half_w.min(half_h));

    let x0 = ((x - spread).floor() as i32).max(0) as u32;
    let y0 = ((y - spread).floor() as i32).max(0) as u32;
    let x1 = ((x + w + spread).ceil() as i32).min(img.width() as i32) as u32;
    let y1 = ((y + h + spread).ceil() as i32).min(img.height() as i32) as u32;

    for py in y0..y1 {
        let ly = py as f32 + 0.5 - cy;
        for px in x0..x1 {
            let lx = px as f32 + 0.5 - cx;
            let dist = rounded_box_sdf(lx, ly, half_w, half_h, r);
            if dist >= spread {
                continue;
            }
            let t = (dist / spread).clamp(0.0, 1.0);
            let falloff = (1.0 - t) * (1.0 - t);
            let a = max_alpha * falloff;
            if a > 0.002 {
                blend_pixel(img, px, py, 0, 0, 0, a);
            }
        }
    }
}

fn draw_rounded_rect_fill(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    rgba: [u8; 4],
) {
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let half_w = w * 0.5;
    let half_h = h * 0.5;
    let r = radius.clamp(0.0, half_w.min(half_h));
    let base_a = f32::from(rgba[3]) / 255.0;

    let x0 = ((x - 1.0).floor() as i32).max(0) as u32;
    let y0 = ((y - 1.0).floor() as i32).max(0) as u32;
    let x1 = ((x + w + 1.0).ceil() as i32).min(img.width() as i32) as u32;
    let y1 = ((y + h + 1.0).ceil() as i32).min(img.height() as i32) as u32;

    for py in y0..y1 {
        let ly = py as f32 + 0.5 - cy;
        for px in x0..x1 {
            let lx = px as f32 + 0.5 - cx;
            let dist = rounded_box_sdf(lx, ly, half_w, half_h, r);
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_pixel(img, px, py, rgba[0], rgba[1], rgba[2], base_a * cov);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rounded_rect_stroke(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    stroke_width: f32,
    rgba: [u8; 4],
) {
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let half_w = w * 0.5;
    let half_h = h * 0.5;
    let r = radius.clamp(0.0, half_w.min(half_h));
    let half_sw = stroke_width * 0.5;
    let base_a = f32::from(rgba[3]) / 255.0;

    let pad = half_sw + 1.5;
    let x0 = ((x - pad).floor() as i32).max(0) as u32;
    let y0 = ((y - pad).floor() as i32).max(0) as u32;
    let x1 = ((x + w + pad).ceil() as i32).min(img.width() as i32) as u32;
    let y1 = ((y + h + pad).ceil() as i32).min(img.height() as i32) as u32;

    for py in y0..y1 {
        let ly = py as f32 + 0.5 - cy;
        for px in x0..x1 {
            let lx = px as f32 + 0.5 - cx;
            let dist = rounded_box_sdf(lx, ly, half_w, half_h, r).abs() - half_sw;
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_pixel(img, px, py, rgba[0], rgba[1], rgba[2], base_a * cov);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_gradient_pill(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    start_rgb: [f32; 3],
    end_rgb: [f32; 3],
    horizontal: bool,
) {
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let half_w = w * 0.5;
    let half_h = h * 0.5;
    let r = radius.clamp(0.0, half_w.min(half_h));

    let x0 = ((x - 1.0).floor() as i32).max(0) as u32;
    let y0 = ((y - 1.0).floor() as i32).max(0) as u32;
    let x1 = ((x + w + 1.0).ceil() as i32).min(img.width() as i32) as u32;
    let y1 = ((y + h + 1.0).ceil() as i32).min(img.height() as i32) as u32;

    for py in y0..y1 {
        let ly = py as f32 + 0.5 - cy;
        for px in x0..x1 {
            let lx = px as f32 + 0.5 - cx;
            let dist = rounded_box_sdf(lx, ly, half_w, half_h, r);
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let t = if horizontal {
                ((px as f32 + 0.5 - x) / w.max(1.0)).clamp(0.0, 1.0)
            } else {
                ((py as f32 + 0.5 - y) / h.max(1.0)).clamp(0.0, 1.0)
            };
            let rgb = lerp_rgb(start_rgb, end_rgb, t);
            blend_pixel(
                img,
                px,
                py,
                to_u8(rgb[0]),
                to_u8(rgb[1]),
                to_u8(rgb[2]),
                cov * 0.94,
            );
        }
    }
}

#[inline]
fn rounded_box_sdf(px: f32, py: f32, half_w: f32, half_h: f32, radius: f32) -> f32 {
    let qx = px.abs() - (half_w - radius);
    let qy = py.abs() - (half_h - radius);
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    let inside = qx.max(qy).min(0.0);
    outside + inside - radius
}

#[inline]
fn blend_pixel(img: &mut RgbaImage, x: u32, y: u32, sr: u8, sg: u8, sb: u8, alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let dst = img.get_pixel_mut(x, y);
    if a >= 0.999 {
        dst.0 = [sr, sg, sb, 255];
        return;
    }
    let inv = 1.0 - a;
    dst.0[0] = (f32::from(sr) * a + f32::from(dst.0[0]) * inv)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst.0[1] = (f32::from(sg) * a + f32::from(dst.0[1]) * inv)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst.0[2] = (f32::from(sb) * a + f32::from(dst.0[2]) * inv)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst.0[3] = 255;
}

// ---------------------------------------------------------------------------
// Built-in Proportional Anti-Aliased 8×16 Bitmap Font Engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct GlyphMetrics {
    bitmap: &'static [u8; 16],
    left_col: f32,
    ink_cols: f32,
    advance_cols: f32,
}

fn glyph_metrics(ch: char) -> GlyphMetrics {
    if ch == ' ' {
        return GlyphMetrics {
            bitmap: &GLYPH_SPACE,
            left_col: 0.0,
            ink_cols: 0.0,
            advance_cols: 4.1,
        };
    }

    let bitmap = glyph_bitmap(ch);
    let mut col_mask: u8 = 0;
    for &row in bitmap {
        col_mask |= row;
    }

    if col_mask == 0 {
        return GlyphMetrics {
            bitmap,
            left_col: 0.0,
            ink_cols: 0.0,
            advance_cols: 4.1,
        };
    }

    let min_col = col_mask.leading_zeros() as usize;
    let max_col = 7usize.saturating_sub(col_mask.trailing_zeros() as usize);
    let ink_cols = (max_col - min_col + 1) as f32;
    let tracking = 1.25_f32;

    GlyphMetrics {
        bitmap,
        left_col: min_col as f32,
        ink_cols,
        advance_cols: (ink_cols + tracking).max(2.7),
    }
}

fn measure_text_width(text_str: &str, scale: f32) -> f32 {
    let mut total_cols = 0.0_f32;
    let mut last_trim = 0.0_f32;
    for ch in text_str.chars() {
        let m = glyph_metrics(ch);
        total_cols += m.advance_cols;
        last_trim = if ch == ' ' { 0.0 } else { 1.25 };
    }
    ((total_cols - last_trim).max(0.0)) * scale
}

fn draw_text_aa(
    img: &mut RgbaImage,
    text_str: &str,
    start_x: f32,
    start_y: f32,
    scale: f32,
    bold: bool,
    rgba: [u8; 4],
) {
    let mut pen_x = start_x;
    for ch in text_str.chars() {
        let m = glyph_metrics(ch);
        if m.ink_cols > 0.0 {
            draw_glyph_aa(img, m, pen_x, start_y, scale, bold, rgba);
        }
        pen_x += m.advance_cols * scale;
    }
}

fn draw_glyph_aa(
    img: &mut RgbaImage,
    metrics: GlyphMetrics,
    origin_x: f32,
    origin_y: f32,
    scale: f32,
    bold: bool,
    rgba: [u8; 4],
) {
    if scale <= 0.0 {
        return;
    }

    let base_a = f32::from(rgba[3]) / 255.0;
    let (edge_lo, edge_hi) = if bold { (0.29, 0.56) } else { (0.36, 0.63) };

    let margin = scale * 0.65;
    let x0 = ((origin_x - margin).floor() as i32).max(0) as u32;
    let y0 = ((origin_y - margin).floor() as i32).max(0) as u32;
    let x1 = ((origin_x + metrics.ink_cols * scale + margin).ceil() as i32).min(img.width() as i32)
        as u32;
    let y1 = ((origin_y + 16.0 * scale + margin).ceil() as i32).min(img.height() as i32) as u32;

    for py in y0..y1 {
        let sy = (py as f32 + 0.5 - origin_y) / scale - 0.5;
        let iy = sy.floor() as i32;
        let fy = sy - iy as f32;

        for px in x0..x1 {
            let sx = metrics.left_col + (px as f32 + 0.5 - origin_x) / scale - 0.5;
            let ix = sx.floor() as i32;
            let fx = sx - ix as f32;

            let s00 = sample_glyph_bit(metrics.bitmap, ix, iy);
            let s10 = sample_glyph_bit(metrics.bitmap, ix + 1, iy);
            let s01 = sample_glyph_bit(metrics.bitmap, ix, iy + 1);
            let s11 = sample_glyph_bit(metrics.bitmap, ix + 1, iy + 1);

            let top = s00 + (s10 - s00) * fx;
            let bot = s01 + (s11 - s01) * fx;
            let val = top + (bot - top) * fy;

            if val <= edge_lo {
                continue;
            }
            let cov = smoothstep(edge_lo, edge_hi, val);
            if cov > 0.002 {
                blend_pixel(img, px, py, rgba[0], rgba[1], rgba[2], base_a * cov);
            }
        }
    }
}

#[inline]
fn sample_glyph_bit(bitmap: &[u8; 16], x: i32, y: i32) -> f32 {
    if !(0..8).contains(&x) || !(0..16).contains(&y) {
        return 0.0;
    }
    let row = bitmap[y as usize];
    if (row & (0x80u8 >> (x as u32))) != 0 {
        1.0
    } else {
        0.0
    }
}

fn fit_lyrics_layout(lines: &[String], max_width: f32, max_height: f32) -> (f32, Vec<Vec<String>>) {
    const CANDIDATE_SCALES: [f32; 5] = [4.25, 3.75, 3.35, 3.0, 2.65];

    for &scale in &CANDIDATE_SCALES {
        let wrapped: Vec<Vec<String>> = lines
            .iter()
            .map(|l| wrap_text_lines(l, max_width, scale))
            .collect();
        let line_step = 16.0 * scale * 1.24;
        let stanza_gap = 16.0 * scale * 0.42;
        let row_count: usize = wrapped.iter().map(Vec::len).sum();
        let gap_count = wrapped.len().saturating_sub(1);
        let height = (row_count as f32 * line_step) + (gap_count as f32 * stanza_gap);

        if height <= max_height {
            return (scale, wrapped);
        }
    }

    let fallback_scale = 2.5;
    let wrapped: Vec<Vec<String>> = lines
        .iter()
        .map(|l| wrap_text_lines(l, max_width, fallback_scale))
        .collect();
    (fallback_scale, wrapped)
}

fn wrap_text_lines(text_str: &str, max_width: f32, scale: f32) -> Vec<String> {
    let words: Vec<&str> = text_str.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut current = String::new();

    for word in words {
        if current.is_empty() {
            if measure_text_width(word, scale) <= max_width {
                current.push_str(word);
            } else {
                // Hard-split oversized single token cleanly by character width.
                for piece in split_long_word(word, max_width, scale) {
                    if !current.is_empty() {
                        out.push(std::mem::take(&mut current));
                    }
                    current = piece;
                }
            }
        } else {
            let candidate = format!("{current} {word}");
            if measure_text_width(&candidate, scale) <= max_width {
                current = candidate;
            } else {
                out.push(std::mem::take(&mut current));
                if measure_text_width(word, scale) <= max_width {
                    current.push_str(word);
                } else {
                    for piece in split_long_word(word, max_width, scale) {
                        if !current.is_empty() {
                            out.push(std::mem::take(&mut current));
                        }
                        current = piece;
                    }
                }
            }
        }
    }

    if !current.is_empty() {
        out.push(current);
    }

    out
}

fn split_long_word(word: &str, max_width: f32, scale: f32) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut cur = String::new();
    for ch in word.chars() {
        cur.push(ch);
        if measure_text_width(&cur, scale) > max_width && cur.chars().count() > 1 {
            cur.pop();
            pieces.push(std::mem::take(&mut cur));
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        pieces.push(cur);
    }
    pieces
}

fn wrap_and_clamp_lines(
    text_str: &str,
    max_width: f32,
    scale: f32,
    max_lines: usize,
) -> Vec<String> {
    let mut lines = wrap_text_lines(text_str, max_width, scale);
    if lines.len() <= max_lines {
        return lines;
    }
    lines.truncate(max_lines);
    if let Some(last) = lines.last_mut() {
        let with_ellipsis = format!("{last}...");
        *last = truncate_to_width(&with_ellipsis, max_width, scale);
    }
    lines
}

fn truncate_to_width(text_str: &str, max_width: f32, scale: f32) -> String {
    if measure_text_width(text_str, scale) <= max_width {
        return text_str.to_owned();
    }
    let ellipsis = "...";
    let mut out = String::new();
    for ch in text_str.chars() {
        let mut candidate = out.clone();
        candidate.push(ch);
        candidate.push_str(ellipsis);
        if measure_text_width(&candidate, scale) > max_width {
            break;
        }
        out.push(ch);
    }
    out = out.trim_end().to_owned();
    out.push_str(ellipsis);
    out
}

/// Folds smart punctuation and common European Latin diacritics into crisp
/// glyphs supported by the built-in 8×16 bitmap font.
fn fold_to_font_ascii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            ' '..='~' | '·' | '♪' => out.push(ch),
            '\u{00A0}' | '\t' | '\r' | '\n' => out.push(' '),
            '‘' | '’' | '‚' | '‛' | '′' => out.push('\''),
            '“' | '”' | '„' | '‟' | '«' | '»' | '″' => out.push('"'),
            '–' | '—' | '―' | '−' | '‐' => out.push('-'),
            '…' => out.push_str("..."),
            '•' | '∙' => out.push('·'),
            '♫' | '♬' | '♩' => out.push('♪'),
            '×' => out.push('x'),
            'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' | 'Ă' | 'Ą' => out.push('A'),
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => out.push('a'),
            'Æ' => out.push_str("AE"),
            'æ' => out.push_str("ae"),
            'Ç' | 'Ć' | 'Ĉ' | 'Ċ' | 'Č' => out.push('C'),
            'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => out.push('c'),
            'Ď' | 'Đ' => out.push('D'),
            'ď' | 'đ' => out.push('d'),
            'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ĕ' | 'Ė' | 'Ę' | 'Ě' => out.push('E'),
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => out.push('e'),
            'Ğ' | 'Ĝ' | 'Ġ' | 'Ģ' => out.push('G'),
            'ğ' | 'ĝ' | 'ġ' | 'ģ' => out.push('g'),
            'Ì' | 'Í' | 'Î' | 'Ï' | 'Ĩ' | 'Ī' | 'Ĭ' | 'Į' | 'İ' => out.push('I'),
            'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => out.push('i'),
            'Ł' | 'Ĺ' | 'Ļ' | 'Ľ' => out.push('L'),
            'ł' | 'ĺ' | 'ļ' | 'ľ' => out.push('l'),
            'Ñ' | 'Ń' | 'Ņ' | 'Ň' => out.push('N'),
            'ñ' | 'ń' | 'ņ' | 'ň' => out.push('n'),
            'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō' | 'Ŏ' | 'Ő' => out.push('O'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => out.push('o'),
            'Œ' => out.push_str("OE"),
            'œ' => out.push_str("oe"),
            'Ŕ' | 'Ŗ' | 'Ř' => out.push('R'),
            'ŕ' | 'ŗ' | 'ř' => out.push('r'),
            'Ś' | 'Ŝ' | 'Ş' | 'Š' => out.push('S'),
            'ś' | 'ŝ' | 'ş' | 'š' => out.push('s'),
            'ß' => out.push_str("ss"),
            'Ţ' | 'Ť' => out.push('T'),
            'ţ' | 'ť' => out.push('t'),
            'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ũ' | 'Ū' | 'Ŭ' | 'Ů' | 'Ű' | 'Ų' => out.push('U'),
            'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => out.push('u'),
            'Ý' | 'Ÿ' | 'Ŷ' => out.push('Y'),
            'ý' | 'ÿ' | 'ŷ' => out.push('y'),
            'Ź' | 'Ż' | 'Ž' => out.push('Z'),
            'ź' | 'ż' | 'ž' => out.push('z'),
            '¡' => out.push('!'),
            '¿' => out.push('?'),
            _ => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 8×16 Original Crisp Bitmap Glyph Table (bit 7 = col 0, baseline = row 11)
// ---------------------------------------------------------------------------

const GLYPH_SPACE: [u8; 16] = [0; 16];

fn glyph_bitmap(ch: char) -> &'static [u8; 16] {
    match ch {
        ' ' => &GLYPH_SPACE,
        '!' => &[
            0x00, 0x00, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00,
            0x00, 0x00,
        ],
        '"' => &[
            0x00, 0x00, 0x66, 0x66, 0x66, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '#' => &[
            0x00, 0x00, 0x24, 0x24, 0x7E, 0x24, 0x24, 0x24, 0x7E, 0x24, 0x24, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '$' => &[
            0x00, 0x18, 0x3C, 0x66, 0x60, 0x3C, 0x1E, 0x06, 0x66, 0x3C, 0x18, 0x18, 0x00, 0x00,
            0x00, 0x00,
        ],
        '%' => &[
            0x00, 0x00, 0x62, 0x64, 0x08, 0x10, 0x10, 0x20, 0x4C, 0x8C, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '&' => &[
            0x00, 0x00, 0x38, 0x6C, 0x6C, 0x38, 0x76, 0xDC, 0xCC, 0xCC, 0xCC, 0x76, 0x00, 0x00,
            0x00, 0x00,
        ],
        '\'' => &[
            0x00, 0x00, 0x18, 0x18, 0x18, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '(' => &[
            0x00, 0x00, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00, 0x00,
            0x00, 0x00,
        ],
        ')' => &[
            0x00, 0x00, 0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00, 0x00,
            0x00, 0x00,
        ],
        '*' => &[
            0x00, 0x00, 0x00, 0x18, 0x5A, 0x3C, 0x7E, 0x3C, 0x5A, 0x18, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '+' => &[
            0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        ',' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x18, 0x30, 0x00,
            0x00, 0x00,
        ],
        '-' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x7E, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '.' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00,
            0x00, 0x00,
        ],
        '/' => &[
            0x00, 0x00, 0x06, 0x06, 0x0C, 0x0C, 0x18, 0x18, 0x30, 0x30, 0x60, 0x60, 0x00, 0x00,
            0x00, 0x00,
        ],
        '0' => &[
            0x00, 0x00, 0x3C, 0x66, 0x66, 0x6E, 0x76, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        '1' => &[
            0x00, 0x00, 0x18, 0x38, 0x78, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00, 0x00,
            0x00, 0x00,
        ],
        '2' => &[
            0x00, 0x00, 0x3C, 0x66, 0x66, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x60, 0x7E, 0x00, 0x00,
            0x00, 0x00,
        ],
        '3' => &[
            0x00, 0x00, 0x3C, 0x66, 0x06, 0x06, 0x1C, 0x06, 0x06, 0x06, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        '4' => &[
            0x00, 0x00, 0x0C, 0x1C, 0x3C, 0x6C, 0x6C, 0x7E, 0x0C, 0x0C, 0x0C, 0x0C, 0x00, 0x00,
            0x00, 0x00,
        ],
        '5' => &[
            0x00, 0x00, 0x7E, 0x60, 0x60, 0x60, 0x7C, 0x06, 0x06, 0x06, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        '6' => &[
            0x00, 0x00, 0x3C, 0x66, 0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        '7' => &[
            0x00, 0x00, 0x7E, 0x66, 0x06, 0x0C, 0x0C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x00,
            0x00, 0x00,
        ],
        '8' => &[
            0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x3C, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        '9' => &[
            0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x06, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        ':' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00,
            0x00, 0x00,
        ],
        ';' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x18, 0x18, 0x18, 0x30, 0x00,
            0x00, 0x00,
        ],
        '<' => &[
            0x00, 0x00, 0x00, 0x0C, 0x18, 0x30, 0x60, 0x30, 0x18, 0x0C, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '=' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '>' => &[
            0x00, 0x00, 0x00, 0x30, 0x18, 0x0C, 0x06, 0x0C, 0x18, 0x30, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '?' => &[
            0x00, 0x00, 0x3C, 0x66, 0x66, 0x06, 0x0C, 0x18, 0x18, 0x00, 0x18, 0x18, 0x00, 0x00,
            0x00, 0x00,
        ],
        '@' => &[
            0x00, 0x00, 0x3C, 0x66, 0xC3, 0xDB, 0xDB, 0xDB, 0xDE, 0xC0, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'A' => &[
            0x00, 0x00, 0x18, 0x3C, 0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x66, 0x00, 0x00,
            0x00, 0x00,
        ],
        'B' => &[
            0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x7C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'C' => &[
            0x00, 0x00, 0x3C, 0x66, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'D' => &[
            0x00, 0x00, 0x78, 0x6C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x6C, 0x78, 0x00, 0x00,
            0x00, 0x00,
        ],
        'E' => &[
            0x00, 0x00, 0x7E, 0x60, 0x60, 0x60, 0x7C, 0x60, 0x60, 0x60, 0x60, 0x7E, 0x00, 0x00,
            0x00, 0x00,
        ],
        'F' => &[
            0x00, 0x00, 0x7E, 0x60, 0x60, 0x60, 0x7C, 0x60, 0x60, 0x60, 0x60, 0x60, 0x00, 0x00,
            0x00, 0x00,
        ],
        'G' => &[
            0x00, 0x00, 0x3C, 0x66, 0x60, 0x60, 0x6E, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x00, 0x00,
            0x00, 0x00,
        ],
        'H' => &[
            0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x7E, 0x66, 0x66, 0x66, 0x66, 0x66, 0x00, 0x00,
            0x00, 0x00,
        ],
        'I' => &[
            0x00, 0x00, 0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'J' => &[
            0x00, 0x00, 0x1E, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x6C, 0x6C, 0x38, 0x00, 0x00,
            0x00, 0x00,
        ],
        'K' => &[
            0x00, 0x00, 0x66, 0x66, 0x6C, 0x78, 0x70, 0x78, 0x6C, 0x66, 0x66, 0x66, 0x00, 0x00,
            0x00, 0x00,
        ],
        'L' => &[
            0x00, 0x00, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x60, 0x7E, 0x00, 0x00,
            0x00, 0x00,
        ],
        'M' => &[
            0x00, 0x00, 0xC3, 0xE7, 0xFF, 0xDB, 0xDB, 0xC3, 0xC3, 0xC3, 0xC3, 0xC3, 0x00, 0x00,
            0x00, 0x00,
        ],
        'N' => &[
            0x00, 0x00, 0x66, 0x76, 0x76, 0x7E, 0x7E, 0x6E, 0x6E, 0x66, 0x66, 0x66, 0x00, 0x00,
            0x00, 0x00,
        ],
        'O' => &[
            0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'P' => &[
            0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x7C, 0x60, 0x60, 0x60, 0x60, 0x00, 0x00,
            0x00, 0x00,
        ],
        'Q' => &[
            0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x6E, 0x6C, 0x36, 0x06, 0x00,
            0x00, 0x00,
        ],
        'R' => &[
            0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0x66, 0x66, 0x00, 0x00,
            0x00, 0x00,
        ],
        'S' => &[
            0x00, 0x00, 0x3C, 0x66, 0x60, 0x60, 0x3C, 0x06, 0x06, 0x06, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'T' => &[
            0x00, 0x00, 0x7E, 0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x00,
            0x00, 0x00,
        ],
        'U' => &[
            0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'V' => &[
            0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x3C, 0x18, 0x00, 0x00,
            0x00, 0x00,
        ],
        'W' => &[
            0x00, 0x00, 0xC3, 0xC3, 0xC3, 0xC3, 0xC3, 0xDB, 0xDB, 0xFF, 0xE7, 0xC3, 0x00, 0x00,
            0x00, 0x00,
        ],
        'X' => &[
            0x00, 0x00, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x3C, 0x66, 0x66, 0x66, 0x00, 0x00,
            0x00, 0x00,
        ],
        'Y' => &[
            0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x00,
            0x00, 0x00,
        ],
        'Z' => &[
            0x00, 0x00, 0x7E, 0x7E, 0x06, 0x0C, 0x18, 0x18, 0x30, 0x60, 0x7E, 0x7E, 0x00, 0x00,
            0x00, 0x00,
        ],
        '[' => &[
            0x00, 0x00, 0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        '\\' => &[
            0x00, 0x00, 0x60, 0x60, 0x30, 0x30, 0x18, 0x18, 0x0C, 0x0C, 0x06, 0x06, 0x00, 0x00,
            0x00, 0x00,
        ],
        ']' => &[
            0x00, 0x00, 0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        '^' => &[
            0x00, 0x00, 0x18, 0x3C, 0x66, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '_' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x7E,
            0x00, 0x00,
        ],
        '`' => &[
            0x00, 0x00, 0x30, 0x18, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        'a' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3C, 0x06, 0x3E, 0x66, 0x66, 0x66, 0x3E, 0x00, 0x00,
            0x00, 0x00,
        ],
        'b' => &[
            0x00, 0x00, 0x60, 0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x7C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'c' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3C, 0x66, 0x60, 0x60, 0x60, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'd' => &[
            0x00, 0x00, 0x06, 0x06, 0x06, 0x3E, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x00, 0x00,
            0x00, 0x00,
        ],
        'e' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3C, 0x66, 0x66, 0x7E, 0x60, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'f' => &[
            0x00, 0x00, 0x1E, 0x30, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x30, 0x00, 0x00,
            0x00, 0x00,
        ],
        'g' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3E, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x66,
            0x3C, 0x00,
        ],
        'h' => &[
            0x00, 0x00, 0x60, 0x60, 0x60, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x00, 0x00,
            0x00, 0x00,
        ],
        'i' => &[
            0x00, 0x00, 0x18, 0x18, 0x00, 0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'j' => &[
            0x00, 0x00, 0x0C, 0x0C, 0x00, 0x1C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x6C, 0x6C,
            0x38, 0x00,
        ],
        'k' => &[
            0x00, 0x00, 0x60, 0x60, 0x60, 0x66, 0x6C, 0x78, 0x70, 0x78, 0x6C, 0x66, 0x00, 0x00,
            0x00, 0x00,
        ],
        'l' => &[
            0x00, 0x00, 0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'm' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0xFE, 0xDB, 0xDB, 0xDB, 0xDB, 0xDB, 0xDB, 0x00, 0x00,
            0x00, 0x00,
        ],
        'n' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x00, 0x00,
            0x00, 0x00,
        ],
        'o' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'p' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x7C, 0x66, 0x66, 0x66, 0x66, 0x66, 0x7C, 0x60, 0x60,
            0x60, 0x00,
        ],
        'q' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3E, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x06,
            0x06, 0x00,
        ],
        'r' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x6E, 0x76, 0x60, 0x60, 0x60, 0x60, 0x60, 0x00, 0x00,
            0x00, 0x00,
        ],
        's' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x3C, 0x66, 0x60, 0x3C, 0x06, 0x66, 0x3C, 0x00, 0x00,
            0x00, 0x00,
        ],
        't' => &[
            0x00, 0x00, 0x30, 0x30, 0x30, 0x7C, 0x30, 0x30, 0x30, 0x30, 0x36, 0x1C, 0x00, 0x00,
            0x00, 0x00,
        ],
        'u' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x00, 0x00,
            0x00, 0x00,
        ],
        'v' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x3C, 0x3C, 0x18, 0x00, 0x00,
            0x00, 0x00,
        ],
        'w' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0xC3, 0xC3, 0xDB, 0xDB, 0xDB, 0xFF, 0x66, 0x00, 0x00,
            0x00, 0x00,
        ],
        'x' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x3C, 0x18, 0x3C, 0x66, 0x66, 0x00, 0x00,
            0x00, 0x00,
        ],
        'y' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x66, 0x66, 0x66, 0x66, 0x66, 0x3E, 0x06, 0x06, 0x66,
            0x3C, 0x00,
        ],
        'z' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x7E, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x7E, 0x00, 0x00,
            0x00, 0x00,
        ],
        '{' => &[
            0x00, 0x00, 0x0E, 0x18, 0x18, 0x18, 0x70, 0x18, 0x18, 0x18, 0x18, 0x0E, 0x00, 0x00,
            0x00, 0x00,
        ],
        '|' => &[
            0x00, 0x00, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00, 0x00,
            0x00, 0x00,
        ],
        '}' => &[
            0x00, 0x00, 0x70, 0x18, 0x18, 0x18, 0x0E, 0x18, 0x18, 0x18, 0x18, 0x70, 0x00, 0x00,
            0x00, 0x00,
        ],
        '~' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x32, 0x7E, 0x4C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '·' => &[
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00,
        ],
        '♪' => &[
            0x00, 0x00, 0x1E, 0x1E, 0x1B, 0x18, 0x18, 0x18, 0x38, 0x78, 0x78, 0x30, 0x00, 0x00,
            0x00, 0x00,
        ],
        _ => &[
            0x00, 0x00, 0x3C, 0x66, 0x06, 0x0C, 0x18, 0x18, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00,
            0x00, 0x00,
        ],
    }
}

// ---------------------------------------------------------------------------
// Shared Color, Style & Data Helpers
// ---------------------------------------------------------------------------

fn extract_selectable_lines(lyrics: &Lyrics) -> Vec<(usize, String)> {
    if !lyrics.lines.is_empty() {
        return lyrics
            .lines
            .iter()
            .enumerate()
            .filter_map(|(idx, line)| {
                let clean = line.text.trim();
                (!clean.is_empty()).then(|| (idx, clean.to_owned()))
            })
            .collect();
    }

    lyrics
        .plain
        .as_deref()
        .map(|plain| {
            plain
                .lines()
                .enumerate()
                .filter_map(|(idx, line)| {
                    let clean = line.trim();
                    (!clean.is_empty()).then(|| (idx, clean.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn ordered_selected_texts(
    all_lines: &[(usize, String)],
    selected_indices: &[usize],
) -> Vec<String> {
    let mut out = Vec::with_capacity(selected_indices.len().min(MAX_LYRIC_CARD_LINES));
    for (idx, text_str) in all_lines {
        if selected_indices.contains(idx) {
            out.push(text_str.clone());
            if out.len() >= MAX_LYRIC_CARD_LINES {
                break;
            }
        }
    }
    out
}

fn preview_cover_url<'a>(track: &'a Track, images: &ImageCache) -> Option<&'a str> {
    if let Some(local) = track.local_cover_path.as_deref().filter(|s| !s.is_empty())
        && images.has(local)
    {
        return Some(local);
    }
    if let Some(best) = best_thumbnail(&track.thumbnails, 240)
        && images.get(best).is_some()
    {
        return Some(best);
    }
    if let Some(cached) = track
        .thumbnails
        .iter()
        .rev()
        .find(|t| !t.url.is_empty() && images.has(&t.url))
    {
        return Some(cached.url.as_str());
    }
    best_thumbnail(&track.thumbnails, 240)
        .or_else(|| track.local_cover_path.as_deref().filter(|s| !s.is_empty()))
}

fn track_artist_summary(track: &Track) -> String {
    let names: Vec<&str> = track
        .artists
        .iter()
        .map(|a| a.text.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if !names.is_empty() {
        names.join(" · ")
    } else if !track.author.trim().is_empty() {
        track.author.clone()
    } else {
        "Unknown artist".to_owned()
    }
}

fn truncate_preview(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn hairline<'a>(color: Color) -> Element<'a, UiMessage> {
    rule::horizontal(1.0)
        .style(move |_theme: &Theme| rule::Style {
            color,
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        })
        .into()
}

fn modal_card_style(p: Palette) -> container::Style {
    let base = theme::glass_card_style(p, 16.0);
    let shadow = if p.dark {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.54),
            offset: Vector::new(0.0, 14.0),
            blur_radius: 36.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.18),
            offset: Vector::new(0.0, 12.0),
            blur_radius: 30.0,
        }
    };

    container::Style {
        border: Border {
            color: p.border_strong,
            width: 1.0,
            radius: border::radius(16.0),
        },
        shadow,
        ..base
    }
}

fn preview_poster_style(glow: [Color; 3]) -> container::Style {
    let c0 = clamp_backdrop_source(glow[0]);
    let c1 = clamp_backdrop_source(glow[1]);
    let c2 = clamp_backdrop_source(glow[2]);

    let top_left = Color::from_rgb(c0[0], c0[1], c0[2]);
    let mid = Color::from_rgb(c1[0], c1[1], c1[2]);
    let deep = Color::from_rgb(
        (0.045 + c2[0] * 0.14).clamp(0.0, 1.0),
        (0.042 + c2[1] * 0.14).clamp(0.0, 1.0),
        (0.055 + c2[2] * 0.16).clamp(0.0, 1.0),
    );

    let grad = gradient::Linear::new(Radians(std::f32::consts::FRAC_PI_4 * 3.0))
        .add_stop(0.0, top_left)
        .add_stop(0.48, mid)
        .add_stop(1.0, deep);

    container::Style {
        text_color: Some(Color::WHITE),
        background: Some(Background::Gradient(Gradient::Linear(grad))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.16),
            width: 1.0,
            radius: border::radius(18.0),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.44),
            offset: Vector::new(0.0, 12.0),
            blur_radius: 28.0,
        },
        ..container::Style::default()
    }
}

fn line_row_button_style(
    p: Palette,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let active_bg = if selected {
        Some(Background::Color(p.accent.scale_alpha(if p.dark {
            0.16
        } else {
            0.12
        })))
    } else {
        Some(Background::Color(p.surface.scale_alpha(if p.dark {
            0.55
        } else {
            0.72
        })))
    };
    let hover_bg = if selected {
        p.accent.scale_alpha(if p.dark { 0.22 } else { 0.17 })
    } else {
        p.raise
    };
    let press_bg = if selected {
        p.accent.scale_alpha(if p.dark { 0.28 } else { 0.22 })
    } else {
        p.raise2
    };

    move |_theme, status| {
        let radius = border::radius(10.0);
        match status {
            button::Status::Active => button::Style {
                background: active_bg,
                text_color: p.ink,
                border: Border {
                    color: if selected {
                        p.accent.scale_alpha(0.42)
                    } else {
                        p.border
                    },
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(hover_bg)),
                text_color: p.ink,
                border: Border {
                    color: if selected {
                        p.accent.scale_alpha(0.56)
                    } else {
                        p.border_strong
                    },
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(press_bg)),
                text_color: p.ink,
                border: Border {
                    color: p.accent.scale_alpha(0.56),
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.surface.scale_alpha(0.32))),
                text_color: p.ink3,
                border: Border {
                    color: p.border.scale_alpha(0.45),
                    width: 1.0,
                    radius,
                },
                ..button::Style::default()
            },
        }
    }
}

fn secondary_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let base_border = Border {
            color: p.border,
            width: 1.0,
            radius: border::radius(10.0),
        };
        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.raise)),
                text_color: p.ink,
                border: base_border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.raise2)),
                text_color: p.ink,
                border: Border {
                    color: p.border_strong,
                    ..base_border
                },
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.surface)),
                text_color: p.ink,
                border: Border {
                    color: p.border_strong,
                    ..base_border
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.surface.scale_alpha(0.55))),
                text_color: p.ink3,
                border: Border {
                    color: p.border.scale_alpha(0.55),
                    ..base_border
                },
                ..button::Style::default()
            },
        }
    }
}

#[inline]
fn sanitize_dim(v: f32, fallback: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        fallback
    }
}

#[inline]
fn sanitize_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn color_to_rgb_f32(c: Color) -> [f32; 3] {
    [sanitize_unit(c.r), sanitize_unit(c.g), sanitize_unit(c.b)]
}

fn clamp_backdrop_source(c: Color) -> [f32; 3] {
    let mut rgb = color_to_rgb_f32(c);
    let lum = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    if lum > 0.42 {
        let scale = 0.42 / lum;
        for ch in &mut rgb {
            *ch *= scale;
        }
    }
    rgb
}

fn brighten_color(c: Color, lift: f32) -> Color {
    let t = sanitize_unit(lift);
    Color::from_rgb(
        sanitize_unit(c.r) + (1.0 - sanitize_unit(c.r)) * t,
        sanitize_unit(c.g) + (1.0 - sanitize_unit(c.g)) * t,
        sanitize_unit(c.b) + (1.0 - sanitize_unit(c.b)) * t,
    )
}

#[inline]
fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn interleaved_gradient_noise(x: f32, y: f32) -> f32 {
    let dot = 0.067_110_56 * x + 0.005_837_15 * y;
    (52.982_918 * dot.fract()).fract()
}

#[inline]
fn to_u8(v: f32) -> u8 {
    (sanitize_unit(v) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::LyricLine;

    #[test]
    fn render_lyric_card_png_produces_valid_1080x1350_png_with_and_without_artwork() {
        let dark = Palette::forced_dark(Seed {
            hue: 220.0,
            chroma: 0.16,
            vivid: true,
        });

        let lines = vec![
            "Midnight city lights drift past the glass".to_owned(),
            "Holding on to echoes that outlast the dark".to_owned(),
            "Every quiet chord finds its way back home".to_owned(),
        ];

        // Without artwork bytes (fallback music emblem).
        let bytes_no_art = render_lyric_card_png(
            "Electric Horizons",
            "Aurora Signal",
            &lines,
            None,
            dark.glow,
        )
        .expect("render png without artwork");

        assert!(bytes_no_art.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
        let decoded = image::load_from_memory(&bytes_no_art).expect("decode rendered png");
        assert_eq!(decoded.width(), CARD_PNG_W);
        assert_eq!(decoded.height(), CARD_PNG_H);

        // With synthetic artwork PNG bytes.
        let mut cover_img = RgbaImage::new(64, 48);
        for (x, y, px) in cover_img.enumerate_pixels_mut() {
            *px = Rgba([((x * 4) % 256) as u8, ((y * 5) % 256) as u8, 200, 255]);
        }
        let mut cover_bytes = Vec::new();
        PngEncoder::new(&mut cover_bytes)
            .write_image(cover_img.as_raw(), 64, 48, ExtendedColorType::Rgba8)
            .expect("encode synthetic cover");

        let bytes_with_art = render_lyric_card_png(
            "Café Mélodie — Extended Mix",
            "Léon & Zoë",
            &lines,
            Some(&cover_bytes),
            dark.glow,
        )
        .expect("render png with artwork");

        let decoded_art = image::load_from_memory(&bytes_with_art).expect("decode art png");
        assert_eq!(decoded_art.width(), CARD_PNG_W);
        assert_eq!(decoded_art.height(), CARD_PNG_H);
        assert_ne!(
            decoded.to_rgba8().get_pixel(140, 140),
            decoded_art.to_rgba8().get_pixel(140, 140)
        );
    }

    #[test]
    fn fold_to_font_ascii_handles_smart_punctuation_and_diacritics() {
        assert_eq!(
            fold_to_font_ascii("“Don’t stop — café…”"),
            "\"Don't stop - cafe...\""
        );
        assert_eq!(fold_to_font_ascii("Über Straße · ♪"), "Uber Strasse · ♪");
    }

    #[test]
    fn extract_and_order_selected_lines_handles_synced_and_plain_lyrics() {
        let synced = Lyrics {
            lines: vec![
                LyricLine {
                    start_secs: 0.0,
                    end_secs: 3.0,
                    text: "First line".to_owned(),
                },
                LyricLine {
                    start_secs: 3.0,
                    end_secs: 4.0,
                    text: "   ".to_owned(),
                },
                LyricLine {
                    start_secs: 4.0,
                    end_secs: 8.0,
                    text: "Third line".to_owned(),
                },
            ],
            plain: None,
            source: None,
            borrowed: false,
            unsure: false,
        };

        let extracted = extract_selectable_lines(&synced);
        assert_eq!(
            extracted,
            vec![(0, "First line".to_owned()), (2, "Third line".to_owned())]
        );

        let ordered = ordered_selected_texts(&extracted, &[2, 0]);
        assert_eq!(
            ordered,
            vec!["First line".to_owned(), "Third line".to_owned()]
        );
    }

    #[test]
    fn overlay_returns_none_when_picker_closed_and_some_when_open() {
        let mut state = UiState::default();
        assert!(lyric_card_overlay(&state).is_none());

        state.lyrics.card_picker_open = true;
        assert!(lyric_card_overlay(&state).is_some());
    }
}

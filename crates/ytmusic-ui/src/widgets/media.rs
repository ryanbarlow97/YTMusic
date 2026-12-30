//! Core media, typography, loading placeholder, and feedback widgets for `ytmusic-ui`.

use iced::widget::{
    Column, Row, button, canvas, container, image, opaque, scrollable, space, text,
};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Font, Length, Padding, Point,
    Rectangle, Renderer, Size, Theme, alignment, border, font, mouse,
};
use ytmusic_core::Chip;

use crate::icons;
use crate::image_cache::ImageCache;
use crate::theme::{self, Palette};

const BOLD_FONT: Font = Font {
    weight: font::Weight::Bold,
    ..Font::DEFAULT
};

const SEMIBOLD_FONT: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};

const MEDIUM_FONT: Font = Font {
    weight: font::Weight::Medium,
    ..Font::DEFAULT
};

/// Floating notification pill displayed by [`toast_stack`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub message: String,
    pub is_error: bool,
    pub action_label: Option<String>,
}

impl Toast {
    /// Creates an informational toast notification.
    pub fn info(id: u64, message: impl Into<String>) -> Self {
        Self {
            id,
            message: message.into(),
            is_error: false,
            action_label: None,
        }
    }

    /// Creates an error toast notification styled with the danger accent.
    pub fn error(id: u64, message: impl Into<String>) -> Self {
        Self {
            id,
            message: message.into(),
            is_error: true,
            action_label: None,
        }
    }

    /// Attaches an optional action pill button label to this toast.
    #[must_use]
    pub fn with_action(mut self, label: impl Into<String>) -> Self {
        self.action_label = Some(label.into());
        self
    }
}

/// Renders square album, track, or artist artwork clipped cleanly to rounded or
/// circular bounds, falling back to a music-note placeholder until cached.
pub fn cover<'a, M: 'a>(
    url: Option<&str>,
    size: f32,
    radius: f32,
    round: bool,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, M> {
    let side = sanitize_dim(size, 48.0);
    let corner_radius = if round {
        side * 0.5
    } else {
        sanitize_radius(radius).min(side * 0.5)
    };
    cover_box(url, side, side, corner_radius, images, palette)
}

/// Renders rectangular (e.g. 16:9 video or banner) artwork clipped cleanly to
/// rounded corners, falling back to a music-note placeholder until cached.
pub fn cover_rect<'a, M: 'a>(
    url: Option<&str>,
    width: f32,
    height: f32,
    radius: f32,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, M> {
    let w = sanitize_dim(width, 160.0);
    let h = sanitize_dim(height, 90.0);
    let corner_radius = sanitize_radius(radius).min(w.min(h) * 0.5);
    cover_box(url, w, h, corner_radius, images, palette)
}

/// Renders a bold headline whose font size scales smoothly from `max_size`
/// (for short titles `<= 24` chars) down to `min_size` for long titles,
/// using a tight `1.12` line height with deterministic sizing and zero layout jitter.
pub fn fit_title<'a, M: 'a>(
    title: &'a str,
    max_size: f32,
    min_size: f32,
    color: Color,
) -> Element<'a, M> {
    let font_size = fit_title_size(title, max_size, min_size);

    text(title)
        .size(font_size)
        .font(BOLD_FONT)
        .line_height(1.12_f32)
        .color(color)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::WordOrGlyph)
        .into()
}

/// Renders a horizontally scrollable strip of tactile filter pill chips without
/// horizontal overflow.
pub fn chips_bar<'a, M: Clone + 'a>(
    chips: &'a [Chip],
    palette: Palette,
    on_select: impl Fn(usize, &Chip) -> M + 'a,
) -> Element<'a, M> {
    if chips.is_empty() {
        return space().into();
    }

    let mut strip: Row<'a, M> = Row::with_capacity(chips.len())
        .spacing(8.0)
        .align_y(Alignment::Center)
        .padding(Padding {
            top: 2.0,
            right: 2.0,
            bottom: 8.0,
            left: 2.0,
        });

    for (idx, chip) in chips.iter().enumerate() {
        let label = text(chip.text.as_str())
            .size(13.0)
            .font(if chip.selected {
                SEMIBOLD_FONT
            } else {
                MEDIUM_FONT
            })
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None);

        let pill = button(label)
            .padding([7.0_f32, 15.0_f32])
            .on_press(on_select(idx, chip))
            .style(theme::pill_button_style(palette, chip.selected));

        strip = strip.push(pill);
    }

    scrollable(strip)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new()
                .width(4.0)
                .scroller_width(4.0)
                .margin(0.0),
        ))
        .width(Length::Fill)
        .style(theme::subtle_scrollable_style(palette))
        .into()
}

/// Draws a crisp 3-bar animated audio equalizer indicator via `iced::widget::canvas`.
///
/// Bars smoothly oscillate with independent sine harmonics when `playing` is `true`,
/// and rest calmly at low heights when paused.
pub fn playing_bars<'a, M: 'a>(
    phase: f32,
    playing: bool,
    color: Color,
    size: f32,
) -> Element<'a, M> {
    let side = sanitize_dim(size, 16.0);
    let safe_phase = if phase.is_finite() { phase } else { 0.0 };

    canvas(PlayingBarsProgram {
        phase: safe_phase,
        playing,
        color,
    })
    .width(Length::Fixed(side))
    .height(Length::Fixed(side))
    .into()
}

/// Renders a wrapping grid of subtle rounded card loading placeholders.
pub fn skeleton_cards<'a, M: 'a>(count: usize, palette: Palette) -> Element<'a, M> {
    if count == 0 {
        return space().into();
    }

    const TITLE_WIDTHS: [f32; 4] = [116.0, 96.0, 128.0, 106.0];
    const SUBTITLE_WIDTHS: [f32; 4] = [78.0, 92.0, 66.0, 84.0];

    let mut cards: Row<'a, M> = Row::with_capacity(count).spacing(16.0).width(Length::Fill);

    for i in 0..count {
        let title_w = TITLE_WIDTHS[i % TITLE_WIDTHS.len()];
        let sub_w = SUBTITLE_WIDTHS[i % SUBTITLE_WIDTHS.len()];

        let card_body: Column<'a, M> = Column::new()
            .spacing(8.0)
            .width(Length::Fixed(148.0))
            .push(skeleton_box(
                Length::Fixed(148.0),
                148.0,
                10.0,
                palette.raise,
            ))
            .push(skeleton_box(
                Length::Fixed(title_w),
                13.0,
                6.0,
                palette.raise,
            ))
            .push(skeleton_box(
                Length::Fixed(sub_w),
                10.0,
                5.0,
                palette.raise.scale_alpha(0.65),
            ));

        let card = container(card_body)
            .padding(10.0_f32)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.surface)),
                border: Border {
                    color: palette.border,
                    width: 1.0,
                    radius: border::radius(14.0),
                },
                ..container::Style::default()
            });

        cards = cards.push(card);
    }

    cards.wrap().vertical_spacing(16.0).into()
}

/// Renders a vertical stack of subtle rounded track-row loading placeholders.
pub fn skeleton_rows<'a, M: 'a>(count: usize, palette: Palette) -> Element<'a, M> {
    if count == 0 {
        return space().into();
    }

    const TITLE_PORTIONS: [u16; 4] = [62, 78, 52, 70];
    const SUBTITLE_PORTIONS: [u16; 4] = [38, 48, 32, 42];

    let mut rows: Column<'a, M> = Column::with_capacity(count)
        .spacing(8.0)
        .width(Length::Fill);

    for i in 0..count {
        let title_p = TITLE_PORTIONS[i % TITLE_PORTIONS.len()];
        let sub_p = SUBTITLE_PORTIONS[i % SUBTITLE_PORTIONS.len()];

        let title_bar: Row<'a, M> = Row::new()
            .width(Length::Fill)
            .push(skeleton_box(
                Length::FillPortion(title_p),
                13.0,
                6.0,
                palette.raise,
            ))
            .push(space().width(Length::FillPortion(100 - title_p)));

        let subtitle_bar: Row<'a, M> = Row::new()
            .width(Length::Fill)
            .push(skeleton_box(
                Length::FillPortion(sub_p),
                10.0,
                5.0,
                palette.raise.scale_alpha(0.65),
            ))
            .push(space().width(Length::FillPortion(100 - sub_p)));

        let text_lines = Column::new()
            .spacing(6.0)
            .width(Length::Fill)
            .max_width(340.0)
            .push(title_bar)
            .push(subtitle_bar);

        let row_content: Row<'a, M> = Row::new()
            .spacing(12.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .push(skeleton_box(
                Length::Fixed(44.0),
                44.0,
                8.0,
                palette.raise,
            ))
            .push(container(text_lines).width(Length::Fill))
            .push(skeleton_box(
                Length::Fixed(36.0),
                10.0,
                5.0,
                palette.raise.scale_alpha(0.55),
            ));

        let row_card = container(row_content)
            .width(Length::Fill)
            .padding([10.0_f32, 12.0_f32])
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.surface)),
                border: Border {
                    color: palette.border,
                    width: 1.0,
                    radius: border::radius(10.0),
                },
                ..container::Style::default()
            });

        rows = rows.push(row_card);
    }

    rows.into()
}

/// Renders floating glass toast pills stacked neatly at bottom-right above the dock.
///
/// Outside the toast pills, pointer events pass straight through to underlying content;
/// clicks on a toast surface itself are captured so they never trigger widgets beneath it.
pub fn toast_stack<'a, M: Clone + 'a>(
    toasts: &'a [Toast],
    palette: Palette,
    on_dismiss: impl Fn(u64) -> M + 'a,
    on_action: impl Fn(u64) -> M + 'a,
) -> Element<'a, M> {
    if toasts.is_empty() {
        return space().into();
    }

    let mut stack_col: Column<'a, M> = Column::with_capacity(toasts.len())
        .spacing(8.0)
        .width(Length::Fill)
        .max_width(380.0)
        .align_x(alignment::Horizontal::Right);

    for toast in toasts {
        let icon = if toast.is_error {
            icons::alert(16.0, palette.danger)
        } else {
            icons::info(16.0, palette.accent)
        };

        let msg = text(toast.message.as_str())
            .size(13.0)
            .line_height(1.3_f32)
            .color(palette.ink)
            .width(Length::Fill)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph);

        let mut content_row = Row::new()
            .spacing(10.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .push(icon)
            .push(msg);

        if let Some(action_label) = toast.action_label.as_deref().filter(|s| !s.is_empty()) {
            let action_btn = button(
                text(action_label)
                    .size(12.0)
                    .font(SEMIBOLD_FONT)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            )
            .padding([5.0_f32, 11.0_f32])
            .on_press(on_action(toast.id))
            .style(theme::pill_button_style(palette, false));

            content_row = content_row.push(action_btn);
        }

        let dismiss_btn = button(icons::close(14.0, palette.ink2))
            .padding(6.0_f32)
            .on_press(on_dismiss(toast.id))
            .style(theme::ghost_button_style(palette));

        content_row = content_row.push(dismiss_btn);

        let is_error = toast.is_error;
        let card = container(content_row)
            .width(Length::Fill)
            .padding(Padding {
                top: 10.0,
                right: 10.0,
                bottom: 10.0,
                left: 14.0,
            })
            .style(move |_theme: &Theme| {
                let mut style = theme::glass_card_style(palette, 14.0);
                if is_error {
                    style.border.color = palette.danger.scale_alpha(0.55);
                }
                style
            });

        stack_col = stack_col.push(opaque(card));
    }

    container(stack_col)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(alignment::Horizontal::Right)
        .align_y(alignment::Vertical::Bottom)
        .padding(Padding {
            top: 16.0,
            right: 20.0,
            bottom: 96.0,
            left: 20.0,
        })
        .into()
}

/// Renders a centered empty-state view with a circular icon badge, title,
/// descriptive subtitle, and optional call-to-action element.
pub fn empty_state<'a, M: 'a>(
    icon: iced::widget::Text<'a, Theme>,
    title: &'a str,
    subtitle: &'a str,
    action: Option<Element<'a, M>>,
    palette: Palette,
) -> Element<'a, M> {
    let badge = container(icon)
        .center_x(Length::Fixed(64.0))
        .center_y(Length::Fixed(64.0))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(palette.raise)),
            border: Border {
                color: palette.border,
                width: 1.0,
                radius: border::radius(32.0),
            },
            ..container::Style::default()
        });

    let title_el = text(title)
        .size(18.0)
        .font(BOLD_FONT)
        .line_height(1.2_f32)
        .color(palette.ink)
        .align_x(alignment::Horizontal::Center)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::WordOrGlyph);

    let mut body: Column<'a, M> = Column::new()
        .spacing(10.0)
        .align_x(Alignment::Center)
        .max_width(420.0)
        .push(badge)
        .push(title_el);

    if !subtitle.is_empty() {
        let subtitle_el = text(subtitle)
            .size(13.5)
            .line_height(1.45_f32)
            .color(palette.ink2)
            .align_x(alignment::Horizontal::Center)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph);

        body = body.push(subtitle_el);
    }

    if let Some(action_el) = action {
        body = body.push(container(action_el).padding(Padding {
            top: 8.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        }));
    }

    container(body)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding::from([40.0_f32, 24.0_f32]))
        .align_x(alignment::Horizontal::Center)
        .align_y(alignment::Vertical::Center)
        .into()
}

// ---------------------------------------------------------------------------
// Internal helpers & canvas program
// ---------------------------------------------------------------------------

#[inline]
fn sanitize_dim(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value.max(1.0)
    } else {
        fallback
    }
}

#[inline]
fn sanitize_radius(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

fn cover_box<'a, M: 'a>(
    url: Option<&str>,
    width: f32,
    height: f32,
    corner_radius: f32,
    images: &'a ImageCache,
    palette: Palette,
) -> Element<'a, M> {
    if let Some(handle) = url
        .filter(|u| !u.is_empty())
        .and_then(|u| images.get(u))
        .cloned()
    {
        let img = image(handle)
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .content_fit(ContentFit::Cover)
            .border_radius(border::radius(corner_radius));

        container(img)
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.raise)),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: border::radius(corner_radius),
                },
                ..container::Style::default()
            })
            .into()
    } else {
        let icon_size = (width.min(height) * 0.36).max(8.0);

        container(icons::music(icon_size, palette.ink3))
            .center_x(Length::Fixed(width))
            .center_y(Length::Fixed(height))
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.raise)),
                border: Border {
                    color: palette.border,
                    width: 1.0,
                    radius: border::radius(corner_radius),
                },
                ..container::Style::default()
            })
            .into()
    }
}

fn fit_title_size(title: &str, max_size: f32, min_size: f32) -> f32 {
    let hi = if max_size.is_finite() {
        max_size.max(1.0)
    } else {
        24.0
    };
    let lo = if min_size.is_finite() {
        min_size.max(1.0)
    } else {
        14.0
    };
    let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };

    let chars = title.trim().chars().count();
    if chars <= 24 {
        return hi;
    }

    let t = ((chars - 24) as f32 / 60.0).clamp(0.0, 1.0);
    let eased = 1.0 - (1.0 - t).powf(1.35);
    let raw = hi - (hi - lo) * eased;
    ((raw * 2.0).round() * 0.5).clamp(lo, hi)
}

fn skeleton_box<'a, M: 'a>(
    width: Length,
    height: f32,
    radius: f32,
    fill: Color,
) -> Element<'a, M> {
    container(space())
        .width(width)
        .height(Length::Fixed(height))
        .style(move |_theme: &Theme| container::Style {
            background: Some(Background::Color(fill)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(radius),
            },
            ..container::Style::default()
        })
        .into()
}

fn playing_bar_ratios(phase: f32, playing: bool) -> [f32; 3] {
    if !playing {
        return [0.24, 0.36, 0.20];
    }

    let p = if phase.is_finite() { phase } else { 0.0 };
    let b0 = 0.5 + 0.5 * (p * 1.00).sin();
    let b1 = 0.5 + 0.5 * (p * 1.37 + 2.09).sin();
    let b2 = 0.5 + 0.5 * (p * 0.83 + 4.19).sin();

    [0.22 + 0.72 * b0, 0.28 + 0.72 * b1, 0.20 + 0.70 * b2]
}

#[derive(Debug, Clone, Copy)]
struct PlayingBarsProgram {
    phase: f32,
    playing: bool,
    color: Color,
}

impl<M> canvas::Program<M> for PlayingBarsProgram {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let w = bounds.width;
        let h = bounds.height;
        if w <= 0.0 || h <= 0.0 {
            return vec![frame.into_geometry()];
        }

        let ratios = playing_bar_ratios(self.phase, self.playing);
        let bar_w = (w * 0.22).max(1.5);
        let gap = (w * 0.11).max(1.0);
        let total_w = bar_w * 3.0 + gap * 2.0;
        let start_x = ((w - total_w) * 0.5).max(0.0);
        let max_h = (h * 0.86).max(2.0);
        let bottom_y = h - (h - max_h) * 0.5;
        let radius = border::radius(bar_w * 0.5);

        for (i, &ratio) in ratios.iter().enumerate() {
            let bar_h = (max_h * ratio).max(bar_w.min(max_h));
            let x = start_x + (i as f32) * (bar_w + gap);
            let y = bottom_y - bar_h;
            let bar_path = canvas::Path::rounded_rectangle(
                Point::new(x, y),
                Size::new(bar_w, bar_h),
                radius,
            );
            frame.fill(&bar_path, self.color);
        }

        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytmusic_core::BrowseTarget;

    #[derive(Debug, Clone)]
    #[allow(dead_code)]
    enum TestMsg {
        SelectChip(usize),
        DismissToast(u64),
        ToastAction(u64),
        Retry,
    }

    #[test]
    fn fit_title_size_scales_smoothly_and_handles_edge_cases() {
        assert_eq!(fit_title_size("Short Title", 36.0, 20.0), 36.0);
        assert_eq!(fit_title_size("   123456789012345678901234   ", 36.0, 20.0), 36.0);
        assert!(fit_title_size(&"a".repeat(30), 36.0, 20.0) < 36.0);
        // 24 multi-byte Unicode characters must be counted by char, not UTF-8 byte length.
        let unicode_24: String = "音楽".repeat(12);
        assert_eq!(unicode_24.chars().count(), 24);
        assert_eq!(fit_title_size(&unicode_24, 36.0, 20.0), 36.0);

        let mut prev = 36.0_f32;
        for len in [24usize, 30, 40, 54, 70, 84, 120] {
            let title = "a".repeat(len);
            let size = fit_title_size(&title, 36.0, 20.0);
            assert!(size <= prev, "size should decrease monotonically at len={len}");
            assert!((20.0..=36.0).contains(&size));
            prev = size;
        }
        assert_eq!(fit_title_size(&"a".repeat(120), 36.0, 20.0), 20.0);

        // Defensive handling of inverted bounds and NaN.
        assert_eq!(fit_title_size("Short", 18.0, 32.0), 32.0);
        assert!(fit_title_size("Short", f32::NAN, f32::NAN).is_finite());
    }

    #[test]
    fn playing_bar_ratios_paused_and_animated_bounds() {
        let paused_a = playing_bar_ratios(0.0, false);
        let paused_b = playing_bar_ratios(5.5, false);
        assert_eq!(paused_a, paused_b);
        for &r in &paused_a {
            assert!((0.15..=0.40).contains(&r));
        }

        let r0 = playing_bar_ratios(0.0, true);
        let r1 = playing_bar_ratios(1.5, true);
        assert_ne!(r0, r1);
        for step in 0..40 {
            let phase = step as f32 * 0.25;
            for &r in &playing_bar_ratios(phase, true) {
                assert!((0.18..=1.0).contains(&r), "ratio out of range: {r}");
            }
        }

        for &r in &playing_bar_ratios(f32::NAN, true) {
            assert!(r.is_finite() && (0.18..=1.0).contains(&r));
        }
    }

    #[test]
    fn widget_builders_construct_cleanly_for_dark_and_light_palettes() {
        let mut cache = ImageCache::new();
        cache.insert(
            "https://example.invalid/art.png".to_owned(),
            image::Handle::from_rgba(2, 2, vec![255_u8; 16]),
        );

        let chips = vec![
            Chip {
                text: "Energize".to_owned(),
                selected: true,
                browse: BrowseTarget {
                    id: "FEmusic_moods".to_owned(),
                    params: None,
                    kind: None,
                },
            },
            Chip {
                text: "Focus".to_owned(),
                selected: false,
                browse: BrowseTarget {
                    id: "FEmusic_moods".to_owned(),
                    params: Some("focus".to_owned()),
                    kind: None,
                },
            },
        ];

        let toasts = vec![
            Toast::info(1, "Added to queue"),
            Toast::error(2, "Could not load stream").with_action("Retry"),
        ];

        for dark in [true, false] {
            let palette = Palette::build(theme::Seed::DEFAULT, dark);

            let _c_hit: Element<'_, TestMsg> = cover(
                Some("https://example.invalid/art.png"),
                64.0,
                10.0,
                false,
                &cache,
                palette,
            );
            let _c_round: Element<'_, TestMsg> =
                cover(None, 48.0, 8.0, true, &cache, palette);
            let _c_rect: Element<'_, TestMsg> = cover_rect(
                Some("https://example.invalid/art.png"),
                320.0,
                180.0,
                12.0,
                &cache,
                palette,
            );
            let _title: Element<'_, TestMsg> =
                fit_title("A Longer Album Title For Sizing", 32.0, 18.0, palette.ink);
            let _chips_empty: Element<'_, TestMsg> =
                chips_bar(&[], palette, |idx, _| TestMsg::SelectChip(idx));
            let _chips_filled: Element<'_, TestMsg> =
                chips_bar(&chips, palette, |idx, _| TestMsg::SelectChip(idx));
            let _bars_on: Element<'_, TestMsg> = playing_bars(1.2, true, palette.accent, 16.0);
            let _bars_off: Element<'_, TestMsg> = playing_bars(1.2, false, palette.ink2, 16.0);
            let _sk_cards_0: Element<'_, TestMsg> = skeleton_cards(0, palette);
            let _sk_cards: Element<'_, TestMsg> = skeleton_cards(6, palette);
            let _sk_rows_0: Element<'_, TestMsg> = skeleton_rows(0, palette);
            let _sk_rows: Element<'_, TestMsg> = skeleton_rows(5, palette);
            let _toasts_empty: Element<'_, TestMsg> =
                toast_stack(&[], palette, TestMsg::DismissToast, TestMsg::ToastAction);
            let _toasts_filled: Element<'_, TestMsg> =
                toast_stack(&toasts, palette, TestMsg::DismissToast, TestMsg::ToastAction);
            let _empty_no_action: Element<'_, TestMsg> = empty_state(
                icons::music(26.0, palette.ink3),
                "Nothing playing",
                "Pick a song or album to start listening.",
                None,
                palette,
            );
            let action: Element<'_, TestMsg> = button(text("Retry").size(13.0))
                .on_press(TestMsg::Retry)
                .style(theme::accent_button_style(palette))
                .into();
            let _empty_with_action: Element<'_, TestMsg> = empty_state(
                icons::wifi_off(26.0, palette.ink3),
                "You are offline",
                "Reconnect to browse YouTube Music.",
                Some(action),
                palette,
            );
        }
    }
}

//! Core media, typography, loading placeholder, and feedback widgets for `ytmusic-ui`.

use iced::widget::{
    Column, Row, button, canvas, container, image, opaque, rich_text, scrollable, space, span, text,
};
use iced::{
    Alignment, Background, Border, Color, ContentFit, Element, Length, Padding, Point, Rectangle,
    Renderer, Shadow, Size, Theme, Vector, alignment, border, mouse,
};
use ytmusic_core::Chip;

use crate::icons;
use crate::image_cache::ImageCache;
use crate::theme::{self, Palette};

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
/// circular bounds, falling back to a subtle sleeve placeholder until cached.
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
    cover_box(url, side, side, corner_radius, round, images, palette)
}

/// Renders rectangular (e.g. 16:9 video or banner) artwork clipped cleanly to
/// rounded corners, falling back to a subtle sleeve placeholder until cached.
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
    cover_box(url, w, h, corner_radius, false, images, palette)
}

/// Renders an ExtraBold display headline whose font size scales smoothly from
/// `max_size` (for short titles `<= 24` chars) down to `min_size` for long titles,
/// using a tight `1.04` line height with deterministic sizing and zero layout jitter.
pub fn fit_title<'a, M: 'a>(
    title: &'a str,
    max_size: f32,
    min_size: f32,
    color: Color,
) -> Element<'a, M> {
    let font_size = fit_title_size(title, max_size, min_size);

    text(title)
        .size(font_size)
        .font(theme::FONT_EXTRABOLD)
        .line_height(1.04_f32)
        .color(color)
        .shaping(text::Shaping::Auto)
        .wrapping(text::Wrapping::WordOrGlyph)
        .into()
}

/// Renders a horizontally scrollable strip of borderless filter pill chips
/// without horizontal overflow.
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
        .padding(Padding::ZERO);

    for (idx, chip) in chips.iter().enumerate() {
        let label = container(
            text(chip.text.as_str())
                .size(14.0)
                .font(theme::FONT_SEMIBOLD)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        )
        .height(Length::Fill)
        .align_y(alignment::Vertical::Center);

        let pill = button(label)
            .height(Length::Fixed(34.0))
            .padding([0.0_f32, 15.0_f32])
            .on_press(on_select(idx, chip))
            .style(chip_button_style(palette, chip.selected));

        strip = strip.push(pill);
    }

    scrollable(strip)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::hidden(),
        ))
        .width(Length::Fill)
        .style(hidden_scrollable_style)
        .into()
}

/// Draws a crisp 3-bar animated audio equalizer indicator via `iced::widget::canvas`.
///
/// Matches `PlayingBars.vue` 13×14 proportions (3 equal bars with 2px gaps), oscillating
/// between `0.25` and `1.0` at staggered periods when `playing` is `true`, and resting at
/// `[0.45, 0.85, 0.60]` when paused.
pub fn playing_bars<'a, M: 'a>(
    phase: f32,
    playing: bool,
    color: Color,
    size: f32,
) -> Element<'a, M> {
    let h = sanitize_dim(size, 14.0);
    let w = (h * (13.0 / 14.0)).round().max(3.0);
    let safe_phase = if phase.is_finite() { phase } else { 0.0 };

    canvas(PlayingBarsProgram {
        phase: safe_phase,
        playing,
        color,
    })
    .width(Length::Fixed(w))
    .height(Length::Fixed(h))
    .into()
}

/// Renders a wrapping grid of borderless rounded card loading placeholders.
pub fn skeleton_cards<'a, M: 'a>(count: usize, palette: Palette) -> Element<'a, M> {
    if count == 0 {
        return space().into();
    }

    const TITLE_WIDTHS: [f32; 4] = [116.0, 96.0, 128.0, 106.0];
    const SUBTITLE_WIDTHS: [f32; 4] = [78.0, 92.0, 66.0, 84.0];

    let mut cards: Row<'a, M> = Row::with_capacity(count).spacing(4.0).width(Length::Fill);

    for i in 0..count {
        let title_w = TITLE_WIDTHS[i % TITLE_WIDTHS.len()];
        let sub_w = SUBTITLE_WIDTHS[i % SUBTITLE_WIDTHS.len()];

        let card_body: Column<'a, M> = Column::new()
            .spacing(8.0)
            .width(Length::Fixed(152.0))
            .push(skeleton_box(
                Length::Fixed(152.0),
                152.0,
                10.0,
                palette.ink.scale_alpha(0.07),
            ))
            .push(skeleton_box(
                Length::Fixed(title_w),
                13.0,
                6.0,
                palette.ink.scale_alpha(0.08),
            ))
            .push(skeleton_box(
                Length::Fixed(sub_w),
                10.0,
                5.0,
                palette.ink.scale_alpha(0.05),
            ));

        let card = container(card_body).padding(12.0_f32);
        cards = cards.push(card);
    }

    cards.wrap().vertical_spacing(12.0).into()
}

/// Renders a vertical stack of borderless track-row loading placeholders.
pub fn skeleton_rows<'a, M: 'a>(count: usize, palette: Palette) -> Element<'a, M> {
    if count == 0 {
        return space().into();
    }

    const TITLE_PORTIONS: [u16; 4] = [62, 78, 52, 70];
    const SUBTITLE_PORTIONS: [u16; 4] = [38, 48, 32, 42];

    let mut rows: Column<'a, M> = Column::with_capacity(count)
        .spacing(2.0)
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
                palette.ink.scale_alpha(0.08),
            ))
            .push(space().width(Length::FillPortion(100 - title_p)));

        let subtitle_bar: Row<'a, M> = Row::new()
            .width(Length::Fill)
            .push(skeleton_box(
                Length::FillPortion(sub_p),
                10.0,
                5.0,
                palette.ink.scale_alpha(0.05),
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
                7.0,
                palette.ink.scale_alpha(0.07),
            ))
            .push(container(text_lines).width(Length::Fill))
            .push(skeleton_box(
                Length::Fixed(36.0),
                10.0,
                5.0,
                palette.ink.scale_alpha(0.05),
            ));

        let row_card = container(row_content)
            .width(Length::Fill)
            .padding([6.0_f32, 12.0_f32]);

        rows = rows.push(row_card);
    }

    rows.into()
}

/// Renders crisp inverted floating toast pills stacked above the dock.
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
        .align_x(alignment::Horizontal::Center);

    let error_icon_color = if palette.dark {
        theme::oklch_to_color(0.48, 0.20, 24.0, 1.0)
    } else {
        theme::oklch_to_color(0.70, 0.20, 24.0, 1.0)
    };

    for toast in toasts {
        let msg = text(toast.message.as_str())
            .size(14.0)
            .font(theme::FONT_MEDIUM)
            .line_height(1.4_f32)
            .color(palette.well)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::WordOrGlyph);

        let lead: Element<'a, M> = if toast.is_error {
            Row::new()
                .spacing(8.0)
                .align_y(Alignment::Center)
                .push(icons::alert(15.0, error_icon_color))
                .push(msg)
                .into()
        } else {
            msg.into()
        };

        let mut content_row = Row::new()
            .spacing(16.0)
            .align_y(Alignment::Center)
            .push(lead);

        if let Some(action_label) = toast.action_label.as_deref().filter(|s| !s.is_empty()) {
            let action_text: Element<'a, M> =
                rich_text::<(), M, Theme, Renderer>([
                    span::<(), iced::Font>(action_label).underline(true)
                ])
                .size(14.0)
                .font(theme::FONT_BOLD)
                .wrapping(text::Wrapping::None)
                .into();

            let action_btn = button(action_text)
                .padding([2.0_f32, 4.0_f32])
                .on_press(on_action(toast.id))
                .style(toast_action_button_style(palette));

            content_row = content_row.push(action_btn);
        }

        let dismiss_btn = button(
            container(icons::close(13.0, palette.well.scale_alpha(0.70)))
                .center_x(Length::Fixed(22.0))
                .center_y(Length::Fixed(22.0)),
        )
        .padding(0.0_f32)
        .on_press(on_dismiss(toast.id))
        .style(toast_dismiss_button_style(palette));

        content_row = content_row.push(dismiss_btn);

        let pill = container(content_row)
            .max_width(560.0)
            .padding(Padding {
                top: 10.0,
                right: 12.0,
                bottom: 10.0,
                left: 16.0,
            })
            .style(move |_theme: &Theme| toast_card_style(palette));

        stack_col = stack_col.push(opaque(pill));
    }

    container(stack_col)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(alignment::Horizontal::Center)
        .align_y(alignment::Vertical::Bottom)
        .padding(Padding {
            top: 16.0,
            right: 24.0,
            bottom: 116.0,
            left: 24.0,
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
            background: Some(Background::Color(palette.ink.scale_alpha(0.07))),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: border::radius(32.0),
            },
            ..container::Style::default()
        });

    let title_el = text(title)
        .size(20.0)
        .font(theme::FONT_BOLD)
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
            .size(14.0)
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
    round: bool,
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
                background: None,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: border::radius(corner_radius),
                },
                ..container::Style::default()
            })
            .into()
    } else {
        let min_side = width.min(height);
        let raw_icon = (min_side * 0.32)
            .clamp(12.0, 40.0)
            .min((min_side * 0.65).max(8.0));
        let icon_size = ((raw_icon * 0.5).round() * 2.0).max(8.0);
        let placeholder = if round {
            icons::user(icon_size, palette.ink3)
        } else {
            icons::music(icon_size, palette.ink3)
        };

        container(placeholder)
            .center_x(Length::Fixed(width))
            .center_y(Length::Fixed(height))
            .clip(true)
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(palette.ink.scale_alpha(0.08))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: border::radius(corner_radius),
                },
                ..container::Style::default()
            })
            .into()
    }
}

fn chip_button_style(
    p: Palette,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(17.0),
        };

        if selected {
            match status {
                button::Status::Active | button::Status::Hovered => button::Style {
                    background: Some(Background::Color(p.ink)),
                    text_color: p.well,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.90))),
                    text_color: p.well,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.45))),
                    text_color: p.well.scale_alpha(0.65),
                    border,
                    ..button::Style::default()
                },
            }
        } else {
            match status {
                button::Status::Active => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.10))),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Hovered => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.18))),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Pressed => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.24))),
                    text_color: p.ink,
                    border,
                    ..button::Style::default()
                },
                button::Status::Disabled => button::Style {
                    background: Some(Background::Color(p.ink.scale_alpha(0.05))),
                    text_color: p.ink3,
                    border,
                    ..button::Style::default()
                },
            }
        }
    }
}

fn hidden_scrollable_style(_theme: &Theme, _status: scrollable::Status) -> scrollable::Style {
    let transparent_rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
        },
    };

    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: transparent_rail,
        horizontal_rail: transparent_rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            shadow: Shadow::default(),
            icon: Color::TRANSPARENT,
        },
    }
}

fn toast_card_style(p: Palette) -> container::Style {
    container::Style {
        text_color: Some(p.well),
        background: Some(Background::Color(p.ink)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(14.0),
        },
        shadow: if p.dark {
            Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.50),
                offset: Vector::new(0.0, 18.0),
                blur_radius: 50.0,
            }
        } else {
            Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.20),
                offset: Vector::new(0.0, 16.0),
                blur_radius: 44.0,
            }
        },
        ..container::Style::default()
    }
}

fn toast_action_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(4.0),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.well,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: None,
                text_color: p.well.scale_alpha(0.78),
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.well.scale_alpha(0.14))),
                text_color: p.well.scale_alpha(0.70),
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: p.well.scale_alpha(0.45),
                border,
                ..button::Style::default()
            },
        }
    }
}

fn toast_dismiss_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: border::radius(12.0),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.well.scale_alpha(0.70),
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.well.scale_alpha(0.12))),
                text_color: p.well,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.well.scale_alpha(0.20))),
                text_color: p.well,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: p.well.scale_alpha(0.35),
                border,
                ..button::Style::default()
            },
        }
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

fn skeleton_box<'a, M: 'a>(width: Length, height: f32, radius: f32, fill: Color) -> Element<'a, M> {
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
        // Exact PlayingBars.vue `.still` resting heights
        return [0.45, 0.85, 0.60];
    }

    let p = if phase.is_finite() { phase } else { 0.0 };
    // Matches PlayingBars.vue relative periods (0.90s, 0.62s, 1.10s) and staggered phases
    // oscillating across scaleY(0.25)..=scaleY(1.0).
    let b0 = 0.5 - 0.5 * (p * (1.0 / 0.90) + 0.70).cos();
    let b1 = 0.5 - 0.5 * (p * (1.0 / 0.62) + 2.53).cos();
    let b2 = 0.5 - 0.5 * (p * (1.0 / 1.10) + 2.28).cos();

    [0.25 + 0.75 * b0, 0.25 + 0.75 * b1, 0.25 + 0.75 * b2]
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
        let gap = (h * (2.0 / 14.0)).max(1.0);
        let bar_w = ((w - gap * 2.0) / 3.0).max(1.0);
        let total_w = bar_w * 3.0 + gap * 2.0;
        let start_x = ((w - total_w) * 0.5).max(0.0);

        for (i, &ratio) in ratios.iter().enumerate() {
            let bar_h = (h * ratio).max(1.0);
            let x = start_x + (i as f32) * (bar_w + gap);
            let y = h - bar_h;
            let bar_path = canvas::Path::rectangle(Point::new(x, y), Size::new(bar_w, bar_h));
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
        assert_eq!(
            fit_title_size("   123456789012345678901234   ", 36.0, 20.0),
            36.0
        );
        assert!(fit_title_size(&"a".repeat(30), 36.0, 20.0) < 36.0);
        // 24 multi-byte Unicode characters must be counted by char, not UTF-8 byte length.
        let unicode_24: String = "音楽".repeat(12);
        assert_eq!(unicode_24.chars().count(), 24);
        assert_eq!(fit_title_size(&unicode_24, 36.0, 20.0), 36.0);

        let mut prev = 36.0_f32;
        for len in [24usize, 30, 40, 54, 70, 84, 120] {
            let title = "a".repeat(len);
            let size = fit_title_size(&title, 36.0, 20.0);
            assert!(
                size <= prev,
                "size should decrease monotonically at len={len}"
            );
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
        assert_eq!(paused_a, [0.45, 0.85, 0.60]);

        let r0 = playing_bar_ratios(0.0, true);
        let r1 = playing_bar_ratios(1.5, true);
        assert_ne!(r0, r1);
        for step in 0..40 {
            let phase = step as f32 * 0.25;
            for &r in &playing_bar_ratios(phase, true) {
                assert!((0.25..=1.0).contains(&r), "ratio out of range: {r}");
            }
        }

        for &r in &playing_bar_ratios(f32::NAN, true) {
            assert!(r.is_finite() && (0.25..=1.0).contains(&r));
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
            let _c_round: Element<'_, TestMsg> = cover(None, 48.0, 8.0, true, &cache, palette);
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
            let _toasts_filled: Element<'_, TestMsg> = toast_stack(
                &toasts,
                palette,
                TestMsg::DismissToast,
                TestMsg::ToastAction,
            );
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

    #[test]
    fn chips_and_toasts_use_borderless_inverted_surfaces() {
        for dark in [true, false] {
            let palette = Palette::build(theme::Seed::DEFAULT, dark);
            let iced_theme = palette.iced_theme();

            let selected_chip = chip_button_style(palette, true);
            let active_sel = selected_chip(&iced_theme, button::Status::Active);
            let hovered_sel = selected_chip(&iced_theme, button::Status::Hovered);
            assert_eq!(active_sel.border.width, 0.0);
            assert_eq!(active_sel.border.radius.top_left, 17.0);
            assert_eq!(active_sel.background, Some(Background::Color(palette.ink)));
            assert_eq!(active_sel.text_color, palette.well);
            assert_eq!(hovered_sel.background, Some(Background::Color(palette.ink)));

            let unselected_chip = chip_button_style(palette, false);
            let active_unsel = unselected_chip(&iced_theme, button::Status::Active);
            let hovered_unsel = unselected_chip(&iced_theme, button::Status::Hovered);
            assert_eq!(active_unsel.border.width, 0.0);
            assert_eq!(
                active_unsel.background,
                Some(Background::Color(palette.ink.scale_alpha(0.10)))
            );
            assert_eq!(
                hovered_unsel.background,
                Some(Background::Color(palette.ink.scale_alpha(0.18)))
            );
            assert_eq!(active_unsel.text_color, palette.ink);

            let toast = toast_card_style(palette);
            assert_eq!(toast.border.width, 0.0);
            assert_eq!(toast.border.radius.top_left, 14.0);
            assert_eq!(toast.background, Some(Background::Color(palette.ink)));
            assert_eq!(toast.text_color, Some(palette.well));
        }
    }
}

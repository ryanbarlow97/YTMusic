//! Clean-room Top Bar navigation chrome and floating live SearchBox dropdown
//! overlay for `ytmusic-ui`.

use iced::advanced::widget::Operation;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay, renderer};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    button, column, container, mouse_area, opaque, row, rule, scrollable, space, stack, text,
    text_input,
};
use iced::{
    Alignment, Background, Border, Color, Element, Event, Font, Length, Padding, Point, Rectangle,
    Renderer, Shadow, Size, Theme, Vector, font, mouse, touch,
};
use ytmusic_core::{
    AccountInfo, Item, ItemKind, Route, SearchSuggestion, SettingsTab, best_thumbnail, fold_search,
};

use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::{
    Palette, accent_button_style, ghost_button_style, glass_card_style, subtle_scrollable_style,
};
use crate::widgets::controls::icon_button;
use crate::widgets::media::cover;

/// Stable widget ID for focusing the top-bar search input via keyboard shortcuts.
pub const SEARCH_INPUT_ID: &str = "ytmusic-top-search-input";

/// Fixed logical height of the top bar chrome strip.
pub const TOP_BAR_HEIGHT: f32 = 56.0;

const SEARCH_BOX_MAX_WIDTH: f32 = 460.0;
const SEARCH_BOX_HEIGHT: f32 = 38.0;
const SEARCH_DROPDOWN_MAX_HEIGHT: f32 = 420.0;
const TOP_BAR_CLUSTER_GAP: f32 = 12.0;
const TOP_BAR_SIDE_PADDING: f32 = 16.0;
const ACCOUNT_LABEL_MAX_CHARS: usize = 18;
const HISTORY_LABEL_MAX_CHARS: usize = 48;
const SUGGESTION_TITLE_MAX_CHARS: usize = 50;
const SUGGESTION_SUBTITLE_MAX_CHARS: usize = 58;
const MAX_MATCHING_HISTORY_FALLBACK: usize = 5;

const FONT_MEDIUM: Font = Font {
    weight: font::Weight::Medium,
    ..Font::DEFAULT
};

const FONT_SEMIBOLD: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};

const FONT_MONO_MEDIUM: Font = Font {
    weight: font::Weight::Medium,
    ..Font::MONOSPACE
};

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Renders the fixed-height top bar with navigation buttons on the left, a
/// centered frosted-glass SearchBox pill, and status/palette/account controls
/// on the right without overlapping or wrapping at any width.
pub fn top_bar<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let palette = state.palette;

    let bar_inner = BalancedTopBar::new(
        left_cluster(state, palette),
        search_box(state, palette),
        right_cluster(state, palette),
        SEARCH_BOX_MAX_WIDTH,
        TOP_BAR_CLUSTER_GAP,
        state
            .search
            .focused
            .then_some(UiMessage::SearchFocusChanged(false)),
    );

    let strip = container(bar_inner)
        .width(Length::Fill)
        .height(Length::Fixed(TOP_BAR_HEIGHT - 1.0))
        .padding([0.0, TOP_BAR_SIDE_PADDING]);

    let body = column![strip, hairline_divider(palette)]
        .spacing(0.0)
        .width(Length::Fill)
        .height(Length::Fixed(TOP_BAR_HEIGHT));

    container(body)
        .width(Length::Fill)
        .height(Length::Fixed(TOP_BAR_HEIGHT))
        .style(move |_| top_bar_container_style(palette))
        .into()
}

/// Renders the floating frosted-glass search dropdown overlay directly below
/// the centered SearchBox when focused and suggestions or history exist.
pub fn search_dropdown<'a>(state: &'a UiState) -> Option<Element<'a, UiMessage>> {
    if !should_show_search_dropdown(state) {
        return None;
    }

    let palette = state.palette;
    let trimmed_input = state.search.input.trim();

    let card_body: Element<'a, UiMessage> = if trimmed_input.is_empty() {
        if !state.search.history.is_empty() {
            recent_searches_body(&state.search.history, palette)
        } else {
            suggestions_body(trimmed_input, state, palette)
        }
    } else {
        suggestions_body(trimmed_input, state, palette)
    };

    let card = container(card_body)
        .width(Length::Fill)
        .max_width(SEARCH_BOX_MAX_WIDTH)
        .style(move |_| dropdown_card_style(palette));

    let backdrop = below_top_bar_backdrop(UiMessage::SearchFocusChanged(false));

    let positioned_card = container(opaque(card))
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Top)
        .padding(Padding {
            top: TOP_BAR_HEIGHT + 4.0,
            right: TOP_BAR_SIDE_PADDING,
            bottom: 24.0,
            left: TOP_BAR_SIDE_PADDING,
        });

    Some(
        stack![backdrop, positioned_card]
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    )
}

// ---------------------------------------------------------------------------
// Top Bar Clusters
// ---------------------------------------------------------------------------

fn left_cluster<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    let disabled_ink = palette.ink3.scale_alpha(0.42);

    let back_btn = icon_button(
        icons::chevron_left(17.0, if state.can_go_back { palette.ink } else { disabled_ink })
            .into(),
        32.0,
        false,
        palette,
        state.can_go_back.then_some(UiMessage::GoBack),
    );

    let forward_btn = icon_button(
        icons::chevron_right(
            17.0,
            if state.can_go_forward {
                palette.ink
            } else {
                disabled_ink
            },
        )
        .into(),
        32.0,
        false,
        palette,
        state.can_go_forward.then_some(UiMessage::GoForward),
    );

    let refresh_btn = icon_button(
        icons::refresh(
            15.0,
            if state.page_loading {
                palette.accent
            } else {
                palette.ink2
            },
        )
        .into(),
        32.0,
        state.page_loading,
        palette,
        Some(UiMessage::RefreshPage),
    );

    row![back_btn, forward_btn, refresh_btn]
        .spacing(4.0)
        .align_y(Alignment::Center)
        .into()
}

fn search_box<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    let focused = state.search.focused;
    let is_empty = state.search.input.is_empty();

    let search_icon = icons::search(15.0, if focused { palette.accent } else { palette.ink3 });

    let input = text_input("Search songs, albums, artists…", &state.search.input)
        .id(SEARCH_INPUT_ID)
        .size(13.5)
        .padding([7.0, 2.0])
        .width(Length::Fill)
        .style(search_input_style(palette))
        .on_input(UiMessage::SearchInputChanged)
        .on_submit(UiMessage::SearchSubmit);

    let mut focus_row = row![search_icon, input]
        .spacing(8.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .height(Length::Fill);

    if is_empty && !focused {
        focus_row = focus_row.push(slash_keycap_hint(palette));
    }

    let focus_trigger: Element<'a, UiMessage> =
        SearchFocusTrigger::new(focus_row, focused, UiMessage::SearchFocusChanged(true)).into();

    let mut pill_row = row![focus_trigger]
        .spacing(4.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .height(Length::Fill);

    if !is_empty {
        let clear_btn = icon_button(
            icons::close(13.0, palette.ink2).into(),
            24.0,
            false,
            palette,
            Some(UiMessage::SearchInputChanged(String::new())),
        );
        pill_row = pill_row.push(clear_btn);
    }

    container(pill_row)
        .width(Length::Fill)
        .max_width(SEARCH_BOX_MAX_WIDTH)
        .height(Length::Fixed(SEARCH_BOX_HEIGHT))
        .padding(Padding {
            top: 0.0,
            right: if is_empty { 10.0 } else { 7.0 },
            bottom: 0.0,
            left: 14.0,
        })
        .align_y(Vertical::Center)
        .style(move |_| search_pill_style(palette, focused))
        .into()
}

fn right_cluster<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    let mut items: Vec<Element<'a, UiMessage>> = Vec::with_capacity(4);

    if state.config.downloads.offline_mode {
        items.push(offline_pill(palette));
    }

    if state.integrations.update_info.is_some() {
        items.push(update_pill(palette));
    }

    items.push(command_palette_button(state.command_palette_open, palette));
    items.push(account_control(state, palette));

    row(items).spacing(8.0).align_y(Alignment::Center).into()
}

fn offline_pill<'a>(palette: Palette) -> Element<'a, UiMessage> {
    let content = row![
        icons::wifi_off(13.0, palette.danger),
        text("Offline")
            .size(12.0)
            .font(FONT_SEMIBOLD)
            .color(palette.danger)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(5.0)
    .align_y(Alignment::Center);

    button(content)
        .padding([6.0, 10.0])
        .style(status_pill_style(palette, palette.danger))
        .on_press(UiMessage::ToggleOfflineMode(false))
        .into()
}

fn update_pill<'a>(palette: Palette) -> Element<'a, UiMessage> {
    let content = row![
        icons::circle_arrow_down(13.0, palette.accent),
        text("Update")
            .size(12.0)
            .font(FONT_SEMIBOLD)
            .color(palette.accent)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(5.0)
    .align_y(Alignment::Center);

    button(content)
        .padding([6.0, 10.0])
        .style(status_pill_style(palette, palette.accent))
        .on_press(UiMessage::Navigate(Route::Settings {
            tab: SettingsTab::About,
        }))
        .into()
}

fn command_palette_button<'a>(active: bool, palette: Palette) -> Element<'a, UiMessage> {
    let fg = if active { palette.accent } else { palette.ink2 };

    let content = row![
        icons::sparkles(13.5, fg),
        text("Ctrl+K")
            .size(11.0)
            .font(FONT_MONO_MEDIUM)
            .color(fg)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(6.0)
    .align_y(Alignment::Center);

    button(content)
        .padding([6.0, 10.0])
        .style(command_palette_button_style(palette, active))
        .on_press(UiMessage::OpenCommandPalette)
        .into()
}

fn account_control<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    if state.account.signed_in {
        let active = state.route
            == Route::Settings {
                tab: SettingsTab::General,
            };
        let avatar = cover(
            state.account.avatar.as_deref(),
            26.0,
            13.0,
            true,
            &state.images,
            palette,
        );
        let label = ellipsize_chars(
            account_display_label(&state.account),
            ACCOUNT_LABEL_MAX_CHARS,
        );

        let content = row![
            avatar,
            text(label)
                .size(12.5)
                .font(FONT_MEDIUM)
                .color(palette.ink)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(7.0)
        .align_y(Alignment::Center);

        button(content)
            .padding(Padding {
                top: 3.0,
                right: 11.0,
                bottom: 3.0,
                left: 4.0,
            })
            .style(account_pill_style(palette, active))
            .on_press(UiMessage::Navigate(Route::Settings {
                tab: SettingsTab::General,
            }))
            .into()
    } else {
        let content = row![
            icons::user(13.5, palette.on_accent),
            text("Sign in")
                .size(12.5)
                .font(FONT_SEMIBOLD)
                .color(palette.on_accent)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(6.0)
        .align_y(Alignment::Center);

        button(content)
            .padding([7.0, 14.0])
            .style(accent_button_style(palette))
            .on_press(UiMessage::OpenSignInModal)
            .into()
    }
}

fn slash_keycap_hint<'a>(palette: Palette) -> Element<'a, UiMessage> {
    container(
        text("/")
            .size(11.0)
            .font(FONT_MONO_MEDIUM)
            .color(palette.ink3)
            .wrapping(text::Wrapping::None),
    )
    .padding([2.0, 6.0])
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.raise)),
        border: Border {
            color: palette.border_strong,
            width: 1.0,
            radius: 5.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

// ---------------------------------------------------------------------------
// Search Dropdown Bodies
// ---------------------------------------------------------------------------

fn should_show_search_dropdown(state: &UiState) -> bool {
    state.search.focused
        && (!state.search.suggestions.is_empty() || !state.search.history.is_empty())
}

fn recent_searches_body<'a>(
    history: &[String],
    palette: Palette,
) -> Element<'a, UiMessage> {
    let header = container(
        row![
            text("Recent searches")
                .size(11.5)
                .font(FONT_SEMIBOLD)
                .color(palette.ink3)
                .wrapping(text::Wrapping::None),
            space::horizontal(),
            button(
                text("Clear")
                    .size(12.0)
                    .font(FONT_MEDIUM)
                    .color(palette.ink2)
                    .wrapping(text::Wrapping::None),
            )
            .padding([3.0, 8.0])
            .style(ghost_button_style(palette))
            .on_press(UiMessage::SearchClearHistory),
        ]
        .spacing(8.0)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .padding(Padding {
        top: 8.0,
        right: 10.0,
        bottom: 6.0,
        left: 14.0,
    })
    .width(Length::Fill);

    let mut rows: Vec<Element<'a, UiMessage>> = Vec::with_capacity(history.len());
    for entry in history {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        rows.push(history_row(entry, trimmed, palette));
    }

    if rows.is_empty() {
        rows.push(
            container(
                text("No recent searches")
                    .size(12.5)
                    .color(palette.ink3),
            )
            .padding([10.0, 12.0])
            .width(Length::Fill)
            .into(),
        );
    }

    let list = dropdown_scroll_list(rows, palette);

    column![header, hairline_divider(palette), list]
        .spacing(0.0)
        .width(Length::Fill)
        .into()
}

fn suggestions_body<'a>(
    trimmed_input: &str,
    state: &'a UiState,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let mut text_completions: Vec<&'a SearchSuggestion> = Vec::new();
    let mut rich_items: Vec<&'a Item> = Vec::new();

    for suggestion in &state.search.suggestions {
        if let Some(item) = &suggestion.item {
            rich_items.push(item);
        } else if !suggestion.text.trim().is_empty() {
            text_completions.push(suggestion);
        }
    }

    let mut rows: Vec<Element<'a, UiMessage>> =
        Vec::with_capacity(text_completions.len() + rich_items.len() + 4);

    for suggestion in text_completions {
        let label = ellipsize_chars(suggestion.text.trim(), SUGGESTION_TITLE_MAX_CHARS);
        let row_btn = button(
            row![
                icons::search(14.0, palette.ink3),
                text(label)
                    .size(13.5)
                    .font(FONT_MEDIUM)
                    .color(palette.ink)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(10.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .padding([8.0, 10.0])
        .style(dropdown_row_button_style(palette))
        .on_press(UiMessage::SearchPickSuggestion(suggestion.text.clone()));

        rows.push(row_btn.into());
    }

    if !rich_items.is_empty() {
        if !rows.is_empty() {
            rows.push(
                container(hairline_divider(palette))
                    .padding([4.0, 6.0])
                    .width(Length::Fill)
                    .into(),
            );
        }

        rows.push(
            container(
                text("Top matches")
                    .size(11.0)
                    .font(FONT_SEMIBOLD)
                    .color(palette.ink3)
                    .wrapping(text::Wrapping::None),
            )
            .padding(Padding {
                top: 4.0,
                right: 10.0,
                bottom: 4.0,
                left: 10.0,
            })
            .width(Length::Fill)
            .into(),
        );

        for item in rich_items {
            rows.push(rich_suggestion_row(item, state, palette));
        }
    }

    if rows.is_empty() && !trimmed_input.is_empty() {
        let query_label = ellipsize_chars(trimmed_input, SUGGESTION_TITLE_MAX_CHARS);
        let submit_row = button(
            row![
                icons::search(14.0, palette.accent),
                text(format!("Search for \"{query_label}\""))
                    .size(13.5)
                    .font(FONT_MEDIUM)
                    .color(palette.ink)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(10.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .padding([8.0, 10.0])
        .style(dropdown_row_button_style(palette))
        .on_press(UiMessage::SearchSubmit);

        rows.push(submit_row.into());

        let needle = fold_search(trimmed_input);
        let matching_history: Vec<&str> = state
            .search
            .history
            .iter()
            .map(String::as_str)
            .filter(|entry| {
                let t = entry.trim();
                !t.is_empty() && fold_search(t).contains(&needle)
            })
            .take(MAX_MATCHING_HISTORY_FALLBACK)
            .collect();

        if !matching_history.is_empty() {
            rows.push(
                container(hairline_divider(palette))
                    .padding([4.0, 6.0])
                    .width(Length::Fill)
                    .into(),
            );
            for entry in matching_history {
                rows.push(history_row(entry, entry.trim(), palette));
            }
        } else if state.search.loading_suggestions {
            rows.push(
                container(
                    text("Loading suggestions…")
                        .size(12.0)
                        .color(palette.ink3),
                )
                .padding([6.0, 10.0])
                .width(Length::Fill)
                .into(),
            );
        }
    }

    dropdown_scroll_list(rows, palette)
}

fn history_row<'a>(
    raw_entry: &str,
    trimmed: &str,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let pick_btn = button(
        row![
            icons::clock(14.0, palette.ink3),
            text(ellipsize_chars(trimmed, HISTORY_LABEL_MAX_CHARS))
                .size(13.5)
                .font(FONT_MEDIUM)
                .color(palette.ink)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(10.0)
        .align_y(Alignment::Center)
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([8.0, 10.0])
    .style(dropdown_row_button_style(palette))
    .on_press(UiMessage::SearchPickSuggestion(raw_entry.to_owned()));

    let remove_btn = icon_button(
        icons::close(13.0, palette.ink3).into(),
        26.0,
        false,
        palette,
        Some(UiMessage::SearchRemoveHistory(raw_entry.to_owned())),
    );

    row![pick_btn, remove_btn]
        .spacing(4.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .into()
}

fn rich_suggestion_row<'a>(
    item: &'a Item,
    state: &'a UiState,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let is_artist = item.kind == ItemKind::Artist;
    let thumb_url = best_thumbnail(&item.thumbs, 72);
    let art = cover(thumb_url, 36.0, 6.0, is_artist, &state.images, palette);

    let title_color = if item.unavailable {
        palette.ink3
    } else {
        palette.ink
    };
    let title_text = ellipsize_chars(item.title.trim(), SUGGESTION_TITLE_MAX_CHARS);
    let subtitle = item_suggestion_subtitle(item);

    let mut meta = column![
        text(title_text)
            .size(13.5)
            .font(FONT_SEMIBOLD)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(2.0)
    .width(Length::Fill);

    if !subtitle.is_empty() {
        meta = meta.push(
            text(ellipsize_chars(&subtitle, SUGGESTION_SUBTITLE_MAX_CHARS))
                .size(12.0)
                .color(palette.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );
    }

    let trailing: Element<'a, UiMessage> = if item.kind.is_playable_track() {
        icons::play(12.0, palette.ink3).into()
    } else {
        icons::chevron_right(14.0, palette.ink3).into()
    };

    button(
        row![art, meta, trailing]
            .spacing(10.0)
            .align_y(Alignment::Center)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .padding([7.0, 10.0])
    .style(dropdown_row_button_style(palette))
    .on_press(UiMessage::SearchPickItem(item.clone()))
    .into()
}

fn dropdown_scroll_list<'a>(
    rows: Vec<Element<'a, UiMessage>>,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let list = column(rows)
        .spacing(2.0)
        .padding(6.0)
        .width(Length::Fill);

    container(
        scrollable(list)
            .width(Length::Fill)
            .height(Length::Shrink)
            .direction(thin_scrollbar())
            .style(subtle_scrollable_style(palette)),
    )
    .max_height(SEARCH_DROPDOWN_MAX_HEIGHT)
    .width(Length::Fill)
    .into()
}

/// Transparent dismiss backdrop starting below `TOP_BAR_HEIGHT` so the user can
/// keep clicking inside the search input, clear button, or top bar controls
/// without the backdrop intercepting top-bar events.
fn below_top_bar_backdrop<'a, M: Clone + 'a>(on_dismiss: M) -> Element<'a, M> {
    let dismiss_zone = mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
        .on_press(on_dismiss.clone())
        .on_right_press(on_dismiss)
        .interaction(mouse::Interaction::Idle);

    column![
        space()
            .width(Length::Fill)
            .height(Length::Fixed(TOP_BAR_HEIGHT)),
        dismiss_zone,
    ]
    .spacing(0.0)
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

// ---------------------------------------------------------------------------
// Custom Widgets: BalancedTopBar & SearchFocusTrigger
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
struct TopBarSlots {
    left_x: f32,
    center_x: f32,
    center_width: f32,
    right_x: f32,
}

/// Computes horizontal coordinates for the 3 top-bar clusters so the center
/// SearchBox is mathematically centered whenever space permits and shrinks
/// smoothly at narrow widths with strictly zero overlap.
fn compute_top_bar_slots(
    total_w: f32,
    left_w: f32,
    right_w: f32,
    center_max_w: f32,
    gap: f32,
) -> TopBarSlots {
    let w = if total_w.is_finite() {
        total_w.max(0.0)
    } else {
        0.0
    };
    let lw = if left_w.is_finite() {
        left_w.clamp(0.0, w)
    } else {
        0.0
    };
    let rw = if right_w.is_finite() {
        right_w.clamp(0.0, (w - lw).max(0.0))
    } else {
        0.0
    };
    let g = if gap.is_finite() { gap.max(0.0) } else { 0.0 };
    let max_c = if center_max_w.is_finite() {
        center_max_w.max(0.0)
    } else {
        0.0
    };

    let right_x = (w - rw).max(lw);
    let avail_center = (right_x - lw - g * 2.0).max(0.0);
    let center_width = avail_center.min(max_c);

    let min_cx = lw + g;
    let max_cx = (right_x - g - center_width).max(min_cx);
    let ideal_cx = (w - center_width) * 0.5;
    let center_x = if center_width <= 0.0 {
        min_cx.min(right_x)
    } else {
        ideal_cx.clamp(min_cx, max_cx)
    };

    TopBarSlots {
        left_x: 0.0,
        center_x,
        center_width,
        right_x,
    }
}

struct BalancedTopBar<'a, M> {
    children: [Element<'a, M>; 3],
    center_max_width: f32,
    gap: f32,
    on_dismiss_search: Option<M>,
}

impl<'a, M> BalancedTopBar<'a, M> {
    fn new(
        left: Element<'a, M>,
        center: Element<'a, M>,
        right: Element<'a, M>,
        center_max_width: f32,
        gap: f32,
        on_dismiss_search: Option<M>,
    ) -> Self {
        Self {
            children: [left, center, right],
            center_max_width,
            gap,
            on_dismiss_search,
        }
    }
}

impl<M: Clone> Widget<M, Theme, Renderer> for BalancedTopBar<'_, M> {
    fn tag(&self) -> tree::Tag {
        struct BalancedTopBarTag;
        tree::Tag::of::<BalancedTopBarTag>()
    }

    fn state(&self) -> tree::State {
        tree::State::None
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let max = limits.max();
        let min = limits.min();
        let max_h = if max.height.is_finite() {
            max.height
        } else {
            TOP_BAR_HEIGHT
        };
        let finite_w = max.width.is_finite();
        let probe_w = if finite_w { max.width } else { 1280.0 };

        let left_limits = layout::Limits::new(Size::ZERO, Size::new(probe_w, max_h));
        let left_node = self.children[0].as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &left_limits,
        );
        let left_w = left_node.size().width;

        let right_max_w = (probe_w - left_w).max(0.0);
        let right_limits = layout::Limits::new(Size::ZERO, Size::new(right_max_w, max_h));
        let right_node = self.children[2].as_widget_mut().layout(
            &mut tree.children[2],
            renderer,
            &right_limits,
        );
        let right_w = right_node.size().width;

        let total_w = if finite_w {
            max.width.max(min.width)
        } else {
            (left_w + right_w + self.center_max_width + self.gap * 2.0).max(min.width)
        };

        let slots = compute_top_bar_slots(
            total_w,
            left_w,
            right_w,
            self.center_max_width,
            self.gap,
        );

        let center_limits = layout::Limits::new(
            Size::new(slots.center_width, 0.0),
            Size::new(slots.center_width, max_h),
        );
        let center_node = self.children[1].as_widget_mut().layout(
            &mut tree.children[1],
            renderer,
            &center_limits,
        );

        let intrinsic_h = left_node
            .size()
            .height
            .max(center_node.size().height)
            .max(right_node.size().height);
        let total_h = if max.height.is_finite() {
            max.height.max(min.height)
        } else {
            intrinsic_h.max(min.height)
        };

        let left_y = ((total_h - left_node.size().height) * 0.5).max(0.0);
        let center_y = ((total_h - center_node.size().height) * 0.5).max(0.0);
        let right_y = ((total_h - right_node.size().height) * 0.5).max(0.0);

        layout::Node::with_children(
            Size::new(total_w, total_h),
            vec![
                left_node.move_to(Point::new(slots.left_x, left_y)),
                center_node.move_to(Point::new(slots.center_x, center_y)),
                right_node.move_to(Point::new(slots.right_x, right_y)),
            ],
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for ((child, child_tree), child_layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child
                    .as_widget_mut()
                    .operate(child_tree, child_layout, renderer, operation);
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let mut center_bounds = Rectangle::default();
        for (idx, ((child, child_tree), child_layout)) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
            .enumerate()
        {
            if idx == 1 {
                center_bounds = child_layout.bounds();
            }
            child.as_widget_mut().update(
                child_tree,
                event,
                child_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }

        if let Some(dismiss_msg) = &self.on_dismiss_search
            && !shell.is_event_captured()
        {
            let clicked_dead_space = match event {
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                    cursor.is_over(layout.bounds()) && !cursor.is_over(center_bounds)
                }
                Event::Touch(touch::Event::FingerPressed { position, .. }) => {
                    layout.bounds().contains(*position) && !center_bounds.contains(*position)
                }
                _ => false,
            };

            if clicked_dead_space {
                shell.publish(dismiss_msg.clone());
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, child_tree), child_layout)| {
                child.as_widget().mouse_interaction(
                    child_tree,
                    child_layout,
                    cursor,
                    viewport,
                    renderer,
                )
            })
            .max()
            .unwrap_or_default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        for ((child, child_tree), child_layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            if child_layout.bounds().intersects(viewport) {
                child.as_widget().draw(
                    child_tree,
                    renderer,
                    theme,
                    style,
                    child_layout,
                    cursor,
                    viewport,
                );
            }
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, M: Clone + 'a> From<BalancedTopBar<'a, M>> for Element<'a, M> {
    fn from(bar: BalancedTopBar<'a, M>) -> Self {
        Self::new(bar)
    }
}

/// Transparent wrapper around the search input & icon that emits `on_focus` on
/// click even when the inner `text_input` captures the press event to place
/// the text caret.
struct SearchFocusTrigger<'a, M> {
    content: Element<'a, M>,
    focused: bool,
    on_focus: M,
}

impl<'a, M> SearchFocusTrigger<'a, M> {
    fn new(content: impl Into<Element<'a, M>>, focused: bool, on_focus: M) -> Self {
        Self {
            content: content.into(),
            focused,
            on_focus,
        }
    }
}

impl<M: Clone> Widget<M, Theme, Renderer> for SearchFocusTrigger<'_, M> {
    fn tag(&self) -> tree::Tag {
        struct SearchFocusTriggerTag;
        tree::Tag::of::<SearchFocusTriggerTag>()
    }

    fn state(&self) -> tree::State {
        tree::State::None
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let pressed_inside = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                cursor.is_over(layout.bounds())
            }
            Event::Touch(touch::Event::FingerPressed { position, .. }) => {
                layout.bounds().contains(*position)
            }
            _ => false,
        };

        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );

        if pressed_inside && (!self.focused || !shell.is_event_captured()) {
            shell.publish(self.on_focus.clone());
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let inner = self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        );
        if inner != mouse::Interaction::None {
            inner
        } else if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, M: Clone + 'a> From<SearchFocusTrigger<'a, M>> for Element<'a, M> {
    fn from(trigger: SearchFocusTrigger<'a, M>) -> Self {
        Self::new(trigger)
    }
}

// ---------------------------------------------------------------------------
// Text & Metadata Helpers
// ---------------------------------------------------------------------------

fn account_display_label(account: &AccountInfo) -> &str {
    account
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            account
                .handle
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("Account")
}

fn item_kind_label(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Song => "Song",
        ItemKind::Video => "Video",
        ItemKind::Episode => "Episode",
        ItemKind::Album => "Album",
        ItemKind::Playlist => "Playlist",
        ItemKind::Artist => "Artist",
        ItemKind::Podcast => "Podcast",
        ItemKind::Mood => "Mood",
        ItemKind::Other => "",
    }
}

fn item_suggestion_subtitle(item: &Item) -> String {
    let mut parts: Vec<String> = Vec::new();

    let kind_label = item_kind_label(item.kind);
    if !kind_label.is_empty() {
        parts.push(kind_label.to_owned());
    }

    let artists = item
        .artists
        .iter()
        .map(|link| link.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if !artists.is_empty() && !contains_ignore_case(&parts, &artists) {
        parts.push(artists);
    }

    if let Some(album) = &item.album {
        let album_text = album.text.trim();
        if !album_text.is_empty() && !contains_ignore_case(&parts, album_text) {
            parts.push(album_text.to_owned());
        }
    }

    for detail in &item.details {
        let detail_text = detail.text.trim();
        if !detail_text.is_empty() && !contains_ignore_case(&parts, detail_text) {
            parts.push(detail_text.to_owned());
        }
    }

    if let Some(duration) = &item.duration {
        let dur = duration.trim();
        if !dur.is_empty() && !contains_ignore_case(&parts, dur) {
            parts.push(dur.to_owned());
        }
    }

    parts.join(" · ")
}

fn contains_ignore_case(parts: &[String], candidate: &str) -> bool {
    parts.iter().any(|p| p.eq_ignore_ascii_case(candidate))
}

fn ellipsize_chars(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if max_chars == 0 || trimmed.is_empty() {
        return String::new();
    }
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }

    let prefix: String = trimmed.chars().take(max_chars - 1).collect();
    format!("{}…", prefix.trim_end())
}

// ---------------------------------------------------------------------------
// Widget Styles
// ---------------------------------------------------------------------------

fn hairline_divider<'a, M: 'a>(palette: Palette) -> Element<'a, M> {
    rule::horizontal(1.0)
        .style(move |_| rule::Style {
            color: palette.border,
            radius: 0.0.into(),
            fill_mode: rule::FillMode::Full,
            snap: true,
        })
        .into()
}

fn thin_scrollbar() -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(6.0)
            .scroller_width(6.0)
            .margin(2.0),
    )
}

fn top_bar_container_style(p: Palette) -> container::Style {
    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(p.glass)),
        ..container::Style::default()
    }
}

fn search_pill_style(p: Palette, focused: bool) -> container::Style {
    if focused {
        container::Style {
            text_color: Some(p.ink),
            background: Some(Background::Color(if p.dark { p.raise } else { p.surface })),
            border: Border {
                color: p.accent.scale_alpha(0.75),
                width: 1.5,
                radius: 999.0.into(),
            },
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.30 } else { 0.08 }),
                offset: Vector::new(0.0, 2.0),
                blur_radius: 12.0,
            },
            ..container::Style::default()
        }
    } else {
        container::Style {
            text_color: Some(p.ink),
            background: Some(Background::Color(if p.dark {
                p.surface.scale_alpha(0.84)
            } else {
                p.surface.scale_alpha(0.94)
            })),
            border: Border {
                color: p.border,
                width: 1.0,
                radius: 999.0.into(),
            },
            ..container::Style::default()
        }
    }
}

fn search_input_style(p: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    let selection = p.accent.scale_alpha(0.32);

    move |_theme, status| text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        icon: p.ink3,
        placeholder: p.ink3,
        value: match status {
            text_input::Status::Disabled => p.ink3,
            _ => p.ink,
        },
        selection,
    }
}

fn status_pill_style(
    p: Palette,
    tone: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let active_alpha = if p.dark { 0.16 } else { 0.12 };
    let hover_alpha = if p.dark { 0.24 } else { 0.18 };
    let press_alpha = if p.dark { 0.30 } else { 0.24 };

    move |_theme, status| {
        let base_border = Border {
            color: tone.scale_alpha(0.38),
            width: 1.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(tone.scale_alpha(active_alpha))),
                text_color: tone,
                border: base_border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(tone.scale_alpha(hover_alpha))),
                text_color: tone,
                border: Border {
                    color: tone.scale_alpha(0.58),
                    ..base_border
                },
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(tone.scale_alpha(press_alpha))),
                text_color: tone,
                border: Border {
                    color: tone.scale_alpha(0.65),
                    ..base_border
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(tone.scale_alpha(0.08))),
                text_color: tone.scale_alpha(0.45),
                border: Border {
                    color: tone.scale_alpha(0.20),
                    ..base_border
                },
                ..button::Style::default()
            },
        }
    }
}

fn command_palette_button_style(
    p: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        if active {
            let base = if p.dark { 0.18 } else { 0.14 };
            let hover = if p.dark { 0.26 } else { 0.20 };
            let border = Border {
                color: p.accent.scale_alpha(0.42),
                width: 1.0,
                radius: 999.0.into(),
            };
            return match status {
                button::Status::Hovered | button::Status::Pressed => button::Style {
                    background: Some(Background::Color(p.accent.scale_alpha(hover))),
                    text_color: p.accent,
                    border,
                    ..button::Style::default()
                },
                _ => button::Style {
                    background: Some(Background::Color(p.accent.scale_alpha(base))),
                    text_color: p.accent,
                    border,
                    ..button::Style::default()
                },
            };
        }

        let base_border = Border {
            color: p.border,
            width: 1.0,
            radius: 999.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: Some(Background::Color(p.surface.scale_alpha(0.78))),
                text_color: p.ink2,
                border: base_border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(p.raise)),
                text_color: p.ink,
                border: Border {
                    color: p.border_strong,
                    ..base_border
                },
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(p.raise2)),
                text_color: p.ink,
                border: Border {
                    color: p.border_strong,
                    ..base_border
                },
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: Some(Background::Color(p.surface.scale_alpha(0.45))),
                text_color: p.ink3,
                border: Border {
                    color: p.border.scale_alpha(0.50),
                    ..base_border
                },
                ..button::Style::default()
            },
        }
    }
}

fn account_pill_style(
    p: Palette,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_theme, status| {
        let base_border = Border {
            color: if active {
                p.accent.scale_alpha(0.55)
            } else {
                p.border
            },
            width: 1.0,
            radius: 999.0.into(),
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
                    color: if active { p.accent } else { p.border_strong },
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
                    color: p.border.scale_alpha(0.50),
                    ..base_border
                },
                ..button::Style::default()
            },
        }
    }
}

fn dropdown_card_style(p: Palette) -> container::Style {
    let base = glass_card_style(p, 14.0);
    let shadow = if p.dark {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.50),
            offset: Vector::new(0.0, 12.0),
            blur_radius: 32.0,
        }
    } else {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.16),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 26.0,
        }
    };

    container::Style {
        border: Border {
            color: p.border_strong,
            width: 1.0,
            radius: 14.0.into(),
        },
        shadow,
        ..base
    }
}

fn dropdown_row_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(if p.dark { 0.09 } else { 0.06 });
    let press_bg = p.ink.scale_alpha(if p.dark { 0.15 } else { 0.11 });

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 9.0.into(),
        };

        match status {
            button::Status::Active => button::Style {
                background: None,
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Hovered => button::Style {
                background: Some(Background::Color(hover_bg)),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Pressed => button::Style {
                background: Some(Background::Color(press_bg)),
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
            button::Status::Disabled => button::Style {
                background: None,
                text_color: p.ink3,
                border,
                ..button::Style::default()
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Seed;
    use ytmusic_core::{Link, Thumbnail, UpdateInfo};

    fn sample_item(kind: ItemKind, title: &str) -> Item {
        Item {
            key: format!("item-{title}"),
            kind,
            title: title.to_owned(),
            artists: vec![Link {
                text: "Daft Punk".to_owned(),
                browse: None,
            }],
            album: Some(Link {
                text: "Discovery".to_owned(),
                browse: None,
            }),
            details: vec![Link {
                text: "Song".to_owned(),
                browse: None,
            }],
            thumbs: vec![Thumbnail {
                url: "https://example.invalid/cover.jpg".to_owned(),
                width: 120,
                height: 120,
            }],
            duration: Some("5:20".to_owned()),
            plays: None,
            explicit: false,
            unavailable: false,
            video_id: Some("video-1".to_owned()),
            playlist_id: None,
            set_video_id: None,
            play: None,
            shuffle: None,
            radio: None,
            browse: None,
            like_status: None,
            in_library: None,
            library_tokens: None,
        }
    }

    #[test]
    fn exported_constants_match_contract() {
        assert_eq!(SEARCH_INPUT_ID, "ytmusic-top-search-input");
        assert_eq!(TOP_BAR_HEIGHT, 56.0);
    }

    #[test]
    fn balanced_slots_center_when_wide_and_never_overlap_when_narrow() {
        // Wide bar: SearchBox sits at exact horizontal center.
        let wide = compute_top_bar_slots(1200.0, 104.0, 210.0, 460.0, 12.0);
        assert_eq!(wide.center_width, 460.0);
        assert!((wide.center_x - 370.0).abs() < 1e-4);
        assert!(wide.left_x + 104.0 + 12.0 <= wide.center_x);
        assert!(wide.center_x + wide.center_width + 12.0 <= wide.right_x);

        // Tight bar with both Offline + Update pills visible: shrinks smoothly, zero overlap.
        let narrow = compute_top_bar_slots(720.0, 104.0, 320.0, 460.0, 12.0);
        assert!(narrow.center_width > 0.0 && narrow.center_width < 460.0);
        assert!(narrow.left_x + 104.0 + 12.0 <= narrow.center_x + 1e-4);
        assert!(narrow.center_x + narrow.center_width + 12.0 <= narrow.right_x + 1e-4);

        // Pathological tiny & non-finite dimensions never panic or produce NaN.
        let tiny = compute_top_bar_slots(180.0, 104.0, 140.0, 460.0, 12.0);
        assert!(tiny.center_width >= 0.0);
        assert!(tiny.center_x.is_finite());

        let nan = compute_top_bar_slots(f32::NAN, f32::INFINITY, -5.0, 460.0, 12.0);
        assert_eq!(nan.center_width, 0.0);
        assert_eq!(nan.center_x, 0.0);
    }

    #[test]
    fn dropdown_visibility_obeys_focus_and_non_empty_contract() {
        let mut state = UiState::default();
        assert!(search_dropdown(&state).is_none());

        state.search.focused = true;
        assert!(search_dropdown(&state).is_none());

        state.search.history.push("ambient focus".to_owned());
        assert!(search_dropdown(&state).is_some());

        state.search.focused = false;
        assert!(search_dropdown(&state).is_none());

        state.search.history.clear();
        state.search.focused = true;
        state.search.suggestions.push(SearchSuggestion {
            text: "daft punk".to_owned(),
            item: None,
        });
        assert!(search_dropdown(&state).is_some());
    }

    #[test]
    fn helpers_format_account_labels_ellipses_and_subtitles() {
        let empty = AccountInfo::default();
        assert_eq!(account_display_label(&empty), "Account");

        let handle_only = AccountInfo {
            signed_in: true,
            name: Some("   ".to_owned()),
            handle: Some("@listener".to_owned()),
            avatar: None,
            premium: false,
        };
        assert_eq!(account_display_label(&handle_only), "@listener");

        let named = AccountInfo {
            signed_in: true,
            name: Some("Alex Rivera".to_owned()),
            handle: Some("@alex".to_owned()),
            avatar: None,
            premium: true,
        };
        assert_eq!(account_display_label(&named), "Alex Rivera");

        assert_eq!(ellipsize_chars("Short", 10), "Short");
        assert_eq!(ellipsize_chars("音楽コレクション", 5), "音楽コレ…");

        let song = sample_item(ItemKind::Song, "One More Time");
        assert_eq!(
            item_suggestion_subtitle(&song),
            "Song · Daft Punk · Discovery · 5:20"
        );
    }

    #[test]
    fn top_bar_and_dropdown_build_cleanly_in_dark_and_light_states() {
        for dark in [true, false] {
            let mut state = UiState {
                palette: Palette::build(Seed::DEFAULT, dark),
                can_go_back: true,
                can_go_forward: false,
                page_loading: dark,
                command_palette_open: !dark,
                ..UiState::default()
            };
            state.config.downloads.offline_mode = true;
            state.integrations.update_info = Some(UpdateInfo {
                version: "0.2.0".to_owned(),
                name: "v0.2.0".to_owned(),
                notes: "Polish".to_owned(),
                url: "https://example.invalid/release".to_owned(),
            });

            // Signed-out unfocused state
            let _ = top_bar(&state);

            // Signed-in focused state with recent searches
            state.account = AccountInfo {
                signed_in: true,
                name: Some("Very Long Listener Display Name".to_owned()),
                handle: Some("@listener".to_owned()),
                avatar: Some("https://example.invalid/avatar.png".to_owned()),
                premium: true,
            };
            state.search.focused = true;
            state.search.history = vec!["daft punk".to_owned(), "synthwave".to_owned()];

            let _ = top_bar(&state);
            assert!(search_dropdown(&state).is_some());

            // Non-empty query with text completions + rich item suggestions
            state.search.input = "daft".to_owned();
            state.search.suggestions = vec![
                SearchSuggestion {
                    text: "daft punk discovery".to_owned(),
                    item: None,
                },
                SearchSuggestion {
                    text: "One More Time".to_owned(),
                    item: Some(sample_item(ItemKind::Song, "One More Time")),
                },
                SearchSuggestion {
                    text: "Daft Punk".to_owned(),
                    item: Some(sample_item(ItemKind::Artist, "Daft Punk")),
                },
            ];

            let _ = top_bar(&state);
            assert!(search_dropdown(&state).is_some());

            // Non-empty query while suggestions are still loading
            state.search.suggestions.clear();
            state.search.loading_suggestions = true;
            assert!(search_dropdown(&state).is_some());
        }
    }
}

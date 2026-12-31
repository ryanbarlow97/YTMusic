//! Clean-room unified 60px Top Bar chrome and floating live SearchBox dropdown
//! overlay for `ytmusic-ui`.

use std::time::{Duration, Instant};

use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::Operation;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::{
    button, column, container, mouse_area, opaque, row, scrollable, space, stack, text, text_input,
};
use iced::{
    Alignment, Background, Border, Color, Element, Event, Length, Padding, Point, Rectangle,
    Renderer, Shadow, Size, Theme, Vector, mouse, touch,
};
use lucide_icons::iced as lc;
use ytmusic_core::{
    Item, ItemKind, Route, SearchSuggestion, SettingsTab, best_thumbnail, fold_search,
};

use crate::icons;
use crate::state::{UiMessage, UiState};
use crate::theme::{
    FONT_MEDIUM, FONT_REGULAR, FONT_SEMIBOLD, Palette, primary_button_style, secondary_button_style,
};
use crate::widgets::ahead::ahead;
use crate::widgets::controls::icon_button;
use crate::widgets::media::cover;
use crate::widgets::smooth_scroll::smooth;

/// Stable widget ID for focusing the top-bar search input via keyboard shortcuts.
pub const SEARCH_INPUT_ID: &str = "ytmusic-top-search-input";

/// Fixed logical height of the top bar chrome strip.
pub const TOP_BAR_HEIGHT: f32 = 60.0;

const CENTER_CLUSTER_MAX_WIDTH: f32 = 560.0;
const HOME_BUTTON_SIZE: f32 = 44.0;
const CENTER_CLUSTER_GAP: f32 = 8.0;
const SEARCH_BOX_HEIGHT: f32 = 44.0;
const SEARCH_BOX_RADIUS: f32 = 22.0;
const SEARCH_DROPDOWN_MAX_HEIGHT: f32 = 420.0;
const SEARCH_DROPDOWN_RADIUS: f32 = 18.0;
const DROPDOWN_QUERY_ROW_HEIGHT: f32 = 38.0;
const DROPDOWN_ITEM_ROW_HEIGHT: f32 = 52.0;
const TOP_BAR_CLUSTER_GAP: f32 = 12.0;
const TOP_BAR_SIDE_PADDING: f32 = 6.0;
const SHELL_OUTER_SIDE_PADDING: f32 = 10.0;
const NARROW_EXTRA_HIDE_WIDTH: f32 = 820.0;
const WINDOW_CONTROL_WIDTH: f32 = 38.0;
const WINDOW_CONTROL_HEIGHT: f32 = 36.0;
const WINDOW_CONTROL_RADIUS: f32 = 10.0;
const HISTORY_LABEL_MAX_CHARS: usize = 48;
const SUGGESTION_TITLE_MAX_CHARS: usize = 50;
const SUGGESTION_SUBTITLE_MAX_CHARS: usize = 58;
const MAX_RECENT_SEARCHES: usize = 8;
const MAX_QUERY_SUGGESTIONS: usize = 5;
const MAX_ITEM_SUGGESTIONS: usize = 4;
const MAX_MATCHING_HISTORY_FALLBACK: usize = 5;

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Renders the fixed-height transparent 60px top bar with borderless back and
/// forward navigation on the left, a centered translucent Home button paired
/// with a borderless frosted SearchBox pill in the middle, and understated
/// utility/account controls on the right without overlapping at any width.
pub fn top_bar<'a>(state: &'a UiState) -> Element<'a, UiMessage> {
    let palette = state.shell_palette;

    let bar_inner = BalancedTopBar::new(
        left_cluster(state, palette),
        center_cluster(state, palette),
        right_cluster(state, palette),
        CENTER_CLUSTER_MAX_WIDTH,
        TOP_BAR_CLUSTER_GAP,
        state
            .search
            .focused
            .then_some(UiMessage::SearchFocusChanged(false)),
        Some(UiMessage::WindowDrag),
        Some(UiMessage::WindowToggleMaximize),
        Some(UiMessage::WindowShowSystemMenu),
    );

    container(bar_inner)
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

    let palette = state.shell_palette;
    let trimmed_input = state.search.input.trim();

    let card_body: Element<'a, UiMessage> = if trimmed_input.is_empty() {
        if !state.search.history.is_empty() {
            recent_searches_body(&state.search.history, state.viewport_h, palette)
        } else {
            suggestions_body(trimmed_input, state, palette)
        }
    } else {
        suggestions_body(trimmed_input, state, palette)
    };

    let card = container(card_body)
        .width(Length::Fill)
        .style(move |_| dropdown_card_style(palette));

    // Align directly beneath the SearchBox (offset past the 44px Home button + 8px gap)
    // within the centered 560px center cluster footprint.
    let aligned_dropdown = container(
        row![
            space().width(Length::Fixed(HOME_BUTTON_SIZE + CENTER_CLUSTER_GAP)),
            opaque(card),
        ]
        .width(Length::Fill),
    )
    .width(Length::Fill)
    .max_width(CENTER_CLUSTER_MAX_WIDTH);

    let backdrop = below_top_bar_backdrop(UiMessage::SearchFocusChanged(false));

    let side_inset = SHELL_OUTER_SIDE_PADDING;
    let positioned_card = container(aligned_dropdown)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Horizontal::Center)
        .align_y(Vertical::Top)
        .padding(Padding {
            top: TOP_BAR_HEIGHT,
            right: side_inset,
            bottom: 24.0,
            left: side_inset,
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
    let back_btn = icon_button(
        lc::icon_chevron_left().size(20.0).into(),
        36.0,
        false,
        palette,
        state.can_go_back.then_some(UiMessage::GoBack),
    );

    let forward_btn = icon_button(
        lc::icon_chevron_right().size(20.0).into(),
        36.0,
        false,
        palette,
        state.can_go_forward.then_some(UiMessage::GoForward),
    );

    container(
        row![back_btn, forward_btn]
            .spacing(4.0)
            .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: TOP_BAR_SIDE_PADDING,
    })
    .into()
}

fn center_cluster<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    container(
        row![home_button(state, palette), search_box(state, palette)]
            .spacing(CENTER_CLUSTER_GAP)
            .align_y(Alignment::Center)
            .width(Length::Fill),
    )
    .width(Length::Fill)
    .max_width(CENTER_CLUSTER_MAX_WIDTH)
    .align_y(Vertical::Center)
    .into()
}

fn home_button<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    let active = matches!(state.route, Route::Home);

    let home = button(container(lc::icon_home().size(22.0)).center(Length::Fill))
        .width(Length::Fixed(HOME_BUTTON_SIZE))
        .height(Length::Fixed(HOME_BUTTON_SIZE))
        .padding(0.0)
        .style(home_button_style(palette, active))
        .on_press(UiMessage::Navigate(Route::Home));
    ahead(home, Some(UiMessage::Hint(Route::Home)))
}

fn search_box<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    let focused = state.search.focused;
    let is_empty = state.search.input.is_empty();

    let search_icon = icons::search(20.0, if focused { palette.ink } else { palette.ink2 });

    let input = text_input("Songs, albums, artists or lyrics", &state.search.input)
        .id(SEARCH_INPUT_ID)
        .size(15.0)
        .font(FONT_REGULAR)
        .padding([10.0, 0.0])
        .width(Length::Fill)
        .style(search_input_style(palette))
        .on_input(UiMessage::SearchInputChanged)
        .on_submit(UiMessage::SearchSubmit);

    let mut focus_row = row![search_icon, input]
        .spacing(10.0)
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
            lc::icon_x().size(14.0).into(),
            32.0,
            false,
            palette,
            Some(UiMessage::SearchInputChanged(String::new())),
        );
        pill_row = pill_row.push(clear_btn);
    }

    let pill_inner = container(pill_row)
        .width(Length::Fill)
        .height(Length::Fixed(SEARCH_BOX_HEIGHT))
        .padding(Padding {
            top: 0.0,
            right: if is_empty { 12.0 } else { 6.0 },
            bottom: 0.0,
            left: 16.0,
        })
        .align_y(Vertical::Center);

    SearchPillFrame::new(
        pill_inner,
        palette,
        focused,
        UiMessage::SearchFocusChanged(true),
    )
    .into()
}

fn right_cluster<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    let show_extra = state.viewport_w == 0.0 || state.viewport_w > NARROW_EXTRA_HIDE_WIDTH;
    let mut items: Vec<Element<'a, UiMessage>> = Vec::with_capacity(6);

    if state.config.downloads.offline_mode {
        items.push(offline_pill(palette));
    }

    if state.integrations.update_info.is_some() {
        items.push(update_pill(palette));
    }

    if show_extra {
        let mini_active = state.miniplayer_open;
        items.push(icon_button(
            lc::icon_picture_in_picture_2().size(20.0).into(),
            36.0,
            mini_active,
            palette,
            Some(UiMessage::ToggleMiniplayer),
        ));

        let on_settings = matches!(state.route, Route::Settings { .. });
        items.push(icon_button(
            lc::icon_settings().size(20.0).into(),
            36.0,
            on_settings,
            palette,
            Some(UiMessage::Navigate(Route::Settings {
                tab: SettingsTab::General,
            })),
        ));
    }

    items.push(account_control(state, palette));
    items.push(window_controls(state.window_maximized, palette));

    container(row(items).spacing(4.0).align_y(Alignment::Center))
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: TOP_BAR_SIDE_PADDING,
        })
        .into()
}

fn window_controls<'a>(maximized: bool, palette: Palette) -> Element<'a, UiMessage> {
    let minimize_btn = button(container(lc::icon_minus().size(14.0)).center(Length::Fill))
        .width(Length::Fixed(WINDOW_CONTROL_WIDTH))
        .height(Length::Fixed(WINDOW_CONTROL_HEIGHT))
        .padding(0.0)
        .on_press(UiMessage::WindowMinimize)
        .style(window_control_button_style(palette));

    let max_icon: Element<'a, UiMessage> = if maximized {
        lc::icon_copy().size(14.0).into()
    } else {
        lc::icon_square().size(14.0).into()
    };
    let maximize_btn = button(container(max_icon).center(Length::Fill))
        .width(Length::Fixed(WINDOW_CONTROL_WIDTH))
        .height(Length::Fixed(WINDOW_CONTROL_HEIGHT))
        .padding(0.0)
        .on_press(UiMessage::WindowToggleMaximize)
        .style(window_control_button_style(palette));

    let close_btn = button(container(lc::icon_x().size(16.0)).center(Length::Fill))
        .width(Length::Fixed(WINDOW_CONTROL_WIDTH))
        .height(Length::Fixed(WINDOW_CONTROL_HEIGHT))
        .padding(0.0)
        .on_press(UiMessage::WindowClose)
        .style(window_close_button_style(palette));

    container(
        row![minimize_btn, maximize_btn, close_btn]
            .spacing(0.0)
            .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 6.0,
    })
    .into()
}

fn offline_pill<'a>(palette: Palette) -> Element<'a, UiMessage> {
    let content = row![
        icons::wifi_off(14.0, palette.ink),
        text("Offline")
            .size(13.0)
            .font(FONT_SEMIBOLD)
            .color(palette.ink)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(6.0)
    .align_y(Alignment::Center);

    container(
        button(container(content).center_y(Length::Fill))
            .height(Length::Fixed(32.0))
            .padding([0.0, 12.0])
            .style(secondary_button_style(palette))
            .on_press(UiMessage::ToggleOfflineMode(false)),
    )
    .padding(Padding {
        top: 0.0,
        right: 4.0,
        bottom: 0.0,
        left: 0.0,
    })
    .into()
}

fn update_pill<'a>(palette: Palette) -> Element<'a, UiMessage> {
    let content = row![
        icons::refresh(15.0, palette.well),
        text("Update")
            .size(13.0)
            .font(FONT_SEMIBOLD)
            .color(palette.well)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(6.0)
    .align_y(Alignment::Center);

    container(
        button(container(content).center_y(Length::Fill))
            .height(Length::Fixed(32.0))
            .padding([0.0, 14.0])
            .style(primary_button_style(palette))
            .on_press(UiMessage::Navigate(Route::Settings {
                tab: SettingsTab::About,
            })),
    )
    .padding(Padding {
        top: 0.0,
        right: 4.0,
        bottom: 0.0,
        left: 0.0,
    })
    .into()
}

fn account_control<'a>(state: &'a UiState, palette: Palette) -> Element<'a, UiMessage> {
    if state.account.signed_in {
        let avatar_content: Element<'a, UiMessage> = if let Some(url) = state
            .account
            .avatar
            .as_deref()
            .filter(|u| !u.is_empty() && state.images.get(u).is_some())
        {
            cover(Some(url), 28.0, 14.0, true, &state.images, palette)
        } else {
            container(icons::user(16.0, palette.ink))
                .center_x(Length::Fixed(28.0))
                .center_y(Length::Fixed(28.0))
                .style(move |_| container::Style {
                    background: Some(Background::Color(palette.ink.scale_alpha(0.12))),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: 14.0.into(),
                    },
                    ..container::Style::default()
                })
                .into()
        };

        icon_button(
            avatar_content,
            36.0,
            false,
            palette,
            Some(UiMessage::Navigate(Route::Settings {
                tab: SettingsTab::General,
            })),
        )
    } else {
        let label = text("Sign in")
            .size(14.0)
            .font(FONT_SEMIBOLD)
            .color(palette.well)
            .wrapping(text::Wrapping::None);

        container(
            button(container(label).center_y(Length::Fill))
                .height(Length::Fixed(36.0))
                .padding([0.0, 18.0])
                .style(primary_button_style(palette))
                .on_press(UiMessage::OpenSignInModal),
        )
        .padding(Padding {
            top: 0.0,
            right: 2.0,
            bottom: 0.0,
            left: 6.0,
        })
        .into()
    }
}

fn slash_keycap_hint<'a>(palette: Palette) -> Element<'a, UiMessage> {
    container(
        text("/")
            .size(11.5)
            .font(FONT_MEDIUM)
            .color(palette.ink3)
            .wrapping(text::Wrapping::None),
    )
    .padding([2.0, 7.0])
    .style(move |_| container::Style {
        background: Some(Background::Color(palette.ink.scale_alpha(0.08))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 6.0.into(),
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

fn dropdown_max_height(viewport_h: f32) -> f32 {
    if viewport_h.is_finite() && viewport_h > 0.0 {
        (viewport_h - 76.0).clamp(180.0, 560.0)
    } else {
        SEARCH_DROPDOWN_MAX_HEIGHT
    }
}

fn recent_searches_body<'a>(
    history: &[String],
    viewport_h: f32,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let mut rows: Vec<Element<'a, UiMessage>> =
        Vec::with_capacity(history.len().min(MAX_RECENT_SEARCHES));
    for entry in history.iter().take(MAX_RECENT_SEARCHES) {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        rows.push(history_row(entry, trimmed, palette));
    }

    if rows.is_empty() {
        rows.push(
            container(text("No recent searches").size(13.0).color(palette.ink3))
                .padding([9.0, 10.0])
                .width(Length::Fill)
                .into(),
        );
    }

    dropdown_scroll_list(rows, viewport_h, palette)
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
            if rich_items.len() < MAX_ITEM_SUGGESTIONS {
                rich_items.push(item);
            }
        } else if !suggestion.text.trim().is_empty()
            && text_completions.len() < MAX_QUERY_SUGGESTIONS
        {
            text_completions.push(suggestion);
        }
    }

    let mut rows: Vec<Element<'a, UiMessage>> =
        Vec::with_capacity(text_completions.len() + rich_items.len() + 2);

    for suggestion in text_completions {
        let label = ellipsize_chars(suggestion.text.trim(), SUGGESTION_TITLE_MAX_CHARS);
        let glyph = container(icons::search(16.0, palette.ink3))
            .center_x(Length::Fixed(40.0))
            .center_y(Length::Fill);
        let row_btn = button(
            row![
                glyph,
                text(label)
                    .size(14.0)
                    .font(FONT_MEDIUM)
                    .color(palette.ink)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(12.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fixed(DROPDOWN_QUERY_ROW_HEIGHT))
        .padding([0.0, 10.0])
        .style(dropdown_row_button_style(palette))
        .on_press(UiMessage::SearchPickSuggestion(suggestion.text.clone()));

        rows.push(row_btn.into());
    }

    for item in rich_items {
        rows.push(rich_suggestion_row(item, state, palette));
    }

    if rows.is_empty() && !trimmed_input.is_empty() {
        let query_label = ellipsize_chars(trimmed_input, SUGGESTION_TITLE_MAX_CHARS);
        let glyph = container(icons::search(16.0, palette.accent))
            .center_x(Length::Fixed(40.0))
            .center_y(Length::Fill);
        let submit_row = button(
            row![
                glyph,
                text(format!("Search for \"{query_label}\""))
                    .size(14.0)
                    .font(FONT_MEDIUM)
                    .color(palette.ink)
                    .shaping(text::Shaping::Auto)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(12.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fixed(DROPDOWN_QUERY_ROW_HEIGHT))
        .padding([0.0, 10.0])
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
            for entry in matching_history {
                rows.push(history_row(entry, entry.trim(), palette));
            }
        } else if state.search.loading_suggestions {
            rows.push(
                container(text("Loading suggestions…").size(13.0).color(palette.ink3))
                    .padding([8.0, 10.0])
                    .width(Length::Fill)
                    .into(),
            );
        }
    }

    dropdown_scroll_list(rows, state.viewport_h, palette)
}

fn history_row<'a>(raw_entry: &str, trimmed: &str, palette: Palette) -> Element<'a, UiMessage> {
    let glyph = container(icons::clock(16.0, palette.ink3))
        .center_x(Length::Fixed(40.0))
        .center_y(Length::Fill);
    let pick_btn = button(
        row![
            glyph,
            text(ellipsize_chars(trimmed, HISTORY_LABEL_MAX_CHARS))
                .size(14.0)
                .font(FONT_MEDIUM)
                .color(palette.ink)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(12.0)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(Padding {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 10.0,
    })
    .style(transparent_row_button_style(palette))
    .on_press(UiMessage::SearchPickSuggestion(raw_entry.to_owned()));

    let remove_btn = icon_button(
        lc::icon_x().size(12.0).into(),
        26.0,
        false,
        palette,
        Some(UiMessage::SearchRemoveHistory(raw_entry.to_owned())),
    );

    let inner = container(
        row![pick_btn, remove_btn]
            .spacing(8.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(DROPDOWN_QUERY_ROW_HEIGHT))
    .padding(Padding {
        top: 0.0,
        right: 10.0,
        bottom: 0.0,
        left: 0.0,
    });

    HistoryRowFrame::new(inner, palette).into()
}

fn rich_suggestion_row<'a>(
    item: &'a Item,
    state: &'a UiState,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let is_artist = item.kind == ItemKind::Artist;
    let thumb_url = best_thumbnail(&item.thumbs, 80);
    let art = cover(thumb_url, 40.0, 8.0, is_artist, &state.images, palette);

    let title_color = if item.unavailable {
        palette.ink3
    } else {
        palette.ink
    };
    let title_text = ellipsize_chars(item.title.trim(), SUGGESTION_TITLE_MAX_CHARS);
    let subtitle = item_suggestion_subtitle(item);

    let mut meta = column![
        text(title_text)
            .size(14.0)
            .font(FONT_MEDIUM)
            .line_height(1.25_f32)
            .color(title_color)
            .shaping(text::Shaping::Auto)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(1.5)
    .width(Length::Fill);

    if !subtitle.is_empty() {
        meta = meta.push(
            text(ellipsize_chars(&subtitle, SUGGESTION_SUBTITLE_MAX_CHARS))
                .size(13.0)
                .font(FONT_REGULAR)
                .line_height(1.25_f32)
                .color(palette.ink2)
                .shaping(text::Shaping::Auto)
                .wrapping(text::Wrapping::None),
        );
    }

    button(
        row![art, meta]
            .spacing(12.0)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(DROPDOWN_ITEM_ROW_HEIGHT))
    .padding([0.0, 10.0])
    .style(dropdown_row_button_style(palette))
    .on_press(UiMessage::SearchPickItem(item.clone()))
    .into()
}

fn dropdown_scroll_list<'a>(
    rows: Vec<Element<'a, UiMessage>>,
    viewport_h: f32,
    palette: Palette,
) -> Element<'a, UiMessage> {
    let list = column(rows).spacing(0.0).padding(8.0).width(Length::Fill);

    container(smooth(
        scrollable(list)
            .width(Length::Fill)
            .height(Length::Shrink)
            .direction(thin_scrollbar())
            .style(dropdown_scrollable_style(palette)),
    ))
    .max_height(dropdown_max_height(viewport_h))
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

const DOUBLE_CLICK_MAX_INTERVAL: Duration = Duration::from_millis(360);
const DOUBLE_CLICK_MAX_DISTANCE: f32 = 6.0;

#[derive(Default)]
struct BalancedTopBarState {
    previous_click: Option<(Instant, Point)>,
}

struct BalancedTopBar<'a, M> {
    children: [Element<'a, M>; 3],
    center_max_width: f32,
    gap: f32,
    on_dismiss_search: Option<M>,
    on_drag: Option<M>,
    on_double_click: Option<M>,
    on_right_click: Option<M>,
}

impl<'a, M> BalancedTopBar<'a, M> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        left: Element<'a, M>,
        center: Element<'a, M>,
        right: Element<'a, M>,
        center_max_width: f32,
        gap: f32,
        on_dismiss_search: Option<M>,
        on_drag: Option<M>,
        on_double_click: Option<M>,
        on_right_click: Option<M>,
    ) -> Self {
        Self {
            children: [left, center, right],
            center_max_width,
            gap,
            on_dismiss_search,
            on_drag,
            on_double_click,
            on_right_click,
        }
    }
}

impl<M: Clone> Widget<M, Theme, Renderer> for BalancedTopBar<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<BalancedTopBarState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(BalancedTopBarState::default())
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
        let left_node =
            self.children[0]
                .as_widget_mut()
                .layout(&mut tree.children[0], renderer, &left_limits);
        let left_w = left_node.size().width;

        let right_max_w = (probe_w - left_w).max(0.0);
        let right_limits = layout::Limits::new(Size::ZERO, Size::new(right_max_w, max_h));
        let right_node =
            self.children[2]
                .as_widget_mut()
                .layout(&mut tree.children[2], renderer, &right_limits);
        let right_w = right_node.size().width;

        let total_w = if finite_w {
            max.width.max(min.width)
        } else {
            (left_w + right_w + self.center_max_width + self.gap * 2.0).max(min.width)
        };

        let slots =
            compute_top_bar_slots(total_w, left_w, right_w, self.center_max_width, self.gap);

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

        if !shell.is_event_captured() {
            match event {
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                    if cursor.is_over(layout.bounds()) =>
                {
                    if let Some(dismiss_msg) = &self.on_dismiss_search
                        && !cursor.is_over(center_bounds)
                    {
                        shell.publish(dismiss_msg.clone());
                    }

                    if let Some(position) = cursor.position() {
                        let now = Instant::now();
                        let state = tree.state.downcast_mut::<BalancedTopBarState>();
                        let is_double = state.previous_click.is_some_and(|(prev_at, prev_pos)| {
                            now.saturating_duration_since(prev_at) <= DOUBLE_CLICK_MAX_INTERVAL
                                && (position.x - prev_pos.x).hypot(position.y - prev_pos.y)
                                    <= DOUBLE_CLICK_MAX_DISTANCE
                        });

                        if is_double {
                            state.previous_click = None;
                            if let Some(msg) = &self.on_double_click {
                                shell.publish(msg.clone());
                                shell.capture_event();
                            }
                        } else {
                            state.previous_click = Some((now, position));
                            if let Some(msg) = &self.on_drag {
                                shell.publish(msg.clone());
                                shell.capture_event();
                            }
                        }
                    }
                }
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right))
                    if cursor.is_over(layout.bounds()) =>
                {
                    if let Some(msg) = &self.on_right_click {
                        shell.publish(msg.clone());
                        shell.capture_event();
                    }
                }
                Event::Touch(touch::Event::FingerPressed { position, .. })
                    if layout.bounds().contains(*position) =>
                {
                    if let Some(dismiss_msg) = &self.on_dismiss_search
                        && !center_bounds.contains(*position)
                    {
                        shell.publish(dismiss_msg.clone());
                    }
                }
                _ => {}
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

        if pressed_inside {
            if !self.focused || !shell.is_event_captured() {
                shell.publish(self.on_focus.clone());
            }
            if !shell.is_event_captured() {
                shell.capture_event();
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

/// Borderless hover-responsive search pill frame matching `SearchBox.vue`
/// (`ink @ 9%` at rest -> `ink @ 13%` hover -> `ink @ 15%` focus, `22px` radius,
/// zero borders) while blocking accidental titlebar drags inside the pill.
#[derive(Default)]
struct SearchPillFrameState {
    is_hovered: bool,
}

struct SearchPillFrame<'a, M> {
    content: Element<'a, M>,
    palette: Palette,
    focused: bool,
    on_focus: M,
}

impl<'a, M> SearchPillFrame<'a, M> {
    fn new(
        content: impl Into<Element<'a, M>>,
        palette: Palette,
        focused: bool,
        on_focus: M,
    ) -> Self {
        Self {
            content: content.into(),
            palette,
            focused,
            on_focus,
        }
    }
}

impl<M: Clone> Widget<M, Theme, Renderer> for SearchPillFrame<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SearchPillFrameState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(SearchPillFrameState::default())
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
        let bounds = layout.bounds();
        let is_hovered = cursor.is_over(bounds);
        let state = tree.state.downcast_mut::<SearchPillFrameState>();
        if is_hovered != state.is_hovered {
            state.is_hovered = is_hovered;
            shell.request_redraw();
        }

        let pressed_inside = match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => is_hovered,
            Event::Touch(touch::Event::FingerPressed { position, .. }) => {
                bounds.contains(*position)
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

        if pressed_inside && !shell.is_event_captured() {
            if !self.focused {
                shell.publish(self.on_focus.clone());
            }
            shell.capture_event();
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
        let bounds = layout.bounds();
        let is_hovered = cursor.is_over(bounds);
        let bg_alpha = if self.focused {
            0.15
        } else if is_hovered {
            0.13
        } else {
            0.09
        };

        renderer.fill_quad(
            Quad {
                bounds,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: SEARCH_BOX_RADIUS.into(),
                },
                shadow: Shadow::default(),
                ..Quad::default()
            },
            Background::Color(self.palette.ink.scale_alpha(bg_alpha)),
        );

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

impl<'a, M: Clone + 'a> From<SearchPillFrame<'a, M>> for Element<'a, M> {
    fn from(frame: SearchPillFrame<'a, M>) -> Self {
        Self::new(frame)
    }
}

/// Unified hover highlight wrapper for recent-search dropdown rows so the full
/// `38px` row (including its trailing `26×26` forget button) illuminates cleanly
/// as a single `10px`-rounded surface.
#[derive(Default)]
struct HistoryRowFrameState {
    is_hovered: bool,
}

struct HistoryRowFrame<'a, M> {
    content: Element<'a, M>,
    palette: Palette,
}

impl<'a, M> HistoryRowFrame<'a, M> {
    fn new(content: impl Into<Element<'a, M>>, palette: Palette) -> Self {
        Self {
            content: content.into(),
            palette,
        }
    }
}

impl<M> Widget<M, Theme, Renderer> for HistoryRowFrame<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<HistoryRowFrameState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(HistoryRowFrameState::default())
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
        let is_hovered = cursor.is_over(layout.bounds());
        let state = tree.state.downcast_mut::<HistoryRowFrameState>();
        if is_hovered != state.is_hovered {
            state.is_hovered = is_hovered;
            shell.request_redraw();
        }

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
        let bounds = layout.bounds();
        if cursor.is_over(bounds) {
            let hover_bg =
                self.palette
                    .ink
                    .scale_alpha(if self.palette.dark { 0.13 } else { 0.10 });
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: 10.0.into(),
                    },
                    shadow: Shadow::default(),
                    ..Quad::default()
                },
                Background::Color(hover_bg),
            );
        }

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

impl<'a, M: 'a> From<HistoryRowFrame<'a, M>> for Element<'a, M> {
    fn from(frame: HistoryRowFrame<'a, M>) -> Self {
        Self::new(frame)
    }
}

// ---------------------------------------------------------------------------
// Text & Metadata Helpers
// ---------------------------------------------------------------------------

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

fn thin_scrollbar() -> scrollable::Direction {
    scrollable::Direction::Vertical(
        scrollable::Scrollbar::new()
            .width(6.0)
            .scroller_width(6.0)
            .margin(3.0),
    )
}

/// Invisible-at-rest scrollbar matching `tokens.css` (`transparent` at rest,
/// `ink @ 20%` on scrollable hover, `ink @ 38%` on thumb hover).
fn dropdown_scrollable_style(
    p: Palette,
) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    let container_hover_thumb = p.ink.scale_alpha(0.20);
    let thumb_hover_thumb = p.ink.scale_alpha(0.38);
    let drag_thumb = p.ink.scale_alpha(0.48);

    let make_rail = |thumb_color: Color, disabled: bool| scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            background: Background::Color(if disabled {
                Color::TRANSPARENT
            } else {
                thumb_color
            }),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 6.0.into(),
            },
        },
    };

    let auto_scroll = scrollable::AutoScroll {
        background: Background::Color(p.glass),
        border: Border {
            color: p.border_strong,
            width: 1.0,
            radius: 999.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if p.dark { 0.45 } else { 0.16 }),
            offset: Vector::ZERO,
            blur_radius: 12.0,
        },
        icon: p.ink2,
    };

    move |_theme, status| {
        let (v_rail, h_rail) = match status {
            scrollable::Status::Active {
                is_horizontal_scrollbar_disabled,
                is_vertical_scrollbar_disabled,
            } => (
                make_rail(Color::TRANSPARENT, is_vertical_scrollbar_disabled),
                make_rail(Color::TRANSPARENT, is_horizontal_scrollbar_disabled),
            ),
            scrollable::Status::Hovered {
                is_horizontal_scrollbar_hovered,
                is_vertical_scrollbar_hovered,
                is_horizontal_scrollbar_disabled,
                is_vertical_scrollbar_disabled,
            } => (
                make_rail(
                    if is_vertical_scrollbar_hovered {
                        thumb_hover_thumb
                    } else {
                        container_hover_thumb
                    },
                    is_vertical_scrollbar_disabled,
                ),
                make_rail(
                    if is_horizontal_scrollbar_hovered {
                        thumb_hover_thumb
                    } else {
                        container_hover_thumb
                    },
                    is_horizontal_scrollbar_disabled,
                ),
            ),
            scrollable::Status::Dragged {
                is_horizontal_scrollbar_dragged,
                is_vertical_scrollbar_dragged,
                is_horizontal_scrollbar_disabled,
                is_vertical_scrollbar_disabled,
            } => (
                make_rail(
                    if is_vertical_scrollbar_dragged {
                        drag_thumb
                    } else {
                        container_hover_thumb
                    },
                    is_vertical_scrollbar_disabled,
                ),
                make_rail(
                    if is_horizontal_scrollbar_dragged {
                        drag_thumb
                    } else {
                        container_hover_thumb
                    },
                    is_horizontal_scrollbar_disabled,
                ),
            ),
        };

        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: v_rail,
            horizontal_rail: h_rail,
            gap: None,
            auto_scroll,
        }
    }
}

fn top_bar_container_style(p: Palette) -> container::Style {
    container::Style {
        text_color: Some(p.ink),
        background: None,
        ..container::Style::default()
    }
}

fn home_button_style(p: Palette, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: 999.0.into(),
    };
    let rest_color = if active { p.ink } else { p.ink2 };

    move |_theme, status| match status {
        button::Status::Active => button::Style {
            background: Some(Background::Color(p.ink.scale_alpha(0.09))),
            text_color: rest_color,
            border,
            ..button::Style::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(p.ink.scale_alpha(0.15))),
            text_color: p.ink,
            border,
            ..button::Style::default()
        },
        button::Status::Pressed => button::Style {
            background: Some(Background::Color(p.ink.scale_alpha(0.18))),
            text_color: p.ink,
            border,
            ..button::Style::default()
        },
        button::Status::Disabled => button::Style {
            background: Some(Background::Color(p.ink.scale_alpha(0.05))),
            text_color: p.ink3.scale_alpha(0.45),
            border,
            ..button::Style::default()
        },
    }
}

fn window_control_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: WINDOW_CONTROL_RADIUS.into(),
    };

    move |_theme, status| match status {
        button::Status::Active => button::Style {
            background: None,
            text_color: p.ink2,
            border,
            ..button::Style::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(p.ink.scale_alpha(0.15))),
            text_color: p.ink,
            border,
            ..button::Style::default()
        },
        button::Status::Pressed => button::Style {
            background: Some(Background::Color(p.ink.scale_alpha(0.20))),
            text_color: p.ink,
            border,
            ..button::Style::default()
        },
        button::Status::Disabled => button::Style {
            background: None,
            text_color: p.ink2.scale_alpha(0.32),
            border,
            ..button::Style::default()
        },
    }
}

fn window_close_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let border = Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: WINDOW_CONTROL_RADIUS.into(),
    };
    let close_hover_bg = Color::from_rgb8(0xe0, 0x35, 0x2b);
    let close_press_bg = Color::from_rgb8(0xc9, 0x2c, 0x23);

    move |_theme, status| match status {
        button::Status::Active => button::Style {
            background: None,
            text_color: p.ink2,
            border,
            ..button::Style::default()
        },
        button::Status::Hovered => button::Style {
            background: Some(Background::Color(close_hover_bg)),
            text_color: Color::WHITE,
            border,
            ..button::Style::default()
        },
        button::Status::Pressed => button::Style {
            background: Some(Background::Color(close_press_bg)),
            text_color: Color::WHITE,
            border,
            ..button::Style::default()
        },
        button::Status::Disabled => button::Style {
            background: None,
            text_color: p.ink2.scale_alpha(0.32),
            border,
            ..button::Style::default()
        },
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
        icon: p.ink2,
        placeholder: p.ink2,
        value: match status {
            text_input::Status::Disabled => p.ink3,
            _ => p.ink,
        },
        selection,
    }
}

fn dropdown_card_style(p: Palette) -> container::Style {
    let (bg_alpha, rim_color, shadow) = if p.dark {
        (
            0.96,
            Color::from_rgba(1.0, 1.0, 1.0, 0.08),
            Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.50),
                offset: Vector::new(0.0, 18.0),
                blur_radius: 50.0,
            },
        )
    } else {
        (
            0.98,
            Color::from_rgba(0.0, 0.0, 0.0, 0.06),
            Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.20),
                offset: Vector::new(0.0, 16.0),
                blur_radius: 44.0,
            },
        )
    };

    container::Style {
        text_color: Some(p.ink),
        background: Some(Background::Color(p.raise.scale_alpha(bg_alpha))),
        border: Border {
            color: rim_color,
            width: 1.0,
            radius: SEARCH_DROPDOWN_RADIUS.into(),
        },
        shadow,
        ..container::Style::default()
    }
}

fn transparent_row_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let press_bg = p.ink.scale_alpha(if p.dark { 0.06 } else { 0.05 });

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
        };

        match status {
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
            button::Status::Active | button::Status::Hovered => button::Style {
                background: None,
                text_color: p.ink,
                border,
                ..button::Style::default()
            },
        }
    }
}

fn dropdown_row_button_style(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    let hover_bg = p.ink.scale_alpha(if p.dark { 0.13 } else { 0.10 });
    let press_bg = p.ink.scale_alpha(if p.dark { 0.18 } else { 0.14 });

    move |_theme, status| {
        let border = Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 10.0.into(),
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
    use ytmusic_core::{AccountInfo, Link, Thumbnail, UpdateInfo};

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
        assert_eq!(TOP_BAR_HEIGHT, 60.0);
    }

    #[test]
    fn balanced_slots_center_when_wide_and_never_overlap_when_narrow() {
        // Wide bar: center cluster sits at exact horizontal center.
        let wide = compute_top_bar_slots(1200.0, 80.0, 160.0, CENTER_CLUSTER_MAX_WIDTH, 12.0);
        assert_eq!(wide.center_width, CENTER_CLUSTER_MAX_WIDTH);
        assert!((wide.center_x - 320.0).abs() < 1e-4);
        assert!(wide.left_x + 80.0 + 12.0 <= wide.center_x);
        assert!(wide.center_x + wide.center_width + 12.0 <= wide.right_x);

        // Tight bar with both Offline + Update pills visible: shrinks smoothly, zero overlap.
        let narrow = compute_top_bar_slots(720.0, 80.0, 290.0, CENTER_CLUSTER_MAX_WIDTH, 12.0);
        assert!(narrow.center_width > 0.0 && narrow.center_width < CENTER_CLUSTER_MAX_WIDTH);
        assert!(narrow.left_x + 80.0 + 12.0 <= narrow.center_x + 1e-4);
        assert!(narrow.center_x + narrow.center_width + 12.0 <= narrow.right_x + 1e-4);

        // Pathological tiny & non-finite dimensions never panic or produce NaN.
        let tiny = compute_top_bar_slots(180.0, 80.0, 140.0, CENTER_CLUSTER_MAX_WIDTH, 12.0);
        assert!(tiny.center_width >= 0.0);
        assert!(tiny.center_x.is_finite());

        let nan = compute_top_bar_slots(
            f32::NAN,
            f32::INFINITY,
            -5.0,
            CENTER_CLUSTER_MAX_WIDTH,
            12.0,
        );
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
    fn helpers_format_ellipses_and_subtitles() {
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
                miniplayer_open: !dark,
                ..UiState::default()
            };
            state.config.downloads.offline_mode = true;
            state.integrations.update_info = Some(UpdateInfo {
                version: "0.2.0".to_owned(),
                name: "v0.2.0".to_owned(),
                notes: "Polish".to_owned(),
                url: "https://example.invalid/release".to_owned(),
            });

            // Signed-out unfocused state on Home
            let _ = top_bar(&state);

            // Settings active state
            state.route = Route::Settings {
                tab: SettingsTab::General,
            };
            let _ = top_bar(&state);

            // Signed-in focused state with recent searches (fallback avatar & cached avatar)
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

            state.images.insert(
                "https://example.invalid/avatar.png".to_owned(),
                iced::widget::image::Handle::from_rgba(2, 2, vec![255_u8; 16]),
            );
            let _ = top_bar(&state);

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

            // Narrow viewport hides extra utility buttons cleanly without panic
            state.viewport_w = 720.0;
            state.viewport_h = 520.0;
            let _ = top_bar(&state);
            assert!(search_dropdown(&state).is_some());
        }
    }

    #[test]
    fn dropdown_surface_and_scrollbar_match_reference_tokens() {
        for dark in [true, false] {
            let p = Palette::build(Seed::DEFAULT, dark);
            let card = dropdown_card_style(p);
            assert_eq!(card.border.radius.top_left, SEARCH_DROPDOWN_RADIUS);
            assert_eq!(card.border.width, 1.0);
            assert_eq!(
                card.background,
                Some(Background::Color(p.raise.scale_alpha(if dark {
                    0.96
                } else {
                    0.98
                })))
            );

            let theme = p.iced_theme();
            let scroll = dropdown_scrollable_style(p);
            let rest = scroll(
                &theme,
                scrollable::Status::Active {
                    is_horizontal_scrollbar_disabled: false,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert_eq!(
                rest.vertical_rail.scroller.background,
                Background::Color(Color::TRANSPARENT)
            );
            let hovered = scroll(
                &theme,
                scrollable::Status::Hovered {
                    is_horizontal_scrollbar_hovered: false,
                    is_vertical_scrollbar_hovered: false,
                    is_horizontal_scrollbar_disabled: false,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert_eq!(
                hovered.vertical_rail.scroller.background,
                Background::Color(p.ink.scale_alpha(0.20))
            );
            let thumb_hovered = scroll(
                &theme,
                scrollable::Status::Hovered {
                    is_horizontal_scrollbar_hovered: false,
                    is_vertical_scrollbar_hovered: true,
                    is_horizontal_scrollbar_disabled: false,
                    is_vertical_scrollbar_disabled: false,
                },
            );
            assert_eq!(
                thumb_hovered.vertical_rail.scroller.background,
                Background::Color(p.ink.scale_alpha(0.38))
            );
        }

        assert_eq!(dropdown_max_height(500.0), 424.0);
        assert_eq!(dropdown_max_height(200.0), 180.0);
        assert_eq!(dropdown_max_height(1000.0), 560.0);
        assert_eq!(dropdown_max_height(f32::NAN), SEARCH_DROPDOWN_MAX_HEIGHT);
    }
}

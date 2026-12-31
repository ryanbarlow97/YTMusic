//! Context menus as in Electron's `ContextMenu.vue`: as wide as what is in them, next to the pointer but inside
//! the window, with another one beside them where a row leads to more.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget, renderer};
use iced::time::{Duration, Instant};
use iced::widget::{button, column, container, row, scrollable, space, text};
use iced::{
    Alignment, Background, Color, Element, Event, Font, Length, Padding, Point, Rectangle,
    Renderer, Size, Theme, Vector, border, mouse, window,
};

use super::clip_text::clip_text;
use super::fit_title::text_width;
use super::frost::{Frost, frosted};
use super::overlays::divider_alpha;
use super::scroll_bar;
use super::smooth_scroll::smooth;
use crate::icons::{self, Icon};
use crate::theme::Palette;

const EDGE: f32 = 8.0;
const PADDING: f32 = 6.0;
const ROW: f32 = 34.0;
const DIVIDER: f32 = 13.0;
const NARROWEST: f32 = 208.0;
const WIDEST: f32 = 300.0;
const HIGHEST_BESIDE: f32 = 420.0;
const RADIUS: f32 = 14.0;
const HINT: f32 = 12.0;
/// So long the pointer may be on another row on its way to the menu beside it.
const ON_THE_WAY: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, PartialEq)]
pub struct MenuRow<M> {
    pub icon: Option<Icon>,
    pub label: String,
    /// The keys that do the same.
    pub hint: Option<&'static str>,
    pub is_danger: bool,
    /// It opens the menu beside this one.
    pub leads_on: bool,
    /// None for one that cannot be chosen.
    pub on_press: Option<M>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MenuEntry<M> {
    Row(MenuRow<M>),
    Divider,
}

impl<M> MenuEntry<M> {
    pub fn new(icon: impl Into<Option<Icon>>, label: impl Into<String>, on_press: M) -> Self {
        Self::Row(MenuRow {
            icon: icon.into(),
            label: label.into(),
            hint: None,
            is_danger: false,
            leads_on: false,
            on_press: Some(on_press),
        })
    }

    /// Something to read.
    pub fn note(icon: impl Into<Option<Icon>>, label: impl Into<String>) -> Self {
        Self::Row(MenuRow {
            icon: icon.into(),
            label: label.into(),
            hint: None,
            is_danger: false,
            leads_on: false,
            on_press: None,
        })
    }

    #[must_use]
    pub fn danger(mut self) -> Self {
        if let Self::Row(row) = &mut self {
            row.is_danger = true;
        }
        self
    }

    #[must_use]
    pub fn hint(mut self, keys: &'static str) -> Self {
        if let Self::Row(row) = &mut self {
            row.hint = Some(keys);
        }
        self
    }

    #[must_use]
    pub fn leading_on(mut self) -> Self {
        if let Self::Row(row) = &mut self {
            row.leads_on = true;
        }
        self
    }

    pub fn row(&self) -> Option<&MenuRow<M>> {
        match self {
            Self::Row(row) => Some(row),
            Self::Divider => None,
        }
    }

    fn height(&self) -> f32 {
        match self {
            Self::Row(_) => ROW,
            Self::Divider => DIVIDER,
        }
    }
}

/// Leaves out dividers with nothing before or after them.
pub fn compact<M>(entries: impl IntoIterator<Item = MenuEntry<M>>) -> Vec<MenuEntry<M>> {
    let mut kept: Vec<MenuEntry<M>> = Vec::new();
    for entry in entries {
        if entry.row().is_some() || kept.last().is_some_and(|last| last.row().is_some()) {
            kept.push(entry);
        }
    }
    if kept.last().is_some_and(|last| last.row().is_none()) {
        kept.pop();
    }
    kept
}

/// The next row that can be chosen from `at`, going round.
pub fn step<M>(entries: &[MenuEntry<M>], at: Option<usize>, down: bool) -> Option<usize> {
    let can_be_chosen = |place: &usize| {
        entries[*place]
            .row()
            .is_some_and(|row| row.on_press.is_some())
    };
    let places: Vec<usize> = (0..entries.len()).filter(can_be_chosen).collect();
    let last = places.len().checked_sub(1)?;
    let now = at.and_then(|at| places.iter().position(|place| *place == at));
    let next = match (now, down) {
        (None, true) => 0,
        (None, false) => last,
        (Some(now), true) => (now + 1) % places.len(),
        (Some(now), false) => now.checked_sub(1).unwrap_or(last),
    };
    Some(places[next])
}

/// One of the menus that are open.
pub struct Card<'a, M> {
    pub entries: Vec<MenuEntry<M>>,
    /// The row that the keyboard is at.
    pub selected: Option<usize>,
    /// Something above the rows, and how high it is.
    pub above: Option<(Element<'a, M>, f32)>,
}

pub struct Beside<'a, M> {
    pub card: Card<'a, M>,
    /// What the other rows of the first menu do while this one is open.
    pub on_leave: M,
}

pub fn menu<'a, M: Clone + 'a>(
    card: Card<'a, M>,
    beside: Option<Beside<'a, M>>,
    anchor: Point,
    window: Size,
    palette: Palette,
    on_close: M,
) -> Element<'a, M> {
    let leads_on = card
        .entries
        .iter()
        .position(|entry| entry.row().is_some_and(|row| row.leads_on));
    let above = |place: usize| -> f32 { card.entries[..place].iter().map(MenuEntry::height).sum() };
    let row_y = PADDING + leads_on.map_or(0.0, above);
    let on_leave = beside.as_ref().map(|beside| beside.on_leave.clone());
    let mut cards = vec![glass_card(
        card,
        false,
        window.height - 2.0 * EDGE,
        on_leave.map(|on_leave| (leads_on, on_leave)),
        palette,
    )];
    if let Some(beside) = beside {
        let highest = HIGHEST_BESIDE.min(window.height - 2.0 * EDGE);
        cards.push(glass_card(beside.card, true, highest, None, palette));
    }
    Element::new(Menu {
        cards,
        anchor,
        row_y,
        on_close,
    })
}

/// `is_beside` leaves room for a mark before every row.
fn glass_card<'a, M: Clone + 'a>(
    card: Card<'a, M>,
    is_beside: bool,
    highest: f32,
    on_leave: Option<(Option<usize>, M)>,
    palette: Palette,
) -> Element<'a, M> {
    let selected = card.selected;
    let (above, above_height) = card.above.unzip();
    let height: f32 = card.entries.iter().map(MenuEntry::height).sum();
    let room = highest - 2.0 * PADDING - above_height.unwrap_or(0.0);

    let hovered = card.entries.iter().enumerate();
    let on_hover = hovered
        .map(|(place, entry)| {
            let row = entry.row()?;
            match &on_leave {
                // The menu beside it is open
                Some((leads_on, on_leave)) => {
                    (*leads_on != Some(place)).then(|| (on_leave.clone(), ON_THE_WAY))
                }
                None if row.leads_on => Some((row.on_press.clone()?, Duration::ZERO)),
                None => None,
            }
        })
        .collect();
    let is_open = |place: usize| {
        let leads_on = on_leave.as_ref().and_then(|(leads_on, _)| *leads_on);
        selected == Some(place) || leads_on == Some(place)
    };
    let (rows, ends): (Vec<_>, Vec<_>) = card
        .entries
        .into_iter()
        .enumerate()
        .map(|(place, entry)| menu_row(entry, is_beside, is_open(place), palette))
        .unzip();
    let rows = Element::new(Rows {
        rows,
        ends,
        on_hover,
        narrowest: NARROWEST - 2.0 * PADDING,
    });
    let rows: Element<'a, M> = if height > room {
        smooth(
            scrollable(rows)
                .direction(scroll_bar::beside())
                .style(scroll_bar::style(palette))
                .height(room),
        )
    } else {
        rows
    };
    let glass = Frost::new(palette, RADIUS)
        .tint(palette.raise, 0.82)
        .blur(40.0, 1.6);
    frosted(glass, container(column![above, rows]).padding(PADDING))
}

fn menu_row<'a, M: Clone + 'a>(
    entry: MenuEntry<M>,
    leaves_gap: bool,
    is_lit: bool,
    palette: Palette,
) -> (Element<'a, M>, Option<Element<'a, M>>) {
    let entry = match entry {
        MenuEntry::Row(entry) => entry,
        MenuEntry::Divider => {
            let line = container(divider_alpha(palette, 0.14)).padding([PADDING, 4.0]);
            return (line.height(DIVIDER).into(), None);
        }
    };
    let ink = match (&entry.on_press, entry.is_danger) {
        (None, _) => palette.ink3,
        (_, true) => palette.danger,
        (_, false) => palette.ink,
    };
    let icon_ink = if entry.is_danger { ink } else { palette.ink2 };
    let mark: Option<Element<'a, M>> = match entry.icon {
        Some(icon) => Some(icon.at(16.0, icon_ink).into()),
        None if leaves_gap => Some(space().width(16.0).into()),
        None => None,
    };
    // Room for what is at the end
    let hint_width = |keys| 10.0 + text_width(keys, HINT, Font::DEFAULT);
    let end = match entry.hint {
        Some(keys) => Some(space().width(hint_width(keys))),
        None => entry.leads_on.then_some(space().width(12.0)),
    };
    let label = container(clip_text(entry.label).size(14.0).color(ink));
    let content = row![].push(mark).push(label).push(end).spacing(11.0);
    let keys = entry
        .hint
        .map(|keys| text(keys).size(HINT).color(palette.ink3).into());
    let caret = entry
        .leads_on
        .then(|| icons::CARET_RIGHT.at(12.0, palette.ink2).into());
    let caret = keys
        .or(caret)
        .map(|end: Element<'a, M>| container(end).padding(Padding::ZERO.right(10.0)).into());
    let row = button(
        container(content.align_y(Alignment::Center))
            .height(Length::Fill)
            .align_y(Alignment::Center),
    )
    .height(ROW)
    .padding([0.0, 10.0])
    .style(move |_: &Theme, status| {
        let share = match status {
            button::Status::Pressed => 0.19,
            button::Status::Hovered => 0.13,
            _ if is_lit => 0.13,
            _ => 0.0,
        };
        button::Style {
            background: Some(Background::Color(palette.ink.scale_alpha(share))),
            text_color: Color::TRANSPARENT,
            border: border::rounded(9.0),
            ..button::Style::default()
        }
    })
    .on_press_maybe(entry.on_press);
    (row.into(), caret)
}

/// A line above the rows of a menu, such as a field to find one of them.
pub fn wait<'a, M: 'a>(label: &'a str, palette: Palette) -> Element<'a, M> {
    let ring = super::waiting::spinner(16.0, palette.ink2);
    row![ring, text(label).size(14.0).color(palette.ink2)]
        .spacing(10.0)
        .padding([8.0, 10.0])
        .into()
}

/// Rows that are all as wide as the widest, with something at the right end of some.
struct Rows<'a, M> {
    rows: Vec<Element<'a, M>>,
    ends: Vec<Option<Element<'a, M>>>,
    /// What to tell when the pointer is on a row for that long.
    on_hover: Vec<Option<(M, Duration)>>,
    narrowest: f32,
}

#[derive(Debug, Default)]
struct Hovered {
    row: Option<usize>,
    since: Option<Instant>,
}

impl<'a, M> Rows<'a, M> {
    fn all(&self) -> impl Iterator<Item = &Element<'a, M>> {
        self.rows.iter().chain(self.ends.iter().flatten())
    }
}

impl<M: Clone> Widget<M, Theme, Renderer> for Rows<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Hovered>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Hovered::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.all().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.all().collect::<Vec<_>>());
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let widest = (WIDEST - 2.0 * PADDING).min(limits.max().width);
        let free = layout::Limits::new(Size::ZERO, Size::new(widest, f32::INFINITY));
        let mut width = self.narrowest.min(widest);
        for (row, tree) in self.rows.iter_mut().zip(&mut tree.children) {
            // Lines are as wide as they may be
            if row.as_widget().size().width.is_fill() {
                continue;
            }
            let node = row.as_widget_mut().layout(tree, renderer, &free);
            width = width.max(node.size().width);
        }
        let exact = layout::Limits::new(Size::new(width, 0.0), Size::new(width, f32::INFINITY));
        let mut y = 0.0;
        let mut nodes = Vec::with_capacity(self.rows.len());
        let mut places = Vec::with_capacity(self.rows.len());
        for (row, tree) in self.rows.iter_mut().zip(&mut tree.children) {
            let node = row.as_widget_mut().layout(tree, renderer, &exact);
            let height = node.size().height;
            places.push(Rectangle::new(Point::new(0.0, y), Size::new(width, height)));
            nodes.push(node.move_to((0.0, y)));
            y += height;
        }
        let trees = &mut tree.children[self.rows.len()..];
        let ends = self.ends.iter_mut().zip(places);
        let ends = ends.filter_map(|(end, place)| Some((end.as_mut()?, place)));
        for ((end, place), tree) in ends.zip(trees) {
            let node = end.as_widget_mut().layout(tree, renderer, &free);
            let size = node.size();
            nodes.push(node.move_to((
                place.width - size.width,
                place.y + (place.height - size.height) / 2.0,
            )));
        }
        layout::Node::with_children(Size::new(width, y), nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let rows = self.rows.iter_mut().zip(&mut tree.children);
        for ((row, tree), layout) in rows.zip(layout.children()) {
            row.as_widget_mut()
                .operate(tree, layout, renderer, operation);
        }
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
        let rows = self.rows.iter_mut().zip(&mut tree.children);
        for ((row, tree), layout) in rows.zip(layout.children()) {
            row.as_widget_mut().update(
                tree, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
        let hovered = tree.state.downcast_mut::<Hovered>();
        let mut rows = layout.children().take(self.rows.len());
        let row = rows.position(|row| cursor.is_over(row.bounds()));
        // Only a pointer that moves chooses
        if hovered.row != row && matches!(event, Event::Mouse(mouse::Event::CursorMoved { .. })) {
            *hovered = Hovered {
                row,
                since: row.is_some().then(Instant::now),
            };
        }
        if let (Some(row), Some(since)) = (hovered.row, hovered.since) {
            match self.on_hover.get(row).and_then(Option::as_ref) {
                Some((message, wait)) if since.elapsed() >= *wait => {
                    hovered.since = None;
                    shell.publish(message.clone());
                }
                Some((_, wait)) => {
                    shell.request_redraw_at(window::RedrawRequest::At(since + *wait));
                }
                None => {}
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
        let rows = self.rows.iter().zip(&tree.children).zip(layout.children());
        rows.map(|((row, tree), layout)| {
            row.as_widget()
                .mouse_interaction(tree, layout, cursor, viewport, renderer)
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
        let all = self.all().zip(&tree.children).zip(layout.children());
        for ((element, tree), layout) in all {
            element
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        }
    }
}

/// The cards over a window that is covered with nothing, where a press closes them.
struct Menu<'a, M> {
    cards: Vec<Element<'a, M>>,
    anchor: Point,
    /// Where the row begins that leads to the second card.
    row_y: f32,
    on_close: M,
}

/// Where a card goes so that all of it is in the window.
fn inside(at: Point, size: Size, window: Size) -> Point {
    Point::new(
        at.x.min(window.width - size.width - EDGE).max(EDGE),
        at.y.min(window.height - size.height - EDGE).max(EDGE),
    )
}

/// Where a card goes beside `card`: to the right if there is room.
fn beside(card: Rectangle, row_y: f32, size: Size, window: Size) -> Point {
    let right = card.x + card.width - 4.0;
    let x = if right + size.width + EDGE < window.width {
        right
    } else {
        card.x - size.width + 4.0
    };
    inside(Point::new(x.max(EDGE), card.y + row_y - 6.0), size, window)
}

impl<M: Clone> Widget<M, Theme, Renderer> for Menu<'_, M> {
    fn children(&self) -> Vec<Tree> {
        self.cards.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.cards);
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
        let window = limits.max();
        let free = layout::Limits::new(Size::ZERO, window);
        let mut nodes: Vec<layout::Node> = Vec::with_capacity(2);
        for (card, tree) in self.cards.iter_mut().zip(&mut tree.children) {
            let node = card.as_widget_mut().layout(tree, renderer, &free);
            let size = node.size();
            let at = match nodes.first() {
                None => inside(self.anchor, size, window),
                Some(first) => beside(first.bounds(), self.row_y, size, window),
            };
            nodes.push(node.move_to(at));
        }
        layout::Node::with_children(window, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let cards = self.cards.iter_mut().zip(&mut tree.children);
        for ((card, tree), layout) in cards.zip(layout.children()) {
            card.as_widget_mut()
                .operate(tree, layout, renderer, operation);
        }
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
        let mut is_over = false;
        let cards = self.cards.iter_mut().zip(&mut tree.children);
        // The second one lies over the first
        for ((card, tree), layout) in cards.zip(layout.children()).rev() {
            let cursor = if is_over {
                mouse::Cursor::Unavailable
            } else {
                cursor
            };
            is_over |= cursor.is_over(layout.bounds());
            card.as_widget_mut().update(
                tree, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
        if let Event::Mouse(event) = event {
            let closes = matches!(
                event,
                mouse::Event::ButtonPressed(_) | mouse::Event::WheelScrolled { .. }
            );
            if closes && !is_over {
                shell.publish(self.on_close.clone());
            }
            if !matches!(event, mouse::Event::CursorMoved { .. }) {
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
        let cards = self.cards.iter().zip(&tree.children);
        cards
            .zip(layout.children())
            .map(|((card, tree), layout)| {
                card.as_widget()
                    .mouse_interaction(tree, layout, cursor, viewport, renderer)
            })
            .max()
            // Nothing below is under the pointer
            .unwrap_or_default()
            .max(mouse::Interaction::Idle)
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
        use iced::advanced::Renderer as _;
        let cards: Vec<_> = layout.children().collect();
        let over_last = cards
            .last()
            .is_some_and(|card| cards.len() > 1 && cursor.is_over(card.bounds()));
        for (place, (card, tree)) in self.cards.iter().zip(&tree.children).enumerate() {
            let cursor = if over_last && place == 0 {
                mouse::Cursor::Unavailable
            } else {
                cursor
            };
            renderer.with_layer(*viewport, |renderer| {
                card.as_widget()
                    .draw(tree, renderer, theme, style, cards[place], cursor, viewport);
            });
        }
    }

    fn overlay<'b>(
        &'b mut self,
        _tree: &'b mut Tree,
        _layout: Layout<'b>,
        _renderer: &Renderer,
        _viewport: &Rectangle,
        _translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, M, Theme, Renderer>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(shape: &str) -> Vec<MenuEntry<()>> {
        let entry = |mark| match mark {
            '-' => MenuEntry::Divider,
            'n' => MenuEntry::note(None, "note"),
            _ => MenuEntry::new(None, "row", ()),
        };
        shape.chars().map(entry).collect()
    }

    #[test]
    fn dividers_are_only_between_rows() {
        let shape = |entries: Vec<MenuEntry<()>>| -> String {
            let mark = |entry: &MenuEntry<()>| if entry.row().is_some() { 'r' } else { '-' };
            entries.iter().map(mark).collect()
        };
        assert_eq!(shape(compact(entries("-r--rr-"))), "r-rr");
        assert_eq!(shape(compact(entries("--"))), "");
    }

    #[test]
    fn keys_go_round_and_leave_out_what_cannot_be_chosen() {
        let entries = entries("r-nr");
        assert_eq!(step(&entries, None, true), Some(0));
        assert_eq!(step(&entries, Some(0), true), Some(3));
        assert_eq!(step(&entries, Some(3), true), Some(0));
        assert_eq!(step(&entries, None, false), Some(3));
        assert_eq!(step(&entries[1..3], None, true), None);
    }

    #[test]
    fn menus_stay_in_the_window() {
        let window = Size::new(1000.0, 600.0);
        let size = Size::new(200.0, 300.0);
        let at = |x, y| inside(Point::new(x, y), size, window);
        assert_eq!(at(100.0, 100.0), Point::new(100.0, 100.0));
        assert_eq!(at(950.0, 590.0), Point::new(792.0, 292.0));
        assert_eq!(at(-5.0, -5.0), Point::new(8.0, 8.0));

        let card = |x| Rectangle::new(Point::new(x, 50.0), size);
        let next = |x| beside(card(x), 40.0, Size::new(220.0, 200.0), window);
        assert_eq!(next(100.0), Point::new(296.0, 84.0));
        assert_eq!(next(700.0), Point::new(484.0, 84.0));
    }
}

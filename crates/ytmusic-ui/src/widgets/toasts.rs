//! Short messages above the player, as in Electron's `Toasts.vue`. They fade in and out on their own time.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::time::Instant;
use iced::widget::{container, mouse_area, rich_text, row, span, text};
use iced::{
    Alignment, Color, Element, Event, Length, Point, Rectangle, Renderer, Shadow, Size, Theme,
    Vector, border, mouse, window,
};

use crate::theme::{FONT_BOLD, FONT_MEDIUM, Palette};

const GAP: f32 = 8.0;
const RADIUS: f32 = 14.0;
/// Above the player, or below the edge of the window over a video.
const ABOVE_PLAYER: f32 = 116.0;
const BELOW_EDGE: f32 = 8.0;
const FADE_SECS: f32 = 0.18;
const RISE: f32 = 8.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub message: String,
    pub action_label: Option<String>,
    /// Fades out until it is taken away.
    pub is_leaving: bool,
}

/// `over_video` puts them at the top, where they cover none of what is sung.
pub fn toasts<'a, M: Clone + 'a>(
    toasts: &'a [Toast],
    over_video: bool,
    palette: Palette,
    on_action: impl Fn(u64) -> M + 'a,
) -> Element<'a, M> {
    let widest = if over_video { 420.0 } else { 560.0 };
    let pills = toasts.iter().map(|toast| {
        let message = text(toast.message.as_str())
            .size(14.0)
            .font(FONT_MEDIUM)
            .line_height(1.45)
            .wrapping(text::Wrapping::WordOrGlyph);
        let label = toast.action_label.as_deref();
        let action = label.map(|label| {
            let label = rich_text::<(), M, Theme, Renderer>([span(label).underline(true)])
                .size(14.0)
                .font(FONT_BOLD)
                .wrapping(text::Wrapping::None);
            mouse_area(label)
                .on_press(on_action(toast.id))
                .interaction(mouse::Interaction::Pointer)
        });
        let content = row![message, action]
            .spacing(16.0)
            .align_y(Alignment::Center);
        Pill {
            id: toast.id,
            is_leaving: toast.is_leaving,
            content: container(content)
                .max_width(widest)
                .padding([10.0, 16.0])
                .into(),
        }
    });
    Element::new(Toasts {
        pills: pills.collect(),
        over_video,
        palette,
    })
}

struct Pill<'a, M> {
    id: u64,
    is_leaving: bool,
    content: Element<'a, M>,
}

struct Toasts<'a, M> {
    pills: Vec<Pill<'a, M>>,
    over_video: bool,
    palette: Palette,
}

#[derive(Default)]
struct State {
    /// How much of each one is there.
    shown: Vec<(u64, f32)>,
    last_frame: Option<Instant>,
}

impl State {
    fn shown(&self, id: u64) -> f32 {
        let known = self.shown.iter().find(|(known, _)| *known == id);
        known.map_or(0.0, |(_, shown)| *shown)
    }
}

impl<M: Clone> Widget<M, Theme, Renderer> for Toasts<'_, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.pills
            .iter()
            .map(|pill| Tree::new(&pill.content))
            .collect()
    }

    fn diff(&self, tree: &mut Tree) {
        let contents: Vec<_> = self.pills.iter().map(|pill| &pill.content).collect();
        tree.diff_children(&contents);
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
        let size = limits.max();
        let within = layout::Limits::new(Size::ZERO, Size::new(size.width * 0.9, size.height));
        let pills = self.pills.iter_mut().zip(&mut tree.children);
        let mut nodes: Vec<_> = pills
            .map(|(pill, tree)| pill.content.as_widget_mut().layout(tree, renderer, &within))
            .collect();
        let tall: f32 = nodes.iter().map(|node| node.size().height + GAP).sum();
        let mut top = if self.over_video {
            BELOW_EDGE
        } else {
            size.height - ABOVE_PLAYER - tall + GAP
        };
        for node in &mut nodes {
            let pill = node.size();
            let left = ((size.width - pill.width) / 2.0).round();
            node.move_to_mut(Point::new(left, top.round()));
            top += pill.height + GAP;
        }
        layout::Node::with_children(size, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let pills = self.pills.iter_mut().zip(&mut tree.children);
        for ((pill, tree), layout) in pills.zip(layout.children()) {
            let content = pill.content.as_widget_mut();
            content.operate(tree, layout, renderer, operation);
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
        let state = tree.state.downcast_mut::<State>();
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let passed = state
                .last_frame
                .map_or(0.0, |last| now.duration_since(last).as_secs_f32());
            let step = passed / FADE_SECS;
            let mut moves = false;
            state.shown = self
                .pills
                .iter()
                .map(|pill| {
                    let goal = if pill.is_leaving { 0.0 } else { 1.0 };
                    let shown = state.shown(pill.id);
                    let shown = shown + (goal - shown).clamp(-step, step);
                    moves |= shown != goal;
                    (pill.id, shown)
                })
                .collect();
            state.last_frame = moves.then_some(*now);
            if moves {
                shell.request_redraw();
            }
        } else if self.pills.iter().any(|pill| {
            let goal = if pill.is_leaving { 0.0 } else { 1.0 };
            state.shown(pill.id) != goal
        }) {
            shell.request_redraw();
        }

        let pills = self.pills.iter_mut().zip(&mut tree.children);
        for ((pill, tree), layout) in pills.zip(layout.children()) {
            if pill.is_leaving {
                continue;
            }
            pill.content.as_widget_mut().update(
                tree, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
            let is_press = matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_)));
            if is_press && cursor.is_over(layout.bounds()) {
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
        let pills = self.pills.iter().zip(&tree.children).zip(layout.children());
        for ((pill, tree), layout) in pills {
            if !pill.is_leaving && cursor.is_over(layout.bounds()) {
                let content = pill.content.as_widget();
                let inside = content.mouse_interaction(tree, layout, cursor, viewport, renderer);
                return inside.max(mouse::Interaction::Idle);
            }
        }
        mouse::Interaction::None
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let pills = self.pills.iter().zip(&tree.children).zip(layout.children());
        for ((pill, tree), layout) in pills {
            let shown = state.shown(pill.id);
            if shown <= 0.0 {
                continue;
            }
            // Quick at first
            let there = 1.0 - (1.0 - shown).powi(3);
            let rise = Vector::new(0.0, RISE * (1.0 - there));
            let style = renderer::Style {
                text_color: self.palette.well.scale_alpha(there),
            };
            renderer.with_translation(rise, |renderer| {
                renderer.fill_quad(
                    Quad {
                        bounds: layout.bounds(),
                        border: border::rounded(RADIUS),
                        shadow: Shadow {
                            color: Color::BLACK.scale_alpha(0.3 * there),
                            offset: Vector::new(0.0, 8.0),
                            blur_radius: 30.0,
                        },
                        ..Quad::default()
                    },
                    self.palette.ink.scale_alpha(there),
                );
                let content = pill.content.as_widget();
                content.draw(tree, renderer, theme, &style, layout, cursor, viewport);
            });
        }
    }
}

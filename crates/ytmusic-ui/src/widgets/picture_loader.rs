//! Asks for the pictures that the views wanted to show and that are not there, and notes where the pointer
//! is, as that is where menus open.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Shell, Widget};
use iced::{Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, mouse, window};
use std::cell::Cell;

use crate::image_cache::ImageCache;

/// Takes no room. Has to be in the same window as the views, which are built before it is updated, and
/// above them.
pub fn picture_loader<'a, Message: 'a>(
    images: &'a ImageCache,
    pointer: Option<&'a Cell<Point>>,
    load: fn(Vec<String>) -> Message,
) -> Element<'a, Message> {
    Element::new(PictureLoader {
        images,
        pointer,
        load,
    })
}

struct PictureLoader<'a, Message> {
    images: &'a ImageCache,
    pointer: Option<&'a Cell<Point>>,
    load: fn(Vec<String>) -> Message,
}

impl<Message> Widget<Message, Theme, Renderer> for PictureLoader<'_, Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, _: &layout::Limits) -> layout::Node {
        layout::Node::new(Size::ZERO)
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if let Some((pointer, at)) = self.pointer.zip(cursor.position()) {
            pointer.set(at);
        }
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let (urls, later) = self.images.wanted(*now);
            if !urls.is_empty() {
                shell.publish((self.load)(urls));
            }
            if let Some(later) = later {
                shell.request_redraw_at(later);
            }
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
    }
}

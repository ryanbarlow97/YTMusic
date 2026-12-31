//! Lines of about the same length, as `text-wrap: balance` makes them.

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{self, Paragraph as _};
use iced::alignment::Vertical;
use iced::{Font, Pixels, Size};

/// Chrome leaves longer texts alone.
const MOST_LINES: f32 = 6.0;

/// The least width that `content` can have without needing more lines than it does in `width`.
pub fn balanced_width(content: &str, size: f32, line_height: f32, font: Font, width: f32) -> f32 {
    let mut paragraph = Paragraph::with_text(text::Text {
        content,
        bounds: Size::new(width, f32::INFINITY),
        size: Pixels(size),
        line_height: text::LineHeight::Relative(line_height),
        font,
        align_x: text::Alignment::Default,
        align_y: Vertical::Top,
        shaping: text::Shaping::Auto,
        wrapping: text::Wrapping::Word,
    });
    let whole = paragraph.min_bounds();
    let lines = (whole.height / (size * line_height)).round();
    if !(2.0..=MOST_LINES).contains(&lines) || whole.width > width {
        return width;
    }

    let (mut narrow, mut wide) = (width / lines / 2.0, width);
    while wide - narrow > 1.0 {
        let middle = f32::midpoint(narrow, wide);
        paragraph.resize(Size::new(middle, f32::INFINITY));
        let needs = paragraph.min_bounds();
        if needs.width <= middle && needs.height <= whole.height + 1.0 {
            wide = middle;
        } else {
            narrow = middle;
        }
    }
    wide.ceil().min(width)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::FONT_HEADING;

    fn balance(content: &str, width: f32) -> f32 {
        balanced_width(content, 25.0, 1.18, FONT_HEADING, width)
    }

    #[test]
    fn lines_get_about_as_long_as_each_other() {
        let line = "Last Christmas I gave you my heart";
        let width = balance(line, 330.0);
        assert!(width < 300.0, "{width}");
        assert!((balance(line, width) - width).abs() <= 1.0);
    }

    #[test]
    fn one_line_and_long_texts_keep_their_width() {
        assert_eq!(balance("Ah", 270.0), 270.0);
        assert_eq!(balance(&"Last Christmas ".repeat(40), 270.0), 270.0);
        assert_eq!(
            balance("Donaudampfschifffahrtsgesellschaft hi", 100.0),
            100.0
        );
    }
}

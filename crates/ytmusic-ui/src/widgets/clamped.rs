//! A text cut off after so many lines, as `-webkit-line-clamp` does.

use std::cell::RefCell;

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{self, Paragraph as _};
use iced::alignment::Vertical;
use iced::{Font, Pixels, Size};

/// How a text is set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Set {
    pub width: f32,
    pub size: f32,
    pub line_height: f32,
    pub font: Font,
}

impl Set {
    fn height(self, content: &str) -> f32 {
        Paragraph::with_text(text::Text {
            content,
            bounds: Size::new(self.width, f32::INFINITY),
            size: Pixels(self.size),
            line_height: text::LineHeight::Relative(self.line_height),
            font: self.font,
            align_x: text::Alignment::Default,
            align_y: Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::WordOrGlyph,
        })
        .min_height()
    }
}

struct Known {
    content: String,
    set: Set,
    lines: usize,
    cut: Option<String>,
}

thread_local! {
    /// The last one, as a page asks for the same one over and over.
    static LAST: RefCell<Option<Known>> = const { RefCell::new(None) };
}

/// The start of `content` that fits on `lines` lines, or nothing if all of it does.
pub fn clamped(content: &str, set: Set, lines: usize) -> Option<String> {
    LAST.with_borrow_mut(|last| {
        if let Some(known) = last.as_ref()
            && known.content == content
            && known.set == set
            && known.lines == lines
        {
            return known.cut.clone();
        }
        let cut = cut(content, set, lines);
        *last = Some(Known {
            content: content.to_owned(),
            set,
            lines,
            cut: cut.clone(),
        });
        cut
    })
}

fn cut(content: &str, set: Set, lines: usize) -> Option<String> {
    let most = (lines as f32 + 0.5) * set.size * set.line_height;
    // No line holds more than this many letters
    let ends: Vec<usize> = content
        .char_indices()
        .map(|(at, _)| at)
        .take(lines * (set.width / set.size * 5.0) as usize + 2)
        .collect();
    let all_there = ends.len() == content.chars().count();
    if all_there && set.height(content) <= most {
        return None;
    }
    let shortened = |count: usize| {
        let end = ends.get(count).copied().unwrap_or(content.len());
        format!("{}…", content[..end].trim_end())
    };
    let (mut fits, mut too_long) = (0, ends.len());
    while too_long - fits > 1 {
        let middle = usize::midpoint(fits, too_long);
        if set.height(&shortened(middle)) <= most {
            fits = middle;
        } else {
            too_long = middle;
        }
    }
    Some(shortened(fits))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SET: Set = Set {
        width: 300.0,
        size: 14.0,
        line_height: 1.45,
        font: Font::DEFAULT,
    };

    #[test]
    fn a_short_text_is_left_alone() {
        assert_eq!(clamped("Ten songs for the winter.", SET, 2), None);
        assert_eq!(clamped("", SET, 2), None);
    }

    #[test]
    fn a_long_text_ends_in_the_second_line() {
        let long = "Many words that go on and on. ".repeat(40);
        let cut = clamped(&long, SET, 2).unwrap();
        assert!(cut.ends_with('…') && cut.len() < long.len());
        assert!(SET.height(&cut) <= 2.5 * 14.0 * 1.45);
        let line_breaks = clamped("one\ntwo\nthree", SET, 2).unwrap();
        assert_eq!(line_breaks, "one\ntwo…");
    }
}

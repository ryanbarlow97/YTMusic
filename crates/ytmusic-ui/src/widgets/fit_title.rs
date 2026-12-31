//! Titles as large as their space allows, as in Electron's `FitTitle.vue`.

use std::borrow::Cow;

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{self, Paragraph as _};
use iced::alignment::Vertical;
use iced::widget::Column;
use iced::{Color, Element, Font, Length, Pixels, Size};

use crate::theme::FONT_EXTRABOLD;

const LEADING: f32 = 0.98;
const SMALLEST: f32 = 24.0;

/// How wide `content` is on one line.
pub fn text_width(content: &str, size: f32, font: Font) -> f32 {
    Paragraph::with_text(text::Text {
        content,
        bounds: Size::INFINITE,
        size: Pixels(size),
        line_height: text::LineHeight::default(),
        font,
        align_x: text::Alignment::Default,
        align_y: Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    })
    .min_width()
}

/// As much of `content` as fits, with an ellipsis if that is not all.
pub fn shortened(content: &str, size: f32, font: Font, width: f32) -> Cow<'_, str> {
    shorten(content, width, |part| {
        // Most are far too short to need measuring
        let most = part.chars().count() as f32 * size;
        if most <= width {
            most
        } else {
            text_width(part, size, font)
        }
    })
}

fn shorten(content: &str, width: f32, width_of: impl Fn(&str) -> f32) -> Cow<'_, str> {
    if width_of(content) <= width {
        return content.into();
    }
    let ends: Vec<usize> = content.char_indices().map(|(at, _)| at).collect();
    let part = |count: usize| format!("{}…", content[..ends[count]].trim_end());
    let fits = |count: &usize| width_of(&part(*count)) <= width;
    let counts: Vec<usize> = (0..ends.len()).collect();
    part(counts.partition_point(fits).saturating_sub(1)).into()
}

/// Splits into `count` lines so that the longest one is as short as possible.
fn split(words: &[&str], count: usize) -> Option<Vec<String>> {
    if count > words.len() {
        return None;
    }
    if count == 1 {
        return Some(vec![words.join(" ")]);
    }
    let longest = |lines: &[String]| lines.iter().map(|line| line.chars().count()).max();
    (1..=words.len() - count + 1)
        .filter_map(|cut| {
            let mut lines = split(&words[cut..], count - 1)?;
            lines.insert(0, words[..cut].join(" "));
            Some(lines)
        })
        .min_by_key(|lines| longest(lines))
}

/// The size and the lines for a box, where `width_of` measures a line at a size of 1.
fn fit(
    title: &str,
    width: f32,
    height: f32,
    largest: f32,
    most_lines: usize,
    width_of: impl Fn(&str) -> f32,
) -> (f32, Vec<String>) {
    let words: Vec<&str> = title.split_whitespace().take(36).collect();
    let mut chosen: Option<(f32, Vec<String>)> = None;
    for count in 1..=most_lines.min(words.len()) {
        let Some(lines) = split(&words, count) else {
            continue;
        };
        let widest = lines.iter().map(|line| width_of(line)).fold(0.0, f32::max);
        if widest <= 0.0 {
            continue;
        }
        let size = largest
            .min(height / (count as f32 * LEADING))
            .min((width - 2.0) / widest);
        // Another line has to earn its place with clearly larger type
        if chosen
            .as_ref()
            .is_none_or(|(before, _)| size > before * 1.22)
        {
            chosen = Some((size, lines));
        }
    }
    match chosen {
        Some((size, lines)) if size > SMALLEST => (size.floor(), lines),
        _ => (SMALLEST, vec![title.trim().to_owned()]),
    }
}

pub fn fit_title<'a, Message: 'a>(
    title: &str,
    width: f32,
    height: f32,
    largest: f32,
    most_lines: usize,
    colour: Color,
) -> Element<'a, Message> {
    let (size, lines) = fit(title, width, height, largest, most_lines, |line| {
        text_width(line, 100.0, FONT_EXTRABOLD) / 100.0
    });
    Column::with_children(lines.into_iter().map(|line| {
        iced::widget::text(line)
            .size(size)
            .font(FONT_EXTRABOLD)
            .line_height(LEADING)
            .color(colour)
            .shaping(text::Shaping::Advanced)
            .wrapping(if size > SMALLEST {
                text::Wrapping::None
            } else {
                text::Wrapping::WordOrGlyph
            })
            .into()
    }))
    .width(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letters(line: &str) -> f32 {
        line.chars().count() as f32 * 0.6
    }

    #[test]
    fn short_name_gets_the_largest_size_on_one_line() {
        let (size, lines) = fit("Taylor Swift", 1200.0, 240.0, 132.0, 2, letters);
        assert_eq!((size, lines), (132.0, vec!["Taylor Swift".to_owned()]));
    }

    #[test]
    fn long_name_breaks_evenly_and_fits() {
        let title = "Godspeed You! Black Emperor and Friends";
        let (size, lines) = fit(title, 700.0, 240.0, 132.0, 2, letters);
        assert_eq!(lines.join(" "), title);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|line| letters(line) * size <= 700.0));
        assert!(size * LEADING * 2.0 <= 240.0);
    }

    #[test]
    fn long_names_end_in_an_ellipsis() {
        let width_of = |part: &str| part.chars().count() as f32;
        assert_eq!(shorten("Speak Now", 9.0, width_of), "Speak Now");
        assert_eq!(shorten("Speak Now Então", 11.0, width_of), "Speak Now…");
        assert_eq!(shorten("Então é", 5.0, width_of), "Entã…");
        assert_eq!(shorten("Então", 0.0, width_of), "…");
    }

    #[test]
    fn nothing_gets_smaller_than_can_be_read() {
        let (size, lines) = fit(&"word ".repeat(60), 300.0, 100.0, 96.0, 3, letters);
        assert_eq!((size, lines.len()), (SMALLEST, 1));
        assert_eq!(fit("", 300.0, 100.0, 96.0, 3, letters).0, SMALLEST);
    }
}

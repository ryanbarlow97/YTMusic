//! The listener's own colours, from a CSS file as Electron took one. There is no web page here that the rest
//! of a stylesheet could apply to, so only the colours that the look is made of count: `--accent: #7cf;` and
//! so on, whatever the rule says that they are for. Rules for a light or a dark scheme count for that one.

use crate::theme::oklch_to_color;
use iced::Color;

/// The colours that someone chose, for each scheme.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stylesheet {
    pub dark: Own,
    pub light: Own,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Own {
    pub well: Option<Color>,
    pub ground: Option<Color>,
    pub raise: Option<Color>,
    pub raise2: Option<Color>,
    pub ink: Option<Color>,
    pub ink2: Option<Color>,
    pub ink3: Option<Color>,
    pub accent: Option<Color>,
    pub on_accent: Option<Color>,
    pub glow: Option<Color>,
    pub danger: Option<Color>,
}

impl Own {
    fn place(&mut self, name: &str) -> Option<&mut Option<Color>> {
        Some(match name {
            "--well" => &mut self.well,
            "--ground" => &mut self.ground,
            "--raise" => &mut self.raise,
            "--raise-2" => &mut self.raise2,
            "--ink" => &mut self.ink,
            "--ink-2" => &mut self.ink2,
            "--ink-3" => &mut self.ink3,
            "--accent" => &mut self.accent,
            "--on-accent" => &mut self.on_accent,
            "--glow" => &mut self.glow,
            "--danger" => &mut self.danger,
            _ => return None,
        })
    }
}

impl Stylesheet {
    #[must_use]
    pub fn parse(css: &str) -> Self {
        let mut found = Self::default();
        found.read(&without_comments(css), None);
        found
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// `dark` is the scheme that the rules around these are for, if it is one.
    fn read(&mut self, mut css: &str, dark: Option<bool>) {
        while let Some(open) = css.find('{') {
            let (head, rest) = (&css[..open], &css[open + 1..]);
            let head = head.rsplit([';', '}']).next().unwrap_or_default();
            let end = end_of(rest);
            let body = &rest[..end];
            let dark = scheme_of(head).or(dark);
            if body.contains('{') {
                self.read(body, dark);
            } else {
                self.take(body, dark);
            }
            css = rest.get(end + 1..).unwrap_or_default();
        }
    }

    fn take(&mut self, body: &str, dark: Option<bool>) {
        for (name, value) in body.split(';').filter_map(|line| line.split_once(':')) {
            let Some(colour) = colour(value) else {
                continue;
            };
            let schemes = [(&mut self.dark, true), (&mut self.light, false)];
            for (own, _) in schemes
                .into_iter()
                .filter(|(_, is_dark)| dark.is_none_or(|dark| dark == *is_dark))
            {
                if let Some(place) = own.place(name.trim()) {
                    *place = Some(colour);
                }
            }
        }
    }
}

/// `:root[data-scheme="light"]` and `@media (prefers-color-scheme: light)`.
fn scheme_of(head: &str) -> Option<bool> {
    let says = |scheme: &str| head.contains("scheme") && head.contains(scheme);
    match (says("dark"), says("light")) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

/// Where the bracket that closes a rule is.
fn end_of(rule: &str) -> usize {
    let mut open = 0;
    for (place, letter) in rule.char_indices() {
        match letter {
            '{' => open += 1,
            '}' if open == 0 => return place,
            '}' => open -= 1,
            _ => {}
        }
    }
    rule.len()
}

fn without_comments(css: &str) -> String {
    let mut parts = css.split("/*");
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |kept, part| {
        kept + part.split_once("*/").map_or("", |(_, after)| after)
    })
}

/// `#7cf`, `#77ccff`, `rgb(119 204 255)`, `hsl(200 100% 73%)` or `oklch(0.8 0.1 230)`.
fn colour(value: &str) -> Option<Color> {
    let value = value.trim().to_ascii_lowercase();
    let value = value.trim_end_matches("!important").trim_end();
    if value.starts_with('#') {
        return value.parse().ok();
    }
    let (kind, rest) = value.split_once('(')?;
    let numbers = rest.strip_suffix(')')?;
    let mut numbers = numbers
        .split([' ', ',', '/', '\t', '\n'])
        .filter(|number| !number.is_empty());
    // A percentage is one of `whole`
    let mut next = |whole: f32| {
        let number = numbers.next()?;
        let number = match number.strip_suffix('%') {
            Some(share) => share.parse::<f32>().ok()? / 100.0 * whole,
            None => number.trim_end_matches("deg").parse().ok()?,
        };
        number.is_finite().then_some(number)
    };
    match kind.trim_end_matches('a').trim() {
        "rgb" => {
            let mut next = || Some((next(255.0)? / 255.0).clamp(0.0, 1.0));
            Some(Color::from_rgb(next()?, next()?, next()?))
        }
        "hsl" => {
            let (h, s, l) = (next(360.0)?, next(100.0)?, next(100.0)?);
            let (s, l) = ((s / 100.0).clamp(0.0, 1.0), (l / 100.0).clamp(0.0, 1.0));
            let part = |n: f32| {
                let k = (n + h.rem_euclid(360.0) / 30.0) % 12.0;
                l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
            };
            Some(Color::from_rgb(part(0.0), part(8.0), part(4.0)))
        }
        "oklch" => Some(oklch_to_color(next(1.0)?, next(0.4)?, next(360.0)?, 1.0)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_found_wherever_they_are() {
        let css = "@import 'x.css'; /* --ink: #000; */
            :root { --accent: #7cf; --ease: linear; --well:rgb(8, 6, 7) !important }
            .tinted { --ground: hsl(120deg 100% 50%) }
            :root[data-scheme='light'] { --accent: #036; }
            @media (prefers-color-scheme: dark) { a { color: red } :root { --ink: #eee } }
            :root { --danger: nothing; --glow: rgb(1 2) ";
        let found = Stylesheet::parse(css);
        let hex = |hex: &str| hex.parse::<Color>().ok();
        let both = Own {
            well: Some(Color::from_rgb8(8, 6, 7)),
            ground: hex("#0f0"),
            ..Own::default()
        };
        let dark = Own {
            accent: hex("#7cf"),
            ink: hex("#eee"),
            ..both
        };
        let accent = hex("#036");
        assert_eq!(found.dark, dark);
        assert_eq!(found.light, Own { accent, ..both });
        assert!(Stylesheet::parse("body { color: red }").is_empty());
        assert!(Stylesheet::parse("}{}}{ /*").is_empty());
    }
}

//! Text that fades towards an edge, as `mask-image: linear-gradient()` makes it.

use iced::Rectangle;

const STRIP: f32 = 4.0;

/// Cuts a text inside `whole` into strips thin enough to fade it, each with its strength. `strength` gets
/// the place as a share of the height of `whole`.
pub fn strips(
    text: Rectangle,
    whole: Rectangle,
    strength: impl Fn(f32) -> f32,
) -> impl Iterator<Item = (Rectangle, f32)> {
    let last = ((text.y + text.height).min(whole.y + whole.height) - whole.y).max(0.0);
    let mut from = ((text.y - whole.y).max(0.0) / STRIP).floor() * STRIP;
    std::iter::from_fn(move || {
        if from >= last {
            return None;
        }
        // One strip for as long as nothing fades
        let mut to = from + STRIP;
        while to < last
            && strength(from / whole.height) >= 1.0
            && strength(to / whole.height) >= 1.0
        {
            to += STRIP;
        }
        let strip = Rectangle {
            y: whole.y + from,
            height: to - from,
            ..whole
        };
        let middle = f32::midpoint(from, to);
        from = to;
        Some((strip, strength(middle / whole.height).clamp(0.0, 1.0)))
    })
    .filter(|(_, strength)| *strength > 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_cover_a_line_once() {
        let whole = Rectangle {
            x: 0.0,
            y: 100.0,
            width: 344.0,
            height: 1000.0,
        };
        let cut = |y| {
            let line = Rectangle {
                y,
                height: 59.0,
                ..whole
            };
            strips(line, whole, |share| (0.88 - share) / 0.18).collect::<Vec<_>>()
        };

        let plain = cut(108.0);
        assert_eq!(plain.len(), 1);
        assert!(plain[0].0.y <= 108.0 && plain[0].0.y + plain[0].0.height >= 167.0);

        let fading = cut(880.0);
        assert!(fading.len() > 10);
        for pair in fading.windows(2) {
            assert_eq!(pair[0].0.y + pair[0].0.height, pair[1].0.y);
            assert!(pair[0].1 > pair[1].1);
        }
        assert!(cut(990.0).is_empty());
        assert!(cut(30.0).is_empty());
    }
}

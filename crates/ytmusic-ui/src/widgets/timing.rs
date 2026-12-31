//! The timing functions of CSS.

/// `ease`, which is what CSS uses unless told otherwise.
pub const EASE: [f32; 4] = [0.25, 0.1, 0.25, 1.0];
/// `--ease` in Electron's `tokens.css`.
pub const OUT: [f32; 4] = [0.2, 0.8, 0.2, 1.0];

/// How far along something is at the share `at` of its time, as `cubic-bezier()` has it.
pub fn timed([x1, y1, x2, y2]: [f32; 4], at: f32) -> f32 {
    if at <= 0.0 || at >= 1.0 {
        return at.clamp(0.0, 1.0);
    }
    let point = |a: f32, b: f32, t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..20 {
        let middle = f32::midpoint(low, high);
        if point(x1, x2, middle) < at {
            low = middle;
        } else {
            high = middle;
        }
    }
    point(y1, y2, f32::midpoint(low, high))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_go_as_chrome_has_them() {
        assert_eq!(timed(EASE, 0.0), 0.0);
        assert_eq!(timed(EASE, 1.0), 1.0);
        assert!((timed(EASE, 0.5) - 0.8024).abs() < 0.001);
        assert!((timed(EASE, 0.25) - 0.4085).abs() < 0.001);
        assert!(timed(OUT, 0.25) > timed(EASE, 0.25));
    }
}

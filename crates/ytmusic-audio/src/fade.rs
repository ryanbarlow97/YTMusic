//! How the end of one song and the start of the next are mixed.

use std::f32::consts::FRAC_PI_2;

/// What is shorter would sound like a mistake.
const SHORTEST_SECS: f64 = 1.0;

/// How long a song fades into the next one if that begins now, with `left` seconds to go. Nothing if it is too
/// early for that, or too late. A short song keeps two thirds for itself.
pub(crate) fn fade_from_here(wanted: f64, left: f64, lasts: f64, next_lasts: f64) -> Option<f64> {
    let longest = wanted.min(lasts.min(next_lasts) / 3.0);
    (SHORTEST_SECS..=longest).contains(&left).then_some(left)
}

/// A song that gives way to another. Both together are about as loud all the way.
pub(crate) struct Fade {
    done: usize,
    frames: usize,
}

impl Fade {
    pub(crate) fn new(secs: f64, rate: u32) -> Self {
        Self {
            done: 0,
            frames: (secs * f64::from(rate)).round() as usize,
        }
    }

    pub(crate) fn frames_left(&self) -> usize {
        self.frames - self.done
    }

    /// Mixes as much as there is of `new`, and returns how many frames that was. There may be less of `old`,
    /// which is over then.
    pub(crate) fn mix(&mut self, old: &[f32], new: &[f32], mixed: &mut Vec<f32>) -> usize {
        let frames = self.frames_left().min(new.len() / 2);
        let old = old.as_chunks::<2>().0.iter().copied();
        let old = old.chain(std::iter::repeat([0.0; 2]));
        for (&[l, r], [old_l, old_r]) in new.as_chunks::<2>().0[..frames].iter().zip(old) {
            let (up, down) = (self.done as f32 / self.frames as f32 * FRAC_PI_2).sin_cos();
            mixed.push(l * up + old_l * down);
            mixed.push(r * up + old_r * down);
            self.done += 1;
        }
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fade_fits_into_both_songs() {
        // Too early, in time, and late
        assert_eq!(fade_from_here(6.0, 6.1, 200.0, 200.0), None);
        assert_eq!(fade_from_here(6.0, 6.0, 200.0, 200.0), Some(6.0));
        assert_eq!(fade_from_here(6.0, 2.5, 200.0, 200.0), Some(2.5));
        assert_eq!(fade_from_here(6.0, 0.9, 200.0, 200.0), None);
        // A short song on either side, one that is too short, and one that nobody knows the length of
        assert_eq!(fade_from_here(12.0, 11.0, 200.0, 30.0), None);
        assert_eq!(fade_from_here(12.0, 10.0, 30.0, 200.0), Some(10.0));
        assert_eq!(fade_from_here(12.0, 0.5, 200.0, 2.0), None);
        assert_eq!(fade_from_here(12.0, 5.0, 200.0, 0.0), None);
        // It is off
        assert_eq!(fade_from_here(0.0, 1.0, 200.0, 200.0), None);
    }

    #[test]
    fn one_goes_as_the_other_comes() {
        let mut fade = Fade::new(1.0, 1000);
        let (old, new) = ([1.0, 0.0].repeat(1000), [0.0, 1.0].repeat(1000));
        let mut mixed = Vec::new();
        assert_eq!(fade.mix(&old[..600], &new[..800], &mut mixed), 400);
        assert_eq!(fade.mix(&old[600..], &new[800..], &mut mixed), 600);
        assert_eq!((fade.frames_left(), mixed.len()), (0, 2000));
        let at = |frame: usize| (mixed[frame * 2], mixed[frame * 2 + 1]);
        assert_eq!(at(0), (1.0, 0.0));
        let (down, up) = at(200);
        assert!((down * down + up * up - 1.0).abs() < 1e-5 && down > up);
        // The old one was over there
        assert_eq!(at(350).0, 0.0);
        assert!(at(999).0 < 0.01 && at(999).1 > 0.99);
    }
}

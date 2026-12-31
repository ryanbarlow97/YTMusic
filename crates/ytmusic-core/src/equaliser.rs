//! What the bands of the equaliser do to the sound, as in Electron's `sound.ts`.

use std::f64::consts::PI;

use crate::types::{EQ_FREQUENCIES, EqPreset};

/// How far a band can be moved, in decibels.
pub const EQ_REACH: f32 = 12.0;

/// The Q of each band's filter.
pub const FILTER_WIDTH: f64 = 1.2;

const BANDS: usize = EQ_FREQUENCIES.len();

/// The gain in decibels of one band's filter, a peaking biquad, at a frequency.
fn band_at(hertz: f64, middle: f64, gain: f64, rate: f64) -> f64 {
    let a = 10_f64.powf(gain / 40.0);
    let w0 = 2.0 * PI * middle / rate;
    let alpha = w0.sin() / (2.0 * FILTER_WIDTH);
    let phi = 4.0 * (PI * hertz / rate).sin().powi(2);
    let power = |side: f64| {
        let (x, y, z) = (1.0 + side, -2.0 * w0.cos(), 1.0 - side);
        (x + y + z).powi(2) - phi * (x * y + 4.0 * x * z + y * z) + phi * phi * x * z
    };
    10.0 * (power(alpha * a) / power(alpha / a)).log10()
}

/// How much a set of filters lifts one frequency, in decibels.
pub fn lift_at(hertz: f64, filters: &[f64; BANDS], rate: f64) -> f64 {
    let bands = EQ_FREQUENCIES.iter().zip(filters);
    bands
        .filter(|(_, gain)| **gain != 0.0)
        .map(|(middle, gain)| band_at(hertz, f64::from(*middle), *gain, rate))
        .sum()
}

/// The filter gains that make the sound follow the bands as they were set. Neighbouring filters reach into
/// each other, so using the bands' own gains would lift two raised neighbours too far.
pub fn filters_for(gains: &[f32; BANDS], rate: f64) -> [f64; BANDS] {
    let gains = gains.map(|gain| {
        if gain.is_finite() {
            f64::from(gain.clamp(-EQ_REACH, EQ_REACH))
        } else {
            0.0
        }
    });
    let mut filters = gains;
    if gains.iter().all(|gain| *gain == 0.0) {
        return filters;
    }
    for _ in 0..24 {
        let now = EQ_FREQUENCIES.map(|hertz| lift_at(f64::from(hertz), &filters, rate));
        for ((filter, gain), now) in filters.iter_mut().zip(gains).zip(now) {
            *filter = (*filter + (gain - now) * 0.7).clamp(-30.0, 30.0);
        }
    }
    filters
}

pub fn builtin_eq_presets() -> Vec<EqPreset> {
    const PRESETS: [(&str, [f32; BANDS]); 8] = [
        ("Flat", [0.0; BANDS]),
        ("Bass", [7.0, 6.0, 4.5, 2.0, 0.0, 0.0, 0.0, 0.0, 0.5, 1.0]),
        ("Treble", [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 2.0, 4.0, 5.5, 6.0]),
        (
            "Vocals",
            [-3.0, -2.5, -1.0, 1.0, 3.0, 4.0, 3.5, 2.0, 0.5, -0.5],
        ),
        (
            "Electronic",
            [6.0, 5.0, 1.5, 0.0, -2.0, 1.5, 1.0, 1.5, 4.0, 5.0],
        ),
        (
            "Rock",
            [5.0, 4.0, 2.0, -0.5, -1.5, -0.5, 1.5, 3.0, 4.0, 4.0],
        ),
        (
            "Acoustic",
            [3.0, 3.0, 2.0, 0.5, 1.0, 1.0, 2.0, 2.5, 2.0, 1.5],
        ),
        (
            "Small speakers",
            [-6.0, 2.0, 5.0, 4.0, 1.0, 0.0, 1.0, 2.5, 3.0, 2.0],
        ),
    ];
    let presets = PRESETS.map(|(name, gains)| EqPreset {
        id: name.to_lowercase().replace(' ', "_"),
        name: name.to_owned(),
        gains,
        custom: false,
    });
    presets.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_goes_where_the_bands_are() {
        for preset in builtin_eq_presets() {
            let filters = filters_for(&preset.gains, 48_000.0);
            for (hertz, wanted) in EQ_FREQUENCIES.iter().zip(preset.gains) {
                let lift = lift_at(f64::from(*hertz), &filters, 48_000.0);
                let name = &preset.name;
                assert!(
                    (lift - f64::from(wanted)).abs() < 0.3,
                    "{name}: {lift} at {hertz}, not {wanted}"
                );
            }
        }
        assert_eq!(filters_for(&[f32::NAN; BANDS], 48_000.0), [0.0; BANDS]);
    }

    #[test]
    fn one_filter_lifts_its_middle_by_its_gain() {
        let mut filters = [0.0; BANDS];
        filters[5] = 6.0;
        assert!((lift_at(1000.0, &filters, 48_000.0) - 6.0).abs() < 1e-9);
        assert!(lift_at(20.0, &filters, 48_000.0).abs() < 0.1);
    }
}

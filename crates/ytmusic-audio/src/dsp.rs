use std::f32::consts::PI as PI_F32;
use std::f64::consts::PI as PI_F64;
use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use ytmusic_core::equaliser::{FILTER_WIDTH, filters_for};
use ytmusic_core::{EQ_FREQUENCIES, LEVEL_BANDS, SoundSettings};

use crate::types::SpectrumFrame;

/// FFT window size for the pre-volume spectrum & kick detector.
pub const SPECTRUM_FFT_SIZE: usize = 4096;

/// Lowest log-spaced spectrum band edge in Hz.
pub const SPECTRUM_MIN_HZ: f32 = 36.0;

/// Highest log-spaced spectrum band edge in Hz.
pub const SPECTRUM_MAX_HZ: f32 = 15_000.0;

/// Safety limiter soft-knee onset (~ -1.4 dBFS).
const LIMITER_KNEE: f32 = 0.85;

/// Safety limiter hard ceiling (-0.5 dBFS).
const LIMITER_CEILING: f32 = 0.944_060_86;

/// Smooth volume/mute ramp duration in seconds (5 ms prevents clicks).
const VOLUME_RAMP_SECS: f32 = 0.005;

/// Kick detector silence floor (RMS below this never triggers a kick).
const KICK_RMS_SILENCE_FLOOR: f32 = 0.015;

/// Minimum raw sub-bass amplitude required to register a kick onset.
const KICK_BASS_MIN_AMP: f32 = 0.06;

/// Number of active spectrum frames after silence/reset required before kick can trigger.
const KICK_WARMUP_FRAMES: u32 = 8;

/// Computes the target linear gain for a volume level, mute state, and cubic curve toggle.
#[inline]
pub fn effective_volume_gain(volume: f32, muted: bool, ratio_volume: bool) -> f32 {
    if muted {
        return 0.0;
    }
    let v = volume.clamp(0.0, 1.0);
    if ratio_volume { v * v * v } else { v }
}

/// Maps a frequency in Hz to its 0-based log-spaced spectrum band index in `0..LEVEL_BANDS`.
pub fn frequency_to_band_index(freq_hz: f32) -> usize {
    let clamped = freq_hz.clamp(SPECTRUM_MIN_HZ, SPECTRUM_MAX_HZ);
    let ratio = (clamped / SPECTRUM_MIN_HZ).ln() / (SPECTRUM_MAX_HZ / SPECTRUM_MIN_HZ).ln();
    ((ratio * LEVEL_BANDS as f32).floor() as usize).min(LEVEL_BANDS - 1)
}

#[inline]
fn sanitize_sample(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

#[inline]
fn flush_denormal_f64(x: f64) -> f64 {
    if x.abs() < 1e-24 { 0.0 } else { x }
}

/// 4-point Catmull-Rom / cubic Hermite interpolation on `t in [0, 1]`.
#[inline]
fn hermite4(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c0 = y1;
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + c0
}

/// Stateful stereo 4-point Hermite resampler used for sample-rate conversion and varispeed.
pub(crate) struct StereoHermiteResampler {
    history: Vec<[f32; 2]>,
    phase: f64,
}

impl StereoHermiteResampler {
    pub(crate) fn new() -> Self {
        Self {
            history: vec![[0.0, 0.0]],
            phase: 1.0,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.history.clear();
        self.history.push([0.0, 0.0]);
        self.phase = 1.0;
    }

    /// Appends stereo interleaved `input` frames and writes resampled stereo interleaved frames
    /// to `output`, advancing the input phase by `step_ratio` (`in_frames / out_frames`) per frame.
    pub(crate) fn process(&mut self, input: &[f32], step_ratio: f64, output: &mut Vec<f32>) {
        if input.len() < 2 || !step_ratio.is_finite() || step_ratio <= 0.0 {
            return;
        }
        let in_frames = input.len() / 2;
        self.history.reserve(in_frames);
        for &[l, r] in input.as_chunks::<2>().0 {
            self.history.push([sanitize_sample(l), sanitize_sample(r)]);
        }

        let estimated =
            ((self.history.len() as f64 / step_ratio).ceil() as usize).saturating_mul(2);
        output.reserve(estimated);

        loop {
            let idx = self.phase.floor() as usize;
            if idx + 2 >= self.history.len() {
                break;
            }
            let t = (self.phase - idx as f64) as f32;
            let p0 = self.history[idx - 1];
            let p1 = self.history[idx];
            let p2 = self.history[idx + 1];
            let p3 = self.history[idx + 2];
            output.push(hermite4(p0[0], p1[0], p2[0], p3[0], t));
            output.push(hermite4(p0[1], p1[1], p2[1], p3[1], t));
            self.phase += step_ratio;
        }

        let keep_from = (self.phase.floor() as usize).saturating_sub(1);
        if keep_from > 0 {
            self.history.drain(0..keep_from);
            self.phase -= keep_from as f64;
        }
    }
}

/// Pure-Rust stereo WSOLA (Waveform Similarity Overlap-Add) time-stretcher.
/// Preserves pitch while modifying playback speed with a 40 ms Hann window, 20 ms hop,
/// and ±8 ms normalized cross-correlation search window.
struct StereoWsola {
    win_len: usize,
    hop: usize,
    search_delta: usize,
    hann: Vec<f32>,
    in_buf: Vec<[f32; 2]>,
    overlap: Vec<[f32; 2]>,
    ref_mono: Vec<f32>,
    nominal_in_pos: f64,
    initialized: bool,
}

impl StereoWsola {
    fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as usize;
        // 40 ms window (forced even for exact 50% Hann COLA symmetry).
        let win_len = ((sr * 40 / 1000).max(64) / 2) * 2;
        let hop = win_len / 2;
        let search_delta = (sr * 8 / 1000).max(16);

        let hann = (0..win_len)
            .map(|i| 0.5 * (1.0 - (2.0 * PI_F32 * i as f32 / win_len as f32).cos()))
            .collect();

        Self {
            win_len,
            hop,
            search_delta,
            hann,
            in_buf: Vec::with_capacity(win_len * 4),
            overlap: vec![[0.0, 0.0]; hop],
            ref_mono: vec![0.0; hop],
            nominal_in_pos: 0.0,
            initialized: false,
        }
    }

    fn reset(&mut self) {
        self.in_buf.clear();
        self.overlap.fill([0.0, 0.0]);
        self.ref_mono.fill(0.0);
        self.nominal_in_pos = 0.0;
        self.initialized = false;
    }

    fn process(&mut self, input: &[f32], speed: f32, output: &mut Vec<f32>) {
        if input.len() < 2 {
            return;
        }
        let clamped_speed = speed.clamp(0.25, 4.0) as f64;
        self.in_buf.reserve(input.len() / 2);
        for &[l, r] in input.as_chunks::<2>().0 {
            self.in_buf.push([sanitize_sample(l), sanitize_sample(r)]);
        }

        if !self.initialized {
            if self.in_buf.len() < self.win_len {
                return;
            }
            output.reserve(self.hop * 2);
            for &[l, r] in self.in_buf.iter().take(self.hop) {
                output.push(l);
                output.push(r);
            }
            for k in 0..self.hop {
                let w = self.hann[self.hop + k];
                let s = self.in_buf[self.hop + k];
                self.overlap[k] = [w * s[0], w * s[1]];
                self.ref_mono[k] = 0.5 * (s[0] + s[1]);
            }
            self.nominal_in_pos = (self.hop as f64) * clamped_speed;
            self.initialized = true;
        }

        loop {
            let target = self.nominal_in_pos.round() as isize;
            let min_cand = (target - self.search_delta as isize).max(0) as usize;
            let max_cand = (target + self.search_delta as isize).max(0) as usize;
            if self.in_buf.len() < max_cand + self.win_len {
                break;
            }

            let best_cand = self.find_best_candidate(
                min_cand,
                max_cand,
                target.clamp(min_cand as isize, max_cand as isize) as usize,
            );

            output.reserve(self.hop * 2);
            for k in 0..self.hop {
                let w = self.hann[k];
                let s = self.in_buf[best_cand + k];
                output.push(self.overlap[k][0] + w * s[0]);
                output.push(self.overlap[k][1] + w * s[1]);
            }

            for k in 0..self.hop {
                let w = self.hann[self.hop + k];
                let s = self.in_buf[best_cand + self.hop + k];
                self.overlap[k] = [w * s[0], w * s[1]];
                self.ref_mono[k] = 0.5 * (s[0] + s[1]);
            }

            self.nominal_in_pos += (self.hop as f64) * clamped_speed;

            let next_min =
                (self.nominal_in_pos.floor() as isize - self.search_delta as isize).max(0) as usize;
            if next_min > self.hop * 2 {
                let drop_n = next_min.min(self.in_buf.len());
                self.in_buf.drain(0..drop_n);
                self.nominal_in_pos -= drop_n as f64;
            }
        }
    }

    fn find_best_candidate(&self, min_cand: usize, max_cand: usize, fallback: usize) -> usize {
        let mut ref_energy = 0.0_f32;
        for &r in &self.ref_mono {
            ref_energy += r * r;
        }
        if ref_energy < 1e-10 {
            return fallback;
        }

        // Coarse search (stride 4 in lag and sample index) for low CPU overhead.
        let mut best_cand = fallback;
        let mut best_score = f32::NEG_INFINITY;
        let mut cand = min_cand;
        while cand <= max_cand {
            let score = self.ncc_score(cand, 4, ref_energy * 0.25);
            if score > best_score {
                best_score = score;
                best_cand = cand;
            }
            cand += 4;
        }

        // Fine search around the best coarse lag at full sample resolution.
        let fine_lo = best_cand.saturating_sub(4).max(min_cand);
        let fine_hi = (best_cand + 4).min(max_cand);
        let mut refined_cand = best_cand;
        let mut refined_score = f32::NEG_INFINITY;
        for c in fine_lo..=fine_hi {
            let score = self.ncc_score(c, 1, ref_energy);
            if score > refined_score {
                refined_score = score;
                refined_cand = c;
            }
        }

        refined_cand
    }

    #[inline]
    fn ncc_score(&self, cand: usize, step: usize, ref_energy_est: f32) -> f32 {
        let mut dot = 0.0_f32;
        let mut cand_energy = 0.0_f32;
        let mut k = 0;
        while k < self.hop {
            let s = self.in_buf[cand + k];
            let m = 0.5 * (s[0] + s[1]);
            let r = self.ref_mono[k];
            dot += m * r;
            cand_energy += m * m;
            k += step;
        }
        let denom = (ref_energy_est * cand_energy).sqrt();
        if denom < 1e-12 { 0.0 } else { dot / denom }
    }
}

/// Stereo Direct Form II Transposed biquad filter (double-precision state for clean 32 Hz response).
#[derive(Debug, Clone)]
struct StereoBiquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1_l: f64,
    z2_l: f64,
    z1_r: f64,
    z2_r: f64,
    active: bool,
}

impl StereoBiquad {
    fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1_l: 0.0,
            z2_l: 0.0,
            z1_r: 0.0,
            z2_r: 0.0,
            active: false,
        }
    }

    fn reset(&mut self) {
        self.z1_l = 0.0;
        self.z2_l = 0.0;
        self.z1_r = 0.0;
        self.z2_r = 0.0;
    }

    /// Configures Robert Bristow-Johnson (RBJ) peaking EQ coefficients.
    fn configure_peaking(&mut self, sample_rate: u32, freq_hz: f64, q: f64, gain_db: f64) {
        let clamped_db = gain_db.clamp(-30.0, 30.0);
        let fs = sample_rate.max(8_000) as f64;
        if clamped_db.abs() < 0.05 || freq_hz <= 0.0 || freq_hz >= fs * 0.48 {
            self.b0 = 1.0;
            self.b1 = 0.0;
            self.b2 = 0.0;
            self.a1 = 0.0;
            self.a2 = 0.0;
            self.active = false;
            return;
        }

        let a = 10.0_f64.powf(clamped_db / 40.0);
        let omega = 2.0 * PI_F64 * freq_hz / fs;
        let sin_w = omega.sin();
        let cos_w = omega.cos();
        let alpha = sin_w / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w;
        let a2 = 1.0 - alpha / a;

        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
        self.active = true;
    }

    #[inline]
    fn process_stereo(&mut self, left: f32, right: f32) -> (f32, f32) {
        if !self.active {
            return (left, right);
        }
        let xl = left as f64;
        let yl = self.b0 * xl + self.z1_l;
        self.z1_l = flush_denormal_f64(self.b1 * xl - self.a1 * yl + self.z2_l);
        self.z2_l = flush_denormal_f64(self.b2 * xl - self.a2 * yl);

        let xr = right as f64;
        let yr = self.b0 * xr + self.z1_r;
        self.z1_r = flush_denormal_f64(self.b1 * xr - self.a1 * yr + self.z2_r);
        self.z2_r = flush_denormal_f64(self.b2 * xr - self.a2 * yr);

        (yl as f32, yr as f32)
    }
}

/// The curve of a Web Audio `DynamicsCompressorNode`: as it is up to the threshold, then ever flatter, then
/// a straight line in decibels.
#[derive(Debug, Clone, Copy)]
struct Squeeze {
    /// How fast the knee bends.
    bend: f32,
    makeup: f32,
}

impl Squeeze {
    const THRESHOLD: f32 = -30.0;
    const KNEE: f32 = 24.0;
    const SLOPE: f32 = 1.0 / 5.0;

    fn new() -> Self {
        let end = Self::level(Self::THRESHOLD + Self::KNEE);
        // How steep the knee is where it ends, which is to be as steep as the line that follows
        let slope = |bend: f32| {
            let db = |level: f32| 20.0 * level.log10();
            let near = end * 1.001;
            (db(Self::knee(near, bend)) - db(Self::knee(end, bend))) / (db(near) - db(end))
        };
        let (mut least, mut most) = (0.1_f32, 10_000.0_f32);
        let mut bend = 5.0;
        for _ in 0..30 {
            if slope(bend) < Self::SLOPE {
                most = bend;
            } else {
                least = bend;
            }
            bend = (least * most).sqrt();
        }
        let mut squeeze = Self { bend, makeup: 1.0 };
        squeeze.makeup = squeeze.squeezed(1.0).recip().powf(0.6);
        squeeze
    }

    fn level(db: f32) -> f32 {
        10.0_f32.powf(db / 20.0)
    }

    fn knee(level: f32, bend: f32) -> f32 {
        let start = Self::level(Self::THRESHOLD);
        if level < start {
            level
        } else {
            start + (1.0 - (-bend * (level - start)).exp()) / bend
        }
    }

    fn squeezed(self, level: f32) -> f32 {
        let end = Self::level(Self::THRESHOLD + Self::KNEE);
        if level < end {
            Self::knee(level, self.bend)
        } else {
            Self::knee(end, self.bend) * (level / end).powf(Self::SLOPE)
        }
    }

    /// By how much a sound of this level is turned down.
    fn gain(self, level: f32) -> f32 {
        if level <= 1e-6 {
            1.0
        } else {
            self.squeezed(level) / level
        }
    }
}

/// Evens out the volume, and keeps everything under -0.5 dBFS.
struct DynamicsStage {
    squeeze: Squeeze,
    squeeze_gain: f32,
    squeeze_attack: f32,
    squeeze_release: f32,
    lim_gain: f32,
    lim_attack: f32,
    lim_release: f32,
}

impl DynamicsStage {
    fn new(sample_rate: u32) -> Self {
        let mut stage = Self {
            squeeze: Squeeze::new(),
            squeeze_gain: 1.0,
            squeeze_attack: 0.0,
            squeeze_release: 0.0,
            lim_gain: 1.0,
            lim_attack: 0.0,
            lim_release: 0.0,
        };
        stage.set_sample_rate(sample_rate);
        stage
    }

    fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8_000) as f32;
        self.squeeze_attack = 1.0 - (-1.0 / (0.008 * sr)).exp();
        self.squeeze_release = 1.0 - (-1.0 / (0.300 * sr)).exp();
        self.lim_attack = 1.0 - (-1.0 / (0.0005 * sr)).exp();
        self.lim_release = 1.0 - (-1.0 / (0.060 * sr)).exp();
    }

    fn reset(&mut self) {
        self.squeeze_gain = 1.0;
        self.lim_gain = 1.0;
    }

    /// `room` is how much quieter it is to be before it is limited.
    #[inline]
    fn process_stereo(
        &mut self,
        mut left: f32,
        mut right: f32,
        even_loudness: bool,
        room: f32,
    ) -> (f32, f32) {
        if even_loudness {
            let wanted = self.squeeze.gain(left.abs().max(right.abs()));
            let speed = if wanted < self.squeeze_gain {
                self.squeeze_attack
            } else {
                self.squeeze_release
            };
            self.squeeze_gain += speed * (wanted - self.squeeze_gain);
            let gain = self.squeeze_gain * self.squeeze.makeup;
            left *= gain;
            right *= gain;
        }
        left *= room;
        right *= room;

        // Fast stereo peak-limiting envelope targeting LIMITER_CEILING (-0.5 dBFS).
        let peak = left.abs().max(right.abs());
        let desired_gain = if peak > LIMITER_CEILING {
            LIMITER_CEILING / peak
        } else {
            1.0
        };
        let lim_coeff = if desired_gain < self.lim_gain {
            self.lim_attack
        } else {
            self.lim_release
        };
        self.lim_gain += lim_coeff * (desired_gain - self.lim_gain);

        left = soft_clip(left * self.lim_gain);
        right = soft_clip(right * self.lim_gain);
        (left, right)
    }
}

/// C1-continuous soft saturation mapping values above `LIMITER_KNEE` strictly under `LIMITER_CEILING`.
#[inline]
fn soft_clip(x: f32) -> f32 {
    const HEADROOM: f32 = LIMITER_CEILING - LIMITER_KNEE;
    let a = x.abs();
    if a <= LIMITER_KNEE {
        x
    } else {
        let excess = (a - LIMITER_KNEE) / HEADROOM;
        x.signum() * (LIMITER_KNEE + HEADROOM * excess.tanh())
    }
}

/// 4096-point Hann-windowed FFT spectrum analyzer and silence-guarded kick detector.
struct SpectrumAnalyzer {
    sample_rate: u32,
    fft: Arc<dyn Fft<f32>>,
    hann: Vec<f32>,
    ring: Vec<f32>,
    write_pos: usize,
    filled: usize,
    fft_buf: Vec<Complex<f32>>,
    fft_scratch: Vec<Complex<f32>>,
    band_bins: [(usize, usize); LEVEL_BANDS],
    kick_bin_lo: usize,
    kick_bin_hi: usize,
    smooth_bands: [f32; LEVEL_BANDS],
    smooth_rms: f32,
    smooth_kick: f32,
    bass_baseline: f32,
    active_frames: u32,
    silent_frames: u32,
}

impl SpectrumAnalyzer {
    fn new(sample_rate: u32) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(SPECTRUM_FFT_SIZE);
        let scratch_len = fft.get_inplace_scratch_len();
        let hann = (0..SPECTRUM_FFT_SIZE)
            .map(|i| 0.5 * (1.0 - (2.0 * PI_F32 * i as f32 / SPECTRUM_FFT_SIZE as f32).cos()))
            .collect();

        let mut analyzer = Self {
            sample_rate: sample_rate.max(8_000),
            fft,
            hann,
            ring: vec![0.0; SPECTRUM_FFT_SIZE],
            write_pos: 0,
            filled: 0,
            fft_buf: vec![Complex::new(0.0, 0.0); SPECTRUM_FFT_SIZE],
            fft_scratch: vec![Complex::new(0.0, 0.0); scratch_len],
            band_bins: [(1, 1); LEVEL_BANDS],
            kick_bin_lo: 1,
            kick_bin_hi: 2,
            smooth_bands: [0.0; LEVEL_BANDS],
            smooth_rms: 0.0,
            smooth_kick: 0.0,
            bass_baseline: 0.08,
            active_frames: 0,
            silent_frames: KICK_WARMUP_FRAMES,
        };
        analyzer.recompute_bin_map();
        analyzer
    }

    fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8_000);
        if self.sample_rate != sr {
            self.sample_rate = sr;
            self.recompute_bin_map();
        }
    }

    fn recompute_bin_map(&mut self) {
        let sr = self.sample_rate as f32;
        let bin_hz = sr / SPECTRUM_FFT_SIZE as f32;
        let max_bin = SPECTRUM_FFT_SIZE / 2 - 1;
        let f_max = SPECTRUM_MAX_HZ.min(sr * 0.48);

        for (i, slot) in self.band_bins.iter_mut().enumerate() {
            let t0 = i as f32 / LEVEL_BANDS as f32;
            let t1 = (i + 1) as f32 / LEVEL_BANDS as f32;
            let f0 = SPECTRUM_MIN_HZ * (f_max / SPECTRUM_MIN_HZ).powf(t0);
            let f1 = SPECTRUM_MIN_HZ * (f_max / SPECTRUM_MIN_HZ).powf(t1);
            let lo = ((f0 / bin_hz).floor() as usize).clamp(1, max_bin);
            let hi = ((f1 / bin_hz).ceil() as usize).clamp(lo, max_bin);
            *slot = (lo, hi);
        }

        // Sub-bass / kick drum fundamental band: 40 Hz .. 130 Hz.
        self.kick_bin_lo = ((40.0 / bin_hz).floor() as usize).clamp(1, max_bin);
        self.kick_bin_hi = ((130.0 / bin_hz).ceil() as usize).clamp(self.kick_bin_lo, max_bin);
    }

    fn reset(&mut self) {
        self.ring.fill(0.0);
        self.write_pos = 0;
        self.filled = 0;
        self.smooth_bands = [0.0; LEVEL_BANDS];
        self.smooth_rms = 0.0;
        self.smooth_kick = 0.0;
        self.bass_baseline = 0.08;
        self.active_frames = 0;
        self.silent_frames = KICK_WARMUP_FRAMES;
    }

    #[inline]
    fn push_mono(&mut self, sample: f32) {
        self.ring[self.write_pos] = sample;
        self.write_pos = (self.write_pos + 1) & (SPECTRUM_FFT_SIZE - 1);
        if self.filled < SPECTRUM_FFT_SIZE {
            self.filled += 1;
        }
    }

    fn compute(&mut self) -> SpectrumFrame {
        if self.filled == 0 {
            return SpectrumFrame::default();
        }

        // Copy chronological ring samples into FFT buffer with Hann window and compute raw RMS.
        let mut sum_sq = 0.0_f32;
        let rms_window = 1024usize.min(SPECTRUM_FFT_SIZE);
        let rms_start = SPECTRUM_FFT_SIZE - rms_window;

        for i in 0..SPECTRUM_FFT_SIZE {
            let idx = (self.write_pos + i) & (SPECTRUM_FFT_SIZE - 1);
            let sample = self.ring[idx];
            if i >= rms_start {
                sum_sq += sample * sample;
            }
            self.fft_buf[i] = Complex::new(sample * self.hann[i], 0.0);
        }

        let raw_rms = (sum_sq / rms_window as f32).sqrt().clamp(0.0, 1.0);
        let rms_alpha = if raw_rms > self.smooth_rms {
            0.55
        } else {
            0.25
        };
        self.smooth_rms += rms_alpha * (raw_rms - self.smooth_rms);

        self.fft
            .process_with_scratch(&mut self.fft_buf, &mut self.fft_scratch);

        // Full-scale sine windowed by Hann has positive-frequency bin magnitude N / 4.
        let mag_scale = 1.0 / (SPECTRUM_FFT_SIZE as f32 * 0.25);

        for band in 0..LEVEL_BANDS {
            let (lo, hi) = self.band_bins[band];
            let mut peak = 0.0_f32;
            let mut energy = 0.0_f32;
            let count = (hi - lo + 1) as f32;
            for &c in &self.fft_buf[lo..=hi] {
                let mag = (c.re * c.re + c.im * c.im).sqrt() * mag_scale;
                if mag > peak {
                    peak = mag;
                }
                energy += mag * mag;
            }
            let rms_mag = (energy / count).sqrt();
            let combined = 0.65 * peak + 0.35 * rms_mag;
            let db = 20.0 * combined.max(1e-7).log10();
            let norm = ((db + 66.0) / 66.0).clamp(0.0, 1.0);

            let prev = self.smooth_bands[band];
            let alpha = if norm > prev { 0.65 } else { 0.22 };
            self.smooth_bands[band] = (prev + alpha * (norm - prev)).clamp(0.0, 1.0);
        }

        // Sub-bass energy for kick onset detector.
        let mut bass_peak = 0.0_f32;
        let mut bass_sq = 0.0_f32;
        let bass_count = (self.kick_bin_hi - self.kick_bin_lo + 1) as f32;
        for &c in &self.fft_buf[self.kick_bin_lo..=self.kick_bin_hi] {
            let mag = (c.re * c.re + c.im * c.im).sqrt() * mag_scale;
            if mag > bass_peak {
                bass_peak = mag;
            }
            bass_sq += mag * mag;
        }
        let bass_energy = 0.6 * bass_peak + 0.4 * (bass_sq / bass_count).sqrt();

        // Initial-silence & quiet fade-in guard:
        // Never allow track start silence or low-level fade-ins to flare kick.
        if raw_rms < KICK_RMS_SILENCE_FLOOR || bass_energy < KICK_BASS_MIN_AMP {
            self.silent_frames = self.silent_frames.saturating_add(1);
            self.active_frames = 0;
            // Keep baseline floored above silence so resume cannot divide by ~0.
            self.bass_baseline = (self.bass_baseline * 0.92).max(0.08);
            self.smooth_kick *= 0.70;
            if self.smooth_kick < 0.005 {
                self.smooth_kick = 0.0;
            }
        } else if self.active_frames < KICK_WARMUP_FRAMES {
            // Warmup period right after track start or silence: adapt baseline without firing.
            self.active_frames += 1;
            self.silent_frames = 0;
            self.bass_baseline = self.bass_baseline.max(bass_energy);
            self.smooth_kick *= 0.75;
            if self.smooth_kick < 0.005 {
                self.smooth_kick = 0.0;
            }
        } else {
            self.silent_frames = 0;
            let threshold = (self.bass_baseline * 1.18).max(KICK_BASS_MIN_AMP);
            let onset = if bass_energy > threshold {
                let ratio = (bass_energy - threshold) / self.bass_baseline.max(0.12);
                (1.0 - (-ratio * 1.6).exp()).clamp(0.0, 1.0)
            } else {
                0.0
            };

            // Slow asymmetric baseline tracker so real hits stand out over steady bass.
            let base_alpha = if bass_energy > self.bass_baseline {
                0.10
            } else {
                0.05
            };
            self.bass_baseline =
                (self.bass_baseline + base_alpha * (bass_energy - self.bass_baseline)).max(0.08);

            let decayed = self.smooth_kick * 0.76;
            self.smooth_kick = decayed.max(onset).clamp(0.0, 1.0);
        }

        SpectrumFrame {
            bands: self.smooth_bands,
            kick: self.smooth_kick,
            rms: self.smooth_rms.clamp(0.0, 1.0),
        }
    }
}

/// Complete real-time stereo audio DSP pipeline:
/// 1. Speed & Pitch (bypass / Hermite varispeed / WSOLA pitch-preserving time-stretch)
/// 2. 10-band RBJ Peaking Equalizer
/// 3. Soft-Knee Dynamics Compressor (`even_loudness`) + -0.5 dBFS Safety Soft-Limiter
/// 4. Pre-Volume 4096-point Hann FFT Spectrum & Silence-Guarded Kick Detector
/// 5. Smooth Click-Free Volume & Mute Gain Stage (linear or cubic `ratio_volume`)
pub struct AudioDsp {
    sample_rate: u32,
    sound: SoundSettings,
    volume: f32,
    muted: bool,
    current_gain: f32,
    /// See `wanted_room`.
    room: f32,
    gain_ramp_step: f32,
    eq_active: bool,
    eq_bands: [StereoBiquad; 10],
    dynamics: DynamicsStage,
    varispeed: StereoHermiteResampler,
    wsola: StereoWsola,
    spectrum: SpectrumAnalyzer,
    spectrum_enabled: bool,
    scratch: Vec<f32>,
}

impl AudioDsp {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000);
        let gain_ramp_step = 1.0 / (VOLUME_RAMP_SECS * sr as f32).max(1.0);
        let mut dsp = Self {
            sample_rate: sr,
            sound: SoundSettings::default(),
            volume: 1.0,
            muted: false,
            current_gain: 1.0,
            room: 1.0,
            gain_ramp_step,
            eq_active: false,
            eq_bands: std::array::from_fn(|_| StereoBiquad::identity()),
            dynamics: DynamicsStage::new(sr),
            varispeed: StereoHermiteResampler::new(),
            wsola: StereoWsola::new(sr),
            spectrum: SpectrumAnalyzer::new(sr),
            spectrum_enabled: false,
            scratch: Vec::with_capacity(4096),
        };
        dsp.update_eq_coefficients();
        dsp
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn sound(&self) -> &SoundSettings {
        &self.sound
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8_000);
        if self.sample_rate == sr {
            return;
        }
        self.sample_rate = sr;
        self.gain_ramp_step = 1.0 / (VOLUME_RAMP_SECS * sr as f32).max(1.0);
        self.dynamics.set_sample_rate(sr);
        self.wsola = StereoWsola::new(sr);
        self.spectrum.set_sample_rate(sr);
        self.update_eq_coefficients();
    }

    pub fn set_sound(&mut self, settings: SoundSettings) {
        let prev_speed = self.sound.speed;
        let prev_keep_pitch = self.sound.keep_pitch;
        self.sound = settings;
        self.sound.speed = self.sound.speed.clamp(0.25, 4.0);
        self.update_eq_coefficients();

        let speed_mode_changed = ((prev_speed - 1.0).abs() > 0.005)
            != ((self.sound.speed - 1.0).abs() > 0.005)
            || prev_keep_pitch != self.sound.keep_pitch;
        if speed_mode_changed {
            self.varispeed.reset();
            self.wsola.reset();
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    pub fn set_spectrum_enabled(&mut self, enabled: bool) {
        if self.spectrum_enabled != enabled {
            self.spectrum_enabled = enabled;
            self.spectrum.reset();
        }
    }

    pub fn spectrum_enabled(&self) -> bool {
        self.spectrum_enabled
    }

    /// Resets all stateful delay lines, time-stretchers, envelopes, and FFT history (call on load/seek).
    pub fn reset(&mut self) {
        for band in &mut self.eq_bands {
            band.reset();
        }
        self.dynamics.reset();
        self.varispeed.reset();
        self.wsola.reset();
        self.spectrum.reset();
        // Snap gain cleanly to target on load/seek while avoiding harsh jump on mute toggle.
        self.current_gain = self.target_gain();
        self.room = self.wanted_room();
    }

    #[inline]
    fn target_gain(&self) -> f32 {
        effective_volume_gain(self.volume, self.muted, self.sound.ratio_volume)
    }

    /// Only as much quieter as it takes for the loudest boost not to clip. What is evened out comes out
    /// equally loud for every track.
    fn wanted_room(&self) -> f32 {
        if self.sound.even_loudness {
            return 0.7;
        }
        if !self.eq_active {
            return 1.0;
        }
        let gains = self.sound.gains.iter().copied();
        let most = gains.filter(|gain| gain.is_finite()).fold(0.0, f32::max);
        10.0_f32.powf(-most.min(12.0) / 20.0)
    }

    fn update_eq_coefficients(&mut self) {
        if !self.sound.equaliser {
            self.eq_active = false;
            for band in &mut self.eq_bands {
                band.configure_peaking(self.sample_rate, 1000.0, FILTER_WIDTH, 0.0);
            }
            return;
        }

        let mut any_active = false;
        let filters = filters_for(&self.sound.gains, f64::from(self.sample_rate));
        for (idx, (&freq, gain)) in EQ_FREQUENCIES.iter().zip(filters).enumerate() {
            self.eq_bands[idx].configure_peaking(
                self.sample_rate,
                f64::from(freq),
                FILTER_WIDTH,
                gain,
            );
            if self.eq_bands[idx].active {
                any_active = true;
            }
        }
        self.eq_active = any_active;
    }

    /// Processes stereo interleaved `f32` frames at `self.sample_rate`, appending processed stereo
    /// interleaved `f32` frames to `output`.
    pub fn process(&mut self, input_interleaved: &[f32], output: &mut Vec<f32>) {
        if input_interleaved.len() < 2 {
            return;
        }

        // Stage 1: Speed & Pitch.
        self.scratch.clear();
        let speed = self.sound.speed;
        if (speed - 1.0).abs() <= 0.005 {
            self.scratch.extend_from_slice(input_interleaved);
        } else if self.sound.keep_pitch {
            self.wsola
                .process(input_interleaved, speed, &mut self.scratch);
        } else {
            self.varispeed
                .process(input_interleaved, speed as f64, &mut self.scratch);
        }

        if self.scratch.len() < 2 {
            return;
        }

        let target_gain = self.target_gain();
        let wanted_room = self.wanted_room();
        let ramp_step = self.gain_ramp_step;
        let even_loudness = self.sound.even_loudness;
        let eq_active = self.eq_active;
        let spectrum_enabled = self.spectrum_enabled;

        output.reserve(self.scratch.len());

        for &[raw_l, raw_r] in self.scratch.as_chunks::<2>().0 {
            let mut l = sanitize_sample(raw_l);
            let mut r = sanitize_sample(raw_r);

            // Stage 2: 10-band RBJ Peaking EQ (bypassed cleanly when disabled or flat).
            if eq_active {
                for band in &mut self.eq_bands {
                    if band.active {
                        (l, r) = band.process_stereo(l, r);
                    }
                }
            }

            // Stage 3: Soft-knee dynamics compressor (`even_loudness`) + -0.5 dBFS safety limiter.
            self.room += (wanted_room - self.room).clamp(-ramp_step, ramp_step);
            (l, r) = self.dynamics.process_stereo(l, r, even_loudness, self.room);

            // Stage 4: Pre-volume FFT capture so visualizer responds even at low volume.
            if spectrum_enabled {
                self.spectrum.push_mono(0.5 * (l + r));
            }

            // Stage 5: Post-compressor / post-FFT smooth volume & mute stage.
            let diff = target_gain - self.current_gain;
            if diff.abs() <= ramp_step {
                self.current_gain = target_gain;
            } else {
                self.current_gain += diff.signum() * ramp_step;
            }

            output.push(l * self.current_gain);
            output.push(r * self.current_gain);
        }
    }

    /// Runs the 4096-point Hann-windowed FFT and kick detector on the latest pre-volume audio.
    pub fn compute_spectrum(&mut self) -> SpectrumFrame {
        if !self.spectrum_enabled {
            return SpectrumFrame::default();
        }
        self.spectrum.compute()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generate_stereo_sine(freq_hz: f32, sample_rate: u32, frames: usize, amp: f32) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * 2);
        for n in 0..frames {
            let s = amp * (2.0 * PI_F32 * freq_hz * n as f32 / sample_rate as f32).sin();
            out.push(s);
            out.push(s);
        }
        out
    }

    fn rms_of_interleaved(samples: &[f32]) -> f32 {
        if samples.is_empty() {
            return 0.0;
        }
        let sum_sq: f32 = samples.iter().map(|s| s * s).sum();
        (sum_sq / samples.len() as f32).sqrt()
    }

    #[test]
    fn eq_32hz_boost_increases_low_freq_vs_high_freq() {
        let sr = 48_000;
        let frames = 24_000; // 0.5 s so 32 Hz filter settles completely
        let low_in = generate_stereo_sine(32.0, sr, frames, 0.15);
        let high_in = generate_stereo_sine(8_000.0, sr, frames, 0.15);

        let mut gains = [0.0; 10];
        gains[0] = 10.0; // +10 dB at 32 Hz
        let sound = SoundSettings {
            equaliser: true,
            gains,
            ..Default::default()
        };

        let mut dsp_low = AudioDsp::new(sr);
        dsp_low.set_sound(sound.clone());
        let mut low_out = Vec::new();
        dsp_low.process(&low_in, &mut low_out);

        let mut dsp_high = AudioDsp::new(sr);
        dsp_high.set_sound(sound);
        let mut high_out = Vec::new();
        dsp_high.process(&high_in, &mut high_out);

        // Measure steady-state second half.
        let half = low_out.len() / 2;
        let low_rms = rms_of_interleaved(&low_out[half..]);
        let high_rms = rms_of_interleaved(&high_out[half..]);
        let input_rms = rms_of_interleaved(&low_in[half..]);

        // What is lifted is as loud as it was, and the rest makes room for it
        assert!(
            (low_rms / input_rms - 1.0).abs() < 0.12,
            "low_rms={low_rms}, input_rms={input_rms}"
        );
        assert!(low_rms > high_rms * 2.6, "{low_rms} over {high_rms}");
    }

    #[test]
    fn compressor_and_limiter_prevent_hard_clipping_on_boosted_signal() {
        let sr = 48_000;
        let input = generate_stereo_sine(1_000.0, sr, 12_000, 0.9);

        let sound = SoundSettings {
            equaliser: true,
            even_loudness: true,
            gains: [12.0; 10], // Extreme +12 dB boost across all bands
            ..Default::default()
        };

        let mut dsp = AudioDsp::new(sr);
        dsp.set_sound(sound);

        let mut out = Vec::new();
        dsp.process(&input, &mut out);

        let peak = out.iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
        assert!(
            peak <= 1.0 && peak > 0.5,
            "expected limited non-zero peak <= 1.0, got {peak}"
        );
        assert!(out.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn evening_out_brings_loud_and_quiet_together() {
        let sr = 48_000;
        let loudness = |amp: f32| {
            let mut dsp = AudioDsp::new(sr);
            dsp.set_sound(SoundSettings {
                even_loudness: true,
                ..Default::default()
            });
            let mut out = Vec::new();
            dsp.process(&generate_stereo_sine(1_000.0, sr, 48_000, amp), &mut out);
            rms_of_interleaved(&out[out.len() / 2..])
        };
        let (quiet, loud) = (loudness(0.05), loudness(0.8));
        // 24 dB apart before
        let apart = 20.0 * (loud / quiet).log10();
        assert!((3.0..16.0).contains(&apart), "{apart} dB apart");
        assert!(quiet > 0.05 * 0.707, "the quiet one is lifted: {quiet}");
    }

    #[test]
    fn spectrum_detects_1000hz_peak_and_kick_initial_silence_guard_holds() {
        let sr = 48_000;
        let mut dsp = AudioDsp::new(sr);
        dsp.set_spectrum_enabled(true);
        // Set very low volume to also verify spectrum runs PRE-volume!
        dsp.set_volume(0.05);

        // 1. Track start silence -> kick MUST remain 0.0.
        let silence = vec![0.0_f32; 4096 * 2];
        let mut scratch_out = Vec::new();
        for _ in 0..6 {
            scratch_out.clear();
            dsp.process(&silence, &mut scratch_out);
            let frame = dsp.compute_spectrum();
            assert_eq!(frame.kick, 0.0, "silence must never trigger kick");
            assert_eq!(frame.rms, 0.0);
        }

        // 2. Quiet fade-in (0.0 -> 0.04 over 10 blocks) -> initial-silence guard keeps kick == 0.0.
        for step in 1..=10 {
            let amp = 0.004 * step as f32;
            let quiet = generate_stereo_sine(60.0, sr, 1024, amp);
            scratch_out.clear();
            dsp.process(&quiet, &mut scratch_out);
            let frame = dsp.compute_spectrum();
            assert_eq!(
                frame.kick, 0.0,
                "quiet fade-in step {step} must not flare kick (got {})",
                frame.kick
            );
        }

        // 3. 1000 Hz sine wave -> expected log band peaks strongly even at 5% listening volume.
        dsp.reset();
        let sine_1k = generate_stereo_sine(1_000.0, sr, 8192, 0.7);
        scratch_out.clear();
        dsp.process(&sine_1k, &mut scratch_out);
        let frame = dsp.compute_spectrum();

        let expected_band = frequency_to_band_index(1_000.0);
        let (peak_band, peak_val) = frame
            .bands
            .iter()
            .copied()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();

        assert!(
            peak_band.abs_diff(expected_band) <= 1,
            "expected 1000 Hz peak near band {expected_band}, got band {peak_band} (val={peak_val})"
        );
        assert!(
            peak_val > 0.5,
            "expected strong pre-volume spectrum peak despite 5% volume, got {peak_val}"
        );
        // Distant band must be much quieter.
        assert!(frame.bands[5] < peak_val * 0.25);
    }

    #[test]
    fn ratio_volume_uses_cubic_curve_vs_linear() {
        assert!((effective_volume_gain(0.5, false, false) - 0.5).abs() < 1e-6);
        assert!((effective_volume_gain(0.5, false, true) - 0.125).abs() < 1e-6);
        assert_eq!(effective_volume_gain(0.8, true, true), 0.0);

        let sr = 48_000;
        let input = generate_stereo_sine(440.0, sr, 4096, 0.5);

        let mut dsp_lin = AudioDsp::new(sr);
        dsp_lin.set_volume(0.5);
        dsp_lin.reset();
        let mut out_lin = Vec::new();
        dsp_lin.process(&input, &mut out_lin);

        let mut dsp_cub = AudioDsp::new(sr);
        let sound = SoundSettings {
            ratio_volume: true,
            ..Default::default()
        };
        dsp_cub.set_sound(sound);
        dsp_cub.set_volume(0.5);
        dsp_cub.reset();
        let mut out_cub = Vec::new();
        dsp_cub.process(&input, &mut out_cub);

        let rms_lin = rms_of_interleaved(&out_lin);
        let rms_cub = rms_of_interleaved(&out_cub);
        // At vol=0.5, linear is 0.5 and cubic is 0.125 -> exact 4x ratio.
        let ratio = rms_lin / rms_cub;
        assert!(
            (ratio - 4.0).abs() < 0.05,
            "expected 4:1 linear-to-cubic RMS ratio at 0.5 volume, got {ratio}"
        );
    }

    #[test]
    fn wsola_keep_pitch_outputs_expected_length_ratio_without_nans() {
        let sr = 48_000;
        let frames = sr as usize * 2; // 2 seconds
        let input = generate_stereo_sine(440.0, sr, frames, 0.5);

        for speed in [1.5_f32, 0.75_f32] {
            let mut dsp = AudioDsp::new(sr);
            let sound = SoundSettings {
                speed,
                keep_pitch: true,
                ..Default::default()
            };
            dsp.set_sound(sound);

            let mut out = Vec::new();
            // Feed in realistic 2048-frame chunks.
            for chunk in input.chunks(2048 * 2) {
                dsp.process(chunk, &mut out);
            }

            assert!(
                out.iter().all(|s| s.is_finite()),
                "WSOLA emitted NaN/Inf at speed={speed}"
            );
            let out_frames = out.len() / 2;
            let expected_frames = frames as f32 / speed;
            let ratio = out_frames as f32 / expected_frames;
            assert!(
                (ratio - 1.0).abs() < 0.08,
                "WSOLA length ratio mismatch at speed={speed}: out_frames={out_frames}, expected~={expected_frames}, ratio={ratio}"
            );
        }
    }

    #[test]
    fn kick_detector_fires_on_strong_bass_hit_after_warmup() {
        let sr = 48_000;
        let mut dsp = AudioDsp::new(sr);
        dsp.set_spectrum_enabled(true);
        let mut out = Vec::new();

        // Warm up with steady low-level mid-frequency bed + modest bass.
        let bed = generate_stereo_sine(60.0, sr, 2048, 0.12);
        for _ in 0..12 {
            out.clear();
            dsp.process(&bed, &mut out);
            let _ = dsp.compute_spectrum();
        }

        // Now hit a strong 65 Hz kick drum transient.
        let kick_hit = generate_stereo_sine(65.0, sr, 4096, 0.85);
        out.clear();
        dsp.process(&kick_hit, &mut out);
        let frame = dsp.compute_spectrum();
        assert!(
            frame.kick > 0.35,
            "expected strong kick response after warmup, got {}",
            frame.kick
        );
    }

    #[test]
    fn mute_ramps_smoothly_without_hard_step() {
        let sr = 48_000;
        let mut dsp = AudioDsp::new(sr);
        dsp.set_volume(1.0);
        dsp.reset();

        // Constant DC-like level (0.5) before toggling mute.
        let block = vec![0.5_f32; 480 * 2]; // 10 ms at 48 kHz
        dsp.set_muted(true);
        let mut out = Vec::new();
        dsp.process(&block, &mut out);

        // First sample should still be close to 0.5 (smooth 5ms ramp), and last sample should be 0.0.
        assert!(
            out[0] > 0.45,
            "mute should ramp smoothly instead of clicking to 0 immediately"
        );
        assert_eq!(
            *out.last().unwrap(),
            0.0,
            "mute ramp should finish at 0.0 within 10 ms"
        );
    }
}

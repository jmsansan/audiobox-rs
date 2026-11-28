//! Monophonic pitch tracks, by the YIN method.
use super::measurements::reserve;
use crate::{Audio, Error, Limits, Result};
use std::f64::consts::PI;
use std::ops::Range;

/// The most analysis frames one [`Audio::pitch_track`] measures.
pub const MAX_PITCH_FRAMES: usize = 1 << 20;
/// The longest period, in frames, a pitch track looks for: `min_hz` is at least
/// `sample_rate / MAX_PITCH_LAG`.
pub const MAX_PITCH_LAG: usize = 8192;
/// The shortest period, in frames, a pitch track looks for: `max_hz` is at most
/// `sample_rate / MIN_PITCH_LAG`. Shorter periods are too few samples to refine
/// a pitch within cents.
pub const MIN_PITCH_LAG: usize = 8;
/// The shortest integration window, in frames.
const MIN_PITCH_WINDOW: usize = 96;
/// Periods shorter than this, in frames, are refined by evaluating the
/// difference between samples; longer ones by a parabola.
const EXACT_LAG: f64 = 48.0;
/// The work, per frame, of the exact searches in the units of
/// [`MAX_PITCH_WORK`]: up to [`MAX_EXACT`] in YIN's order and four more (the
/// deepest dip, placed whether one passed or not, the deepest at a whole number
/// of chosen periods, then the two alternatives), each 10 evaluations of at
/// most 384 terms of 32 taps, within 16 × 2^16.
const EXACT_WORK: u64 = 16 << 16;
/// The work per frame of the window of the rest: the correlation table's lags
/// beyond the transforms' (2 × `CONTEXT`), up to twenty exact depths over the
/// window (20 × 32) and the refinement of the dips from the table, at most one
/// every two lags, a few hundred operations each; rounded up.
const WINDOW_WORK: u64 = 950;
/// The most exact searches of a short period in one frame, within `EXACT_WORK`.
const MAX_EXACT: usize = 4;
/// The most periods a repeat is matched to a whole number of, within 3 %.
const MAX_REPEATS: f64 = 32.0;
/// How far above the threshold a short dip's table depth may be and still have
/// its exact depth decide.
const EXACT_MARGIN: f64 = 0.03;
/// How far above the threshold a longer dip's parabola may put it and still be
/// refined from the table.
const REFINE_MARGIN: f64 = 0.3;
/// Half the taps of the interpolating sinc.
const HALF: usize = 16;
/// Samples of the input read before and after each frame, for interpolating
/// near its ends.
const CONTEXT: usize = HALF + 1;
/// The widest median smoothing, in frames.
pub const MAX_PITCH_MEDIAN: usize = 15;
/// The most work one [`Audio::pitch_track`] is allowed, as an estimate: analysis
/// frames × (L × (log₂ L + 1) + 16 × 2^16 + 950 × W), with L the transform size, the
/// power of two at or above [`PitchTrack::span_frames`], W the integration
/// window, 16 × 2^16 for eight exact searches and 950 × W for the
/// correlation table, the exact depths and the refinement of dips. Every frame
/// counts, silent or not.
pub const MAX_PITCH_WORK: u64 = 1 << 37;

/// How [`Audio::pitch_track`] looks for a pitch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PitchOptions {
    /// The lowest pitch looked for, in Hz, above 0 and at least
    /// `sample_rate / MAX_PITCH_LAG`. It sets the frame's length: two periods of it
    /// and a few samples.
    pub min_hz: f64,
    /// The highest pitch looked for, in Hz, above `min_hz` and at most
    /// `sample_rate / MIN_PITCH_LAG` (6 kHz at 48 kHz).
    pub max_hz: f64,
    /// Frames between the starts of analysis frames, at least 1.
    pub hop: usize,
    /// How aperiodic a frame may be and still be voiced, from 0 to 1, exclusive:
    /// YIN's absolute threshold on the normalized difference. Lower is stricter.
    pub threshold: f64,
    /// A frame whose RMS is at or below this level, in dBFS (finite), is silent.
    pub silence_db: f64,
    /// One channel by index, or `None` for the mean of all channels.
    pub channel: Option<usize>,
    /// Median smoothing of voiced pitches over this many frames: odd, from 1 (none)
    /// to [`MAX_PITCH_MEDIAN`].
    pub median: usize,
}

impl PitchOptions {
    /// Pitches from `min_hz` to `max_hz`, a frame every `hop` frames, threshold
    /// 0.15, silent at or below −60 dBFS, all channels and no smoothing.
    pub fn new(min_hz: f64, max_hz: f64, hop: usize) -> Self {
        Self {
            min_hz,
            max_hz,
            hop,
            threshold: 0.15,
            silence_db: -60.0,
            channel: None,
            median: 1,
        }
    }
}

/// What a frame of a pitch track holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PitchState {
    /// Periodic enough to have a pitch.
    Voiced,
    /// Sound without a clear period, such as noise, a chord or a transition.
    Unvoiced,
    /// At or below the silence level.
    Silent,
}

/// A period that a frame's sound repeats at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PitchCandidate {
    pub frequency_hz: f64,
    /// 1 minus YIN's normalized difference at the period, from 0 to 1: 1 for a
    /// sound that repeats exactly.
    pub confidence: f64,
}

/// One analysis frame of a pitch track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PitchFrame {
    /// The input frame where the analysis frame starts; it reads
    /// [`PitchTrack::span_frames`] frames from there.
    pub start_frame: usize,
    pub state: PitchState,
    /// The pitch of a voiced frame; `None` otherwise, never a guess.
    pub frequency_hz: Option<f64>,
    /// The confidence of the pitch for a voiced frame, of the deepest dip in the
    /// range for an unvoiced one (0 without one); 0 when silent.
    pub confidence: f64,
    /// The other octave of a voiced frame: the deeper of the two dips, each the
    /// deepest by the table in the range within a semitone of half or twice the
    /// pitch's period, located and measured exactly. When its confidence is close to the
    /// pitch's, the octave is ambiguous. Half the period counts only with a
    /// confidence above 0.5. Twice the period, which any
    /// periodic sound repeats at, counts only when deeper by more than 0.01 and the
    /// refinement's uncertainty. `None` when the frame is not voiced or has no such
    /// dip. With smoothing, it and the confidence still describe the frame's own
    /// estimate.
    pub alternative: Option<PitchCandidate>,
}

/// A monophonic pitch track, with the settings it was measured with.
#[derive(Clone, Debug, PartialEq)]
pub struct PitchTrack {
    pub options: PitchOptions,
    pub sample_rate: u32,
    /// Frames in the input.
    pub input_frames: usize,
    /// Frames each analysis frame reads: the integration window (one period of
    /// `min_hz` less a sample, rounded up, and at least 96 samples), the period
    /// it is compared over, and a few samples for the margin below `min_hz`:
    /// about two periods of `min_hz`, more for a high range (114 samples at 48 kHz
    /// from 3 to 5 kHz). Every frame also reads 17 samples of the input on each
    /// side of it, for interpolating them. A pitch describes that span, so it
    /// lags the sound by up to that much and 17 samples.
    pub span_frames: usize,
    pub frames: Vec<PitchFrame>,
}

impl PitchTrack {
    /// The median pitch of the voiced frames that start in `range`, which lies
    /// within the input; `None` without one.
    pub fn median_frequency(&self, range: Range<usize>) -> Result<Option<f64>> {
        if range.start > range.end || range.end > self.input_frames {
            return Err(Error::invalid("Pitch range must lie within the input"));
        }
        let mut pitches: Vec<f64> = self
            .frames
            .iter()
            .filter(|f| range.contains(&f.start_frame))
            .filter_map(|f| f.frequency_hz)
            .collect();
        Ok(median(&mut pitches))
    }
}

fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    Some(if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    })
}

/// The samples a pitch track reads: one channel as it is, or several mixed.
enum Signal<'a> {
    One(&'a [f32]),
    Mixed(&'a [f64]),
}

impl Signal<'_> {
    fn at(&self, i: usize) -> f64 {
        match self {
            Signal::One(s) => s[i] as f64,
            Signal::Mixed(s) => s[i],
        }
    }
}

/// The FFT of `real` + i `imag` in place, inverse when `inverse`, unscaled.
fn transform(real: &mut [f64], imag: &mut [f64], inverse: bool) {
    if inverse {
        imag.iter_mut().for_each(|v| *v = -*v);
    }
    super::fft(real, imag);
    if inverse {
        imag.iter_mut().for_each(|v| *v = -*v);
    }
}

/// A dip of the normalized difference, refined between samples.
#[derive(Clone, Copy)]
struct Bottom {
    lag: f64,
    /// The whole lag of the dip's bottom.
    at: usize,
    depth: f64,
    /// How much lower the refined depth is than the depth at the whole lag: a
    /// measure of the refinement's uncertainty, large for short periods.
    lowered: f64,
}

/// YIN's cumulative mean normalized difference of `x` for lags 0..=max_lag, over an
/// integration window of `window` samples: `x` holds `window + max_lag` samples.
struct Yin {
    window: usize,
    max_lag: usize,
    size: usize,
    a_real: Vec<f64>,
    a_imag: Vec<f64>,
    b_real: Vec<f64>,
    b_imag: Vec<f64>,
    squares: Vec<f64>,
    normalized: Vec<f64>,
    /// The raw difference, before normalization, for refining periods, and its
    /// running sum from lag 1.
    difference: Vec<f64>,
    cumulative: Vec<f64>,
    /// The correlation over the window at whole lags from `-CONTEXT` to the
    /// shortest periods' and `CONTEXT` beyond, for evaluating short periods
    /// between samples.
    correlation: Vec<f64>,
    /// Running sums of the frame and its window's mean, for that table.
    sums: Vec<f64>,
    mean: f64,
}

impl Yin {
    fn new(window: usize, max_lag: usize) -> Self {
        let size = (window + max_lag).next_power_of_two();
        Self {
            window,
            max_lag,
            size,
            a_real: vec![0.0; size],
            a_imag: vec![0.0; size],
            b_real: vec![0.0; size],
            b_imag: vec![0.0; size],
            squares: vec![0.0; window + max_lag + 1],
            normalized: vec![1.0; max_lag + 1],
            difference: vec![0.0; max_lag + 1],
            cumulative: vec![0.0; max_lag + 1],
            correlation: vec![0.0; max_lag + 2 * CONTEXT + 1],
            sums: vec![0.0; window + max_lag + 1],
            mean: 0.0,
        }
    }

    fn run(&mut self, x: &[f64]) {
        let (w, n) = (self.window, self.size);
        // r(tau) = sum over j < w of x[j] x[j + tau], by correlation through the FFT.
        // The buffers are at least w + max_lag long, so the lags do not wrap.
        self.a_real.fill(0.0);
        self.a_imag.fill(0.0);
        self.b_real.fill(0.0);
        self.b_imag.fill(0.0);
        self.a_real[..w].copy_from_slice(&x[..w]);
        self.b_real[..x.len()].copy_from_slice(x);
        transform(&mut self.a_real, &mut self.a_imag, false);
        transform(&mut self.b_real, &mut self.b_imag, false);
        for k in 0..n {
            let (ar, ai) = (self.a_real[k], -self.a_imag[k]);
            let (br, bi) = (self.b_real[k], self.b_imag[k]);
            self.b_real[k] = ar * br - ai * bi;
            self.b_imag[k] = ar * bi + ai * br;
        }
        // The cross-power spectrum, kept for refining periods between samples.
        self.a_real.copy_from_slice(&self.b_real);
        self.a_imag.copy_from_slice(&self.b_imag);
        transform(&mut self.b_real, &mut self.b_imag, true);
        // squares[j] = sum of x[i]^2 for i < j.
        self.squares[0] = 0.0;
        for (j, v) in x.iter().enumerate() {
            self.squares[j + 1] = self.squares[j] + v * v;
        }
        let energy = |from: usize| self.squares[from + w] - self.squares[from];
        let e0 = energy(0);
        let mut running = 0.0;
        self.normalized[0] = 1.0;
        for tau in 1..=self.max_lag {
            let r = self.b_real[tau] / n as f64;
            let d = (e0 + energy(tau) - 2.0 * r).max(0.0);
            running += d;
            self.difference[tau] = d;
            self.cumulative[tau] = running;
            self.normalized[tau] = if running > 0.0 {
                d * tau as f64 / running
            } else {
                1.0
            };
        }
    }

    /// The lag and depth of a local minimum at `tau`, refined between samples, and
    /// how much the refinement lowered the depth. The lag is the bottom of the
    /// parabola through the raw difference, which is symmetric about a whole
    /// period, unlike the normalized one; the depth is the normalized difference's
    /// parabola there.
    fn bottom(&self, tau: usize) -> Bottom {
        let d = &self.normalized;
        let whole = Bottom {
            lag: tau as f64,
            at: tau,
            depth: d[tau],
            lowered: 0.0,
        };
        if tau < 1 || tau + 1 > self.max_lag {
            return whole;
        }
        let r = &self.difference;
        let (ra, rb, rc) = (r[tau - 1], r[tau], r[tau + 1]);
        let curve = ra - 2.0 * rb + rc;
        if curve <= 0.0 {
            return whole;
        }
        let shift = ((ra - rc) / (2.0 * curve)).clamp(-0.5, 0.5);
        let (a, b, c) = (d[tau - 1], d[tau], d[tau + 1]);
        let depth =
            (b + shift * (c - a) / 2.0 + shift * shift * (a - 2.0 * b + c) / 2.0).clamp(0.0, b);
        Bottom {
            lag: tau as f64 + shift,
            at: tau,
            depth,
            lowered: b - depth,
        }
    }

    /// Fills the correlation table from `context`: the frame with `CONTEXT`
    /// samples of the input before and after it, zero where there are none.
    fn correlate(&mut self, context: &[f64]) {
        let w = self.window;
        let n = self.size as f64;
        let frame = &context[CONTEXT..];
        // The frame's sums, for removing the window's mean: the difference between
        // samples is the same with any constant added, but its terms, interpolated
        // two ways, would not cancel one exactly.
        self.sums[0] = 0.0;
        for (j, v) in frame[..self.sums.len() - 1].iter().enumerate() {
            self.sums[j + 1] = self.sums[j] + v;
        }
        let m = self.sums[w] / w as f64;
        self.mean = m;
        let sum = |from: usize| self.sums[from + w] - self.sums[from];
        for (i, c) in self.correlation.iter_mut().enumerate() {
            // Lag i - CONTEXT. The transforms gave the lags from 0 to max_lag;
            // the others, before the frame or past its last lag, are summed here:
            // frame[j + lag] is context[CONTEXT + j + lag] = context[i + j].
            *c = match i.checked_sub(CONTEXT) {
                Some(lag) if lag <= self.max_lag => {
                    self.b_real[lag] / n - m * (sum(0) + sum(lag)) + w as f64 * m * m
                }
                _ => frame[..w]
                    .iter()
                    .zip(&context[i..i + w])
                    .map(|(a, b)| (a - m) * (b - m))
                    .sum(),
            };
        }
    }

    /// The difference over the whole window at a fractional lag under
    /// `EXACT_LAG`: e0 + e(tau) - 2 r(tau), the correlation r interpolated
    /// between whole lags by the windowed sinc (the correlation of the window
    /// with a band-limited sound is band-limited too), the energy e of the
    /// shifted window linearly, which errs by about 1 / window of it.
    fn difference_at(&self, tau: f64) -> f64 {
        let w = self.window;
        // The energy of the shifted window with its mean removed, as the table.
        let m = self.mean;
        let energy = |from: usize| {
            let sum = self.sums[from + w] - self.sums[from];
            self.squares[from + w] - self.squares[from] - 2.0 * m * sum + w as f64 * m * m
        };
        let whole = tau.floor() as usize;
        let frac = tau - whole as f64;
        let weights = kernel(frac);
        // Tap i reads lag whole + i + 1 - HALF, at index whole + i + 1 - HALF +
        // CONTEXT of the table.
        let base = whole + 1 + CONTEXT - HALF;
        let r: f64 = weights
            .iter()
            .zip(&self.correlation[base..base + 2 * HALF])
            .map(|(a, b)| a * b)
            .sum();
        let e = if whole < self.max_lag {
            energy(whole) + frac * (energy(whole + 1) - energy(whole))
        } else {
            energy(whole)
        };
        (energy(0) + e - 2.0 * r).max(0.0)
    }

    /// A dip of a period under `EXACT_LAG` refined between samples over the
    /// whole window: its bottom found by parabolas over shrinking steps, and its
    /// normalized depth there.
    fn between(&self, bottom: Bottom) -> Bottom {
        let low = (bottom.at as f64 - 1.0).max(1.5);
        let high = (bottom.at as f64 + 1.0).min(self.max_lag as f64);
        let mut tau = bottom.lag.clamp(low, high);
        let mut step = 0.5;
        for _ in 0..4 {
            let (a, b, c) = (
                self.difference_at((tau - step).max(low)),
                self.difference_at(tau),
                self.difference_at((tau + step).min(high)),
            );
            let curve = a - 2.0 * b + c;
            if curve <= 0.0 {
                break;
            }
            tau = (tau + step * ((a - c) / (2.0 * curve)).clamp(-1.0, 1.0)).clamp(low, high);
            step *= 0.25;
        }
        Bottom {
            lag: tau,
            at: bottom.at,
            depth: self.depth_at(tau).unwrap_or(bottom.depth),
            lowered: 0.0,
        }
    }

    /// The normalized difference at a fractional lag under `EXACT_LAG`: the
    /// difference over its running mean from lag 1.
    fn depth_at(&self, tau: f64) -> Option<f64> {
        let whole = tau.floor() as usize;
        let frac = tau - whole as f64;
        let next = if whole < self.max_lag {
            self.difference[whole + 1]
        } else {
            0.0
        };
        let mean = (self.cumulative[whole] + frac * next) / tau;
        let depth = self.difference_at(tau) / mean;
        (mean > 0.0 && depth.is_finite()).then(|| depth.clamp(0.0, 1.0))
    }

    /// The period of a short dip, found more exactly: the difference evaluated
    /// with the signal `x` itself interpolated by the windowed sinc, over four
    /// periods (64 samples or more) in the middle of the window, as far as it
    /// allows. The correlation table's linear energy term can shift a short
    /// period by a few cents; this does not.
    fn exact(&self, x: &[f64], lag: f64) -> f64 {
        let last = (lag + 1.0).ceil() as usize + HALF;
        let available = self.window.min(x.len().saturating_sub(last + 1 + HALF));
        let terms = available.min(((4.0 * lag) as usize).clamp(64, 384));
        if terms < 4 {
            return lag;
        }
        let first = HALF + (available - terms) / 2;
        let difference = |tau: f64, samples: std::ops::Range<usize>| {
            let whole = tau.floor() as usize;
            let weights = kernel(tau - whole as f64);
            samples
                .map(|j| {
                    let base = j + whole + 1 - HALF;
                    let value: f64 = weights
                        .iter()
                        .zip(&x[base..base + 2 * HALF])
                        .map(|(w, v)| w * v)
                        .sum();
                    let e = x[j] - value;
                    e * e
                })
                .sum::<f64>()
        };
        let search = first..first + terms;
        let mut tau = lag;
        let mut step = 0.5;
        for _ in 0..3 {
            let (a, b, c) = (
                difference(tau - step, search.clone()),
                difference(tau, search.clone()),
                difference(tau + step, search.clone()),
            );
            let curve = a - 2.0 * b + c;
            if curve <= 0.0 {
                break;
            }
            tau += step * ((a - c) / (2.0 * curve)).clamp(-1.0, 1.0);
            step *= 0.25;
        }
        tau.clamp((lag - 0.5).max(1.5), lag + 0.5)
    }

    /// The normalized difference at a fractional lag over the whole window, with
    /// the signal interpolated by the windowed sinc: `context` is the frame with
    /// `CONTEXT` samples of input on each side, so the window's first samples
    /// count too. Free of the table's linear energy term.
    fn exact_depth(&self, context: &[f64], tau: f64) -> Option<f64> {
        let w = self.window;
        let whole = tau.floor() as usize;
        let frac = tau - whole as f64;
        let weights = kernel(frac);
        // Sample j of the frame is context[CONTEXT + j]; its shifted value reads
        // the taps from context[CONTEXT + j + whole + 1 - HALF].
        if CONTEXT + w + whole + HALF > context.len() {
            return None;
        }
        let d: f64 = (0..w)
            .map(|j| {
                let base = CONTEXT + j + whole + 1 - HALF;
                let value: f64 = weights
                    .iter()
                    .zip(&context[base..base + 2 * HALF])
                    .map(|(a, b)| a * b)
                    .sum();
                let e = context[CONTEXT + j] - value;
                e * e
            })
            .sum();
        let next = if whole < self.max_lag {
            self.difference[whole + 1]
        } else {
            0.0
        };
        let mean = (self.cumulative[whole] + frac * next) / tau;
        let depth = d / mean;
        (mean > 0.0 && depth.is_finite()).then(|| depth.clamp(0.0, 1.0))
    }

    /// Whether `tau` is a local minimum with both neighbours computed.
    fn is_dip(&self, tau: usize) -> bool {
        let d = &self.normalized;
        tau >= 1 && tau < self.max_lag && d[tau] <= d[tau - 1] && d[tau] < d[tau + 1]
    }
}

impl Audio {
    /// A monophonic pitch track: per analysis frame, the pitch, how periodic the
    /// sound is, and the best other period, by the YIN method (de Cheveigné and
    /// Kawahara, 2002).
    ///
    /// Frame `i` starts at input frame `i * hop` and reads
    /// [`PitchTrack::span_frames`]: its integration window (one period of `min_hz`,
    /// at least 96 samples) compared with the samples up to one period of `min_hz`
    /// later, and a few more, about two periods of `min_hz` (more for a high range:
    /// 114 samples at 48 kHz from 3 to 5 kHz), and 17 samples on each side for
    /// interpolation. Only whole frames are measured, so the last frames of input may fall
    /// in none; an input shorter than one frame is a single frame, padded with the mean
    /// of what it holds, so that a DC offset makes no step.
    /// A frame is silent when the RMS of its integration window (one period of
    /// `min_hz` less a sample, rounded up, and at least 96 samples), over the
    /// samples the input holds and with their mean removed, is at or below
    /// `silence_db`: a DC offset or a level stuck at one value is silence.
    /// Otherwise YIN takes the first dip of its normalized difference, from the
    /// shortest period, whose bottom, measured exactly, is below `threshold` (or
    /// the deepest by the table when none is), then checks it: a dip that passes
    /// at most half as deep and of whose period it is no whole fraction is taken
    /// instead, as a repeat of a harmonic that is no period of the sound; a deeper
    /// whole repeat sets the period to its fraction, where that passes, or is taken
    /// itself; and a quarter, a third or half the period is taken when it passes,
    /// measured exactly (the guide has the details). The frame is voiced when
    /// that dip's period lies in the range (within 5 cents of an end, and then set
    /// to it): a tone outside the range has no pitch rather than one of its
    /// period's multiples, and so has a weak fundamental under a strong harmonic
    /// above `max_hz`. Dips are refined from a correlation table (periods under 48
    /// frames) or by a parabola, and those near the threshold are then located and
    /// measured exactly, with the signal interpolated, before the threshold
    /// decides. Other frames have no pitch. With
    /// all channels, the mean of the channels is tracked.
    ///
    /// It is a tool for one voice: in a chord or a mix it finds the period the
    /// sounds repeat at together, if any, or none, and it can confuse octaves
    /// (see [`PitchFrame::alternative`]). Note names, the choice of a part and
    /// melody extraction are the caller's.
    ///
    /// Bad options, a missing channel and non-finite samples return
    /// `InvalidArgument`. Default [`Limits`] apply, plus at most
    /// [`MAX_PITCH_FRAMES`] frames and [`MAX_PITCH_WORK`] (see there), or
    /// `LimitExceeded`, with L the power of two at or above the span of
    /// a frame. The work is O(samples × channels) to mix the channels once, plus O(frames × L log L) and the refinement; silent
    /// frames skip the transforms. The storage is O(L) plus one entry per frame, and with several channels one f64 per input frame. The FFT uses the platform's math, so results are
    /// for reports, not bit-identical across hosts.
    ///
    /// ```
    /// use audiobox::analyze::{PitchOptions, PitchState};
    ///
    /// // A 220 Hz sine, half a second.
    /// let sine: Vec<f32> = (0..24_000)
    ///     .map(|i| (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 48_000.0).sin())
    ///     .collect();
    /// let audio = audiobox::Audio::new(vec![sine], 48_000)?;
    /// let track = audio.pitch_track(&PitchOptions::new(60.0, 1000.0, 480))?;
    /// assert_eq!(track.frames[10].state, PitchState::Voiced);
    /// let pitch = track.median_frequency(0..24_000)?.unwrap();
    /// assert!((pitch - 220.0).abs() < 0.5, "{pitch}");
    /// # Ok::<(), audiobox::Error>(())
    /// ```
    pub fn pitch_track(&self, options: &PitchOptions) -> Result<PitchTrack> {
        let o = *options;
        let rate = self.rate as f64;
        if !(o.min_hz.is_finite() && o.min_hz > 0.0 && o.min_hz * MAX_PITCH_LAG as f64 >= rate) {
            return Err(Error::invalid(
                "Lowest pitch must be finite, above 0 and at least the sample rate / 8192",
            ));
        }
        if !(o.max_hz > o.min_hz && o.max_hz * MIN_PITCH_LAG as f64 <= rate) {
            return Err(Error::invalid(
                "Highest pitch must be above the lowest and at most the sample rate / 8",
            ));
        }
        if o.hop == 0 {
            return Err(Error::invalid("Pitch hop must be at least one frame"));
        }
        if !(o.threshold > 0.0 && o.threshold < 1.0) {
            return Err(Error::invalid("Pitch threshold must lie between 0 and 1"));
        }
        if !o.silence_db.is_finite() {
            return Err(Error::invalid("Silence level must be finite"));
        }
        if o.median % 2 == 0 || o.median > MAX_PITCH_MEDIAN {
            return Err(Error::invalid("Pitch median must be odd, from 1 to 15"));
        }
        Limits::default().check(self.frames(), self.channels(), self.rate)?;
        let channels: &[Vec<f32>] = match o.channel {
            Some(c) => self
                .data
                .get(c..=c)
                .ok_or_else(|| Error::invalid("Pitch channel does not exist"))?,
            None => &self.data,
        };
        if channels.iter().flatten().any(|s| !s.is_finite()) {
            return Err(Error::invalid("Pitch samples must be finite"));
        }
        let input_frames = self.frames();
        // The range, with a margin of the estimate's accuracy (5 cents): a pitch
        // estimated just past an end is set to it.
        let margin = 2f64.powf(5.0 / 1200.0);
        let max_lag = (rate / o.min_hz).ceil() as usize;
        // One period of `min_hz`, and at least 32 samples, so that a range of
        // short periods alone still integrates over several.
        let window = (max_lag - 1).max(MIN_PITCH_WINDOW);
        // The lags searched reach the margin below `min_hz`, and one lag more on
        // each side, so that a dip at either end is a local minimum with both
        // neighbours.
        let hi = ((rate * margin / o.min_hz).ceil() as usize).max(max_lag);
        // The low end reaches the margin above `max_hz` likewise.
        let lo = (((rate / (o.max_hz * margin)).floor() as usize).saturating_sub(1)).max(2);
        let top = hi + 1;
        let span = window + top;
        // Whole frames only, so that no frame is padded with silence; an input
        // shorter than one frame is one padded frame.
        let count = match input_frames {
            0 => 0,
            n if n < span => 1,
            n => (n - span) / o.hop + 1,
        };
        if count > MAX_PITCH_FRAMES {
            return Err(Error::limit("Too many pitch analysis frames"));
        }
        let size = span.next_power_of_two();
        // In u64, so that the limit is exact on 32-bit targets too. Each frame
        // reads its span, runs three transforms of `size`, fills the correlation
        // table and refines its short periods between samples.
        let refine = EXACT_WORK + WINDOW_WORK * window as u64;
        if (count as u64)
            .checked_mul(size as u64 * (u64::from(size.trailing_zeros()) + 1) + refine)
            .is_none_or(|n| n > MAX_PITCH_WORK)
        {
            return Err(Error::limit("Pitch analysis exceeds its work limit"));
        }
        // The channels' mean, once, so that overlapping frames do not mix it again.
        let mixed: Vec<f64>;
        let signal: Signal = match channels {
            [one] => Signal::One(one),
            _ => {
                let mut mix = reserve(input_frames)?;
                let n = channels.len() as f64;
                mix.extend(
                    (0..input_frames)
                        .map(|i| channels.iter().map(|c| c[i] as f64).sum::<f64>() / n),
                );
                mixed = mix;
                Signal::Mixed(&mixed)
            }
        };
        let mut yin = Yin::new(window, top);
        let in_range = |lag: f64| (o.min_hz / margin..=o.max_hz * margin).contains(&(rate / lag));
        let pitch = |lag: f64| (rate / lag).clamp(o.min_hz, o.max_hz);
        // The frame, with `CONTEXT` samples of the input on each side for the
        // interpolation of short periods, zero where the input has none.
        let mut context = vec![0.0; span + 2 * CONTEXT];
        let silence = super::from_db(o.silence_db);
        let semitone = 2f64.powf(1.0 / 12.0);
        let mut frames = reserve(count)?;
        for start in (0..count).map(|i| i * o.hop) {
            // Within the frame, its samples; past an input shorter than a frame,
            // zeros, as for its context.
            let end = (start + span).min(input_frames);
            for (j, v) in context.iter_mut().enumerate() {
                let at = (start + j).checked_sub(CONTEXT);
                *v = match at {
                    Some(at) if at < end || (j >= span + CONTEXT && at < input_frames) => {
                        signal.at(at)
                    }
                    _ => 0.0,
                };
            }
            // Samples the input does not have, before its start or past its end,
            // in the frame of a short input as in its context, take a mean, which
            // the correlation table removes: zeros would read as a step from any
            // offset. A short input takes the mean of all it holds; a frame the
            // input fills, its window's.
            let held = if end - start < span {
                end - start
            } else {
                window
            };
            let level = context[CONTEXT..CONTEXT + held].iter().sum::<f64>() / held as f64;
            for (j, v) in context.iter_mut().enumerate() {
                let outside = j < CONTEXT && start + j < CONTEXT
                    || j >= CONTEXT && start + j - CONTEXT >= input_frames;
                if outside {
                    *v = level;
                }
            }
            let x = &context[CONTEXT..CONTEXT + span];
            // The silence gate reads the first period with its mean removed, so
            // that a DC offset or a level stuck at one value counts as silence.
            let heard = (start + window).min(input_frames) - start;
            let mean = x[..heard].iter().sum::<f64>() / heard as f64;
            let variance = x[..heard]
                .iter()
                .map(|v| (v - mean) * (v - mean))
                .sum::<f64>()
                / heard as f64;
            let mut frame = PitchFrame {
                start_frame: start,
                state: PitchState::Silent,
                frequency_hz: None,
                confidence: 0.0,
                alternative: None,
            };
            if variance > silence * silence {
                yin.run(x);
                yin.correlate(&context);
                // The dips from `from` on: a short period's refined between samples
                // over the whole window, as a parabola misjudges it in place and
                // depth; a longer one by its parabola.
                let mut all: Vec<Bottom> = (2..=hi)
                    .filter(|&t| yin.is_dip(t))
                    .map(|t| {
                        let b = yin.bottom(t);
                        if b.lag < EXACT_LAG {
                            yin.between(b)
                        } else if b.depth < o.threshold + REFINE_MARGIN {
                            // A longer period keeps its parabola's place, within
                            // about a cent, and takes its depth over the whole
                            // window from the table.
                            Bottom {
                                depth: yin.depth_at(b.lag).unwrap_or(b.depth),
                                lowered: 0.0,
                                ..b
                            }
                        } else {
                            b
                        }
                    })
                    .collect();
                // YIN's choice: the first dip below the threshold, from the shortest
                // lag. When its period lies outside the range, the frame has no
                // pitch, rather than one of the period's multiples. A dip near the
                // threshold is first measured exactly, with the signal itself
                // interpolated, and decided on there: the table's depth is within
                // about 1 / window, too coarse for a strict threshold. Up to
                // `MAX_EXACT` such measurements a frame, kept for the confidence and
                // the alternative too.
                //
                // A dip is measured exactly by placing it: located exactly over
                // four periods mid-window, and measured over the whole window there
                // and at its own place, the deeper kept, so that a search biased
                // for a dip that is no exact period never makes it shallower. One
                // search and two exact depths; what is placed stays in `all`.
                let place = |mut b: Bottom| {
                    let at = yin.exact(x, b.lag);
                    let here = yin.exact_depth(&context, at);
                    let own = yin.exact_depth(&context, b.lag);
                    match (here, own) {
                        (Some(h), w) if w.is_none_or(|w| h <= w) => {
                            b.lag = at;
                            b.depth = h;
                            b.lowered = 0.0;
                        }
                        (_, Some(w)) => {
                            b.depth = w;
                            b.lowered = 0.0;
                        }
                        _ => {}
                    }
                    b
                };
                // Within a semitone of `k` times the period `lag`.
                let octave_of = |b: &Bottom, lag: f64, k: f64| {
                    let r = b.lag / (lag * k);
                    r.max(1.0 / r) < semitone
                };
                // The dip of `all` deepest by the table among those `wanted`.
                let deepest = |all: &[Bottom], wanted: &dyn Fn(usize, &Bottom) -> bool| {
                    all.iter()
                        .enumerate()
                        .filter(|(i, b)| wanted(*i, b))
                        .min_by(|a, b| a.1.depth.total_cmp(&b.1.depth))
                        .map(|(i, _)| i)
                };
                // In YIN's order, from the shortest lag, up to `MAX_EXACT` dips near
                // the threshold are placed, enough that a few that fail leave some
                // for a deeper one.
                let mut searches = 0;
                let mut first = None;
                let mut measured = [usize::MAX; MAX_EXACT];
                for (i, b) in all.iter_mut().enumerate() {
                    if b.depth < o.threshold + EXACT_MARGIN && searches < MAX_EXACT {
                        measured[searches] = i;
                        searches += 1;
                        *b = place(*b);
                    }
                    if b.depth < o.threshold {
                        first = Some(i);
                        break;
                    }
                }
                // The table can put the dip of a narrow pulse's period far above
                // its exact depth, past the margin that has it placed. When no dip
                // passed, the deepest by the table not yet placed is, and is YIN's
                // choice when it passes the threshold.
                // How many periods the sound repeats at, when a deeper repeat
                // set the period.
                let mut repeat = None;
                if let Some(c) = first {
                    // A loose threshold can pass a repeat of a strong harmonic's
                    // period that is no period of the sound (two periods of a
                    // dominant third harmonic, 2/3 of the fundamental's). Of the dips
                    // the chosen period is no whole fraction of, as a true period is
                    // of its repeats, the deepest by the table is placed, and taken
                    // instead when it passes at most half as deep.
                    let chosen = all[c];
                    // How `lag` relates to the chosen period: `Some(Some(k))` for
                    // about k whole periods, within 3 % (a misplaced period of a
                    // dominant harmonic is off by about 0.5 %, its repeats with it),
                    // `Some(None)` for no whole number, and `None` past 32 periods,
                    // where neighbouring numbers are closer than that.
                    let repeats = |lag: f64, of: f64| {
                        let r = lag / of;
                        let k = r.round();
                        (k <= MAX_REPEATS)
                            .then(|| (k >= 1.0 && (r / k - 1.0).abs() <= 0.03).then_some(k))
                    };
                    let whole = |lag: f64| repeats(lag, chosen.lag) != Some(None);
                    // The shortest such dip the table puts at most half as deep,
                    // as YIN prefers the shortest period, or else the deepest.
                    let other = |i: usize, b: &Bottom| i != c && !whole(b.lag);
                    let candidate = (0..all.len())
                        .find(|&i| {
                            other(i, &all[i])
                                && all[i].depth < o.threshold
                                && all[i].depth <= chosen.depth / 2.0
                        })
                        .or_else(|| deepest(&all, &other));
                    if let Some(i) = candidate {
                        all[i] = place(all[i]);
                        let d = all[i];
                        if d.depth < o.threshold && d.depth <= chosen.depth / 2.0 && !whole(d.lag) {
                            first = Some(i);
                        }
                    }
                    // A dip that passes but is no exact period of the sound, as a
                    // dominant harmonic's under a weak fundamental, is misplaced by
                    // its search, which finds the least difference near it rather than
                    // the harmonic's period. The deepest dip
                    // at a whole number k ≥ 2 of the chosen periods is placed, and
                    // when deeper, the chosen period is set to its k-th part.
                    if let Some(c) = first {
                        let chosen = all[c];
                        let multiple =
                            |lag: f64| repeats(lag, chosen.lag).flatten().filter(|&k| k >= 2.0);
                        // The deepest by the table, the shortest of those within
                        // 0.01 of it, as the true repeats are about equally deep.
                        let candidate =
                            deepest(&all, &|_, b| multiple(b.lag).is_some()).and_then(|best| {
                                let floor = all[best].depth + 0.01;
                                (0..all.len()).find(|&i| {
                                    multiple(all[i].lag).is_some() && all[i].depth <= floor
                                })
                            });
                        if let Some(i) = candidate {
                            all[i] = place(all[i]);
                            let d = all[i];
                            if let Some(k) = multiple(d.lag).filter(|_| d.depth < chosen.depth) {
                                // Measured at its new place, and kept only when it
                                // passes there, with that depth.
                                let lag = d.lag / k;
                                if let Some(depth) = yin
                                    .exact_depth(&context, lag)
                                    .filter(|&depth| depth < o.threshold)
                                {
                                    all[c].lag = lag;
                                    all[c].depth = depth;
                                    all[c].lowered = 0.0;
                                    repeat = Some(k);
                                } else if d.depth < o.threshold && d.depth <= chosen.depth / 2.0 {
                                    // The chosen dip passed only where its search
                                    // misplaced it: the repeat, which passes at most
                                    // half as deep, is the period. A repeat about as
                                    // deep, as in noise, is no evidence of that.
                                    first = Some(i);
                                }
                            }
                        }
                    }
                } else if let Some(i) = deepest(&all, &|i, _| !measured.contains(&i)) {
                    all[i] = place(all[i]);
                    if all[i].depth < o.threshold {
                        first = Some(i);
                    }
                }
                // And YIN's first dip can be a repeat of the period: a quarter, a
                // third and half the chosen period, where a dip lies within a
                // semitone of each, are measured exactly, and the first that
                // passes, from the shortest, is YIN's choice. Three exact depths.
                if let Some(c) = first {
                    let lag = all[c].lag;
                    for k in [4.0, 3.0, 2.0] {
                        // Measured exactly at that fraction, where a true period
                        // of the sound lies, rather than where a search in a dip
                        // near it would go; only where such a dip is.
                        let Some(i) = deepest(&all, &|_, b| octave_of(b, lag, 1.0 / k)) else {
                            continue;
                        };
                        if let Some(depth) = yin
                            .exact_depth(&context, lag / k)
                            .filter(|&depth| depth < o.threshold)
                        {
                            all[i].lag = lag / k;
                            all[i].depth = depth;
                            all[i].lowered = 0.0;
                            first = Some(i);
                            break;
                        }
                    }
                }
                if let Some(c) = first.filter(|&c| in_range(all[c].lag)) {
                    let chosen = all[c];
                    frame.state = PitchState::Voiced;
                    frame.frequency_hz = Some(pitch(chosen.lag));
                    frame.confidence = (1.0 - chosen.depth).clamp(0.0, 1.0);
                    // The other octave: the deeper of the two dips in the range
                    // nearest half and twice the period, deepest by the table within
                    // a semitone of each and placed as the pitch is; one its place
                    // puts outside the range is not offered. Half the period counts
                    // only when its confidence is above one half, so that a clean
                    // tone has no rival there either. Twice the period, which any
                    // periodic sound repeats at, counts only when deeper than the
                    // pitch by more than 0.01 and the parabola's uncertainty. The
                    // half period placed already is used again unless it became
                    // the pitch: at most two more searches.
                    let mut octave = |k: f64, again: Option<usize>| {
                        let i = match again {
                            Some(i) => i,
                            None => {
                                let i = deepest(&all, &|_, b| {
                                    in_range(b.lag) && octave_of(b, chosen.lag, k)
                                })?;
                                all[i] = place(all[i]);
                                i
                            }
                        };
                        Some(all[i]).filter(|b| in_range(b.lag) && octave_of(b, chosen.lag, k))
                    };
                    let below = octave(0.5, None);
                    // Twice the period is no octave of a sound that repeats at an
                    // odd number of them (a dominant third harmonic's).
                    let above =
                        octave(2.0, None).filter(|_| repeat.is_none_or(|k: f64| k % 2.0 == 0.0));
                    frame.alternative = [below, above]
                        .into_iter()
                        .flatten()
                        .filter(|b| {
                            octave_of(b, chosen.lag, 0.5) && b.depth < 0.5
                                || b.depth < chosen.depth - 0.01 - b.lowered.max(chosen.lowered)
                        })
                        .min_by(|a, b| a.depth.total_cmp(&b.depth))
                        .map(|b| PitchCandidate {
                            frequency_hz: pitch(b.lag),
                            confidence: (1.0 - b.depth).clamp(0.0, 1.0),
                        });
                } else {
                    frame.state = PitchState::Unvoiced;
                    // How periodic the frame is at its best dip in the range, as
                    // placed when it was; 0 without one.
                    let best = all
                        .iter()
                        .filter(|b| b.at >= lo && in_range(b.lag))
                        .map(|b| b.depth)
                        .fold(1.0, f64::min);
                    frame.confidence = (1.0 - best).clamp(0.0, 1.0);
                }
            }
            frames.push(frame);
        }
        if o.median > 1 {
            let raw: Vec<Option<f64>> = frames.iter().map(|f| f.frequency_hz).collect();
            let half = o.median / 2;
            let mut near = Vec::with_capacity(o.median);
            for (i, frame) in frames.iter_mut().enumerate() {
                if raw[i].is_some() {
                    near.clear();
                    near.extend(
                        raw[i.saturating_sub(half)..(i + half + 1).min(raw.len())]
                            .iter()
                            .flatten(),
                    );
                    frame.frequency_hz = median(&mut near);
                }
            }
        }
        Ok(PitchTrack {
            options: o,
            sample_rate: self.rate,
            input_frames,
            span_frames: span,
            frames,
        })
    }
}

/// Steps of the fractional offset at which the sinc's taps are kept.
const KERNEL_STEPS: usize = 1024;

/// The windowed-sinc taps for a fractional offset `frac` in 0..1: tap i weighs
/// the sample i + 1 - HALF whole steps from the floor. They are computed once at
/// `KERNEL_STEPS` offsets and interpolated linearly between them, within about
/// 1e-7.
fn kernel(frac: f64) -> [f64; 2 * HALF] {
    static TABLE: std::sync::OnceLock<Vec<[f64; 2 * HALF]>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        (0..=KERNEL_STEPS)
            .map(|s| exact_kernel(s as f64 / KERNEL_STEPS as f64))
            .collect()
    });
    let at = frac.clamp(0.0, 1.0) * KERNEL_STEPS as f64;
    let step = (at.floor() as usize).min(KERNEL_STEPS - 1);
    let t = at - step as f64;
    let (a, b) = (&table[step], &table[step + 1]);
    let mut weights = [0.0; 2 * HALF];
    for (i, w) in weights.iter_mut().enumerate() {
        *w = a[i] + t * (b[i] - a[i]);
    }
    weights
}

fn exact_kernel(frac: f64) -> [f64; 2 * HALF] {
    let mut weights = [0.0; 2 * HALF];
    for (i, w) in weights.iter_mut().enumerate() {
        let t = (i as f64 + 1.0 - HALF as f64) - frac;
        let sinc = if t == 0.0 {
            1.0
        } else {
            (PI * t).sin() / (PI * t)
        };
        let r = t / HALF as f64;
        *w = sinc * kaiser(1.0 - r * r);
    }
    // Scaled to sum to 1, so that a constant, as a DC offset, is interpolated
    // exactly and cancels in the difference.
    let sum: f64 = weights.iter().sum();
    weights.map(|w| w / sum)
}

/// A Kaiser window (β = 8) at `u` = 1 − r², with r the distance from its middle
/// over its half-width, from 0 to 1.
fn kaiser(u: f64) -> f64 {
    const BETA: f64 = 8.0;
    // I0 by its series, which converges fast for arguments up to β.
    let i0 = |x: f64| {
        let (mut sum, mut term) = (1.0, 1.0);
        for k in 1..32 {
            term *= (x / (2.0 * k as f64)).powi(2);
            sum += term;
            if term < 1e-17 * sum {
                break;
            }
        }
        sum
    };
    i0(BETA * u.max(0.0).sqrt()) / i0(BETA)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nonfinite_samples_are_refused() {
        let a = Audio::new(vec![vec![0.0; 3]], 48000).unwrap();
        for value in [f32::NAN, f32::INFINITY] {
            let a = a.with_data(vec![vec![0.0, value, 0.0]]);
            assert_eq!(
                a.pitch_track(&PitchOptions::new(100.0, 1000.0, 10))
                    .unwrap_err()
                    .code,
                crate::ErrorCode::InvalidArgument
            );
        }
    }
}

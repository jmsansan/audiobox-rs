//! Multiband compression (#135): Linkwitz-Riley crossovers and a compressor per
//! band.
use super::{LANES, top_frequency, within};
use crate::math::{cos_turns, db_to_gain, exp, exp2, log2, sin_turns};
use crate::{Error, Result};

/// Most bands of a [`Multiband`] compressor.
pub const MAX_BANDS: usize = 4;
/// The lowest crossover frequency, in Hz.
pub const MIN_CROSSOVER_HZ: f32 = 20.0;

/// One band of a [`Multiband`] compressor: the law and time constants of
/// [`super::Compressor`] applied to the band alone, then a gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    /// -96..=0 dBFS.
    pub threshold_db: f32,
    /// 1..=100; 1 leaves the band uncompressed.
    pub ratio: f32,
    /// 0..=5000 ms; zero is instantaneous.
    pub attack_ms: f32,
    /// 0..=5000 ms; zero is instantaneous.
    pub release_ms: f32,
    /// Band gain after compression, -24..=24 dB.
    pub gain_db: f32,
}
impl Default for Band {
    /// A neutral band: ratio 1 and no gain.
    fn default() -> Self {
        Self {
            threshold_db: -18.0,
            ratio: 1.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            gain_db: 0.0,
        }
    }
}

/// A two- to four-band compressor (#135).
///
/// Crossovers are fourth-order Linkwitz-Riley (24 dB/octave, -6 dB at the
/// crossover), minimum phase. Lower bands pass through all-pass sections matching
/// the higher splits, so with fixed crossovers the bands sum to a flat magnitude
/// response: with every band neutral (ratio 1, gain 0 dB) the output is the input
/// through the crossovers' all-pass, flat within 0.01 dB at every frequency, with
/// its phase turning around each crossover. It is not sample-identical to the
/// input. While a crossover ramps the filters are time-varying and can briefly
/// raise the output; see `docs/multiband-mid-side.md`.
///
/// Each band detects the linked peak of its own signal (the louder channel) and
/// applies one gain to every channel, with the [`super::Compressor`] law: above
/// `threshold_db`, `1 - 1/ratio` of the excess is removed, smoothed by exponential
/// attack and release time constants. Every parameter can ramp with
/// `set_effect`; the number of bands cannot. Any channel layout is accepted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Multiband {
    /// 2 to [`MAX_BANDS`].
    pub bands: u8,
    /// The `bands - 1` crossover frequencies, strictly ascending, from
    /// [`MIN_CROSSOVER_HZ`] to 0.45 × the sample rate; the rest are ignored.
    pub crossovers_hz: [f32; MAX_BANDS - 1],
    /// From the lowest band up; bands past `bands` are ignored.
    pub band: [Band; MAX_BANDS],
}
impl Default for Multiband {
    /// Three neutral bands split at 200 Hz and 2 kHz.
    fn default() -> Self {
        Self {
            bands: 3,
            crossovers_hz: [200.0, 2000.0, 8000.0],
            band: [Band::default(); MAX_BANDS],
        }
    }
}
impl Multiband {
    /// Lanes: crossovers first, then five per band.
    pub(super) fn values(self, rate: u32) -> Result<[f64; LANES]> {
        if !(2..=MAX_BANDS as u8).contains(&self.bands) {
            return Err(Error::invalid("A multiband compressor needs 2 to 4 bands"));
        }
        let splits = self.bands as usize - 1;
        let mut previous = 0.0;
        for &hz in &self.crossovers_hz[..splits] {
            within(hz as f64, MIN_CROSSOVER_HZ as f64, top_frequency(rate))?;
            if hz <= previous {
                return Err(Error::invalid(
                    "Multiband crossovers must be strictly ascending",
                ));
            }
            previous = hz;
        }
        let mut values = [0.0; LANES];
        for (v, &hz) in values.iter_mut().zip(&self.crossovers_hz[..splits]) {
            *v = hz as f64;
        }
        for (b, band) in self.band[..self.bands as usize].iter().enumerate() {
            for (v, lo, hi) in [
                (band.threshold_db, -96.0, 0.0),
                (band.ratio, 1.0, 100.0),
                (band.attack_ms, 0.0, 5000.0),
                (band.release_ms, 0.0, 5000.0),
                (band.gain_db, -24.0, 24.0),
            ] {
                within(v as f64, lo, hi)?;
            }
            let lanes = &mut values[MAX_BANDS - 1 + 5 * b..MAX_BANDS + 4 + 5 * b];
            lanes.copy_from_slice(&[
                band.threshold_db as f64,
                band.ratio as f64,
                band.attack_ms as f64,
                band.release_ms as f64,
                band.gain_db as f64,
            ]);
        }
        Ok(values)
    }
}

/// A topology-preserving state-variable filter section with Butterworth damping.
#[derive(Clone, Copy, Default)]
struct Svf {
    ic1: f64,
    ic2: f64,
}
/// Coefficients of a Butterworth state-variable section at one frequency.
#[derive(Clone, Copy, Default)]
struct Coefficients {
    a1: f64,
    a2: f64,
    a3: f64,
}
const K: f64 = std::f64::consts::SQRT_2;
impl Coefficients {
    fn new(hz: f64, rate: u32) -> Self {
        let hz = hz.clamp(MIN_CROSSOVER_HZ as f64, rate as f64 * 0.45);
        let turns = hz / (2.0 * rate as f64);
        let g = sin_turns(turns) / cos_turns(turns);
        let a1 = 1.0 / (1.0 + g * (g + K));
        Self {
            a1,
            a2: g * a1,
            a3: g * g * a1,
        }
    }
}
impl Svf {
    /// Low-, band- and high-pass outputs.
    fn run(&mut self, c: Coefficients, x: f64) -> (f64, f64, f64) {
        let v3 = x - self.ic2;
        let v1 = c.a1 * self.ic1 + c.a2 * v3;
        let v2 = self.ic2 + c.a2 * self.ic1 + c.a3 * v3;
        // States below -480 dB are flushed, so a silent bus never decays into
        // subnormal numbers.
        let flush = |v: f64| if v.abs() < 1e-24 { 0.0 } else { v };
        self.ic1 = flush(2.0 * v1 - self.ic1);
        self.ic2 = flush(2.0 * v2 - self.ic2);
        (v2, v1, x - K * v1 - v2)
    }
    /// The second-order all-pass that a Linkwitz-Riley pair sums to.
    fn all_pass(&mut self, c: Coefficients, x: f64) -> f64 {
        let (_, band, _) = self.run(c, x);
        x - 2.0 * K * band
    }
}

/// One crossover's filters for one channel: a shared first section, then a
/// second low-pass and high-pass section.
#[derive(Clone, Copy, Default)]
struct Split {
    first: Svf,
    low: Svf,
    high: Svf,
}
impl Split {
    fn run(&mut self, c: Coefficients, x: f64) -> (f64, f64) {
        let (low, _, high) = self.first.run(c, x);
        (self.low.run(c, low).0, self.high.run(c, high).2)
    }
}

/// Per channel: the splits, and the all-pass sections that align lower bands with
/// higher splits (band `b` passes the all-pass of every split above `b + 1`).
#[derive(Clone, Copy, Default)]
struct Channel {
    splits: [Split; MAX_BANDS - 1],
    /// `[band][split]`, used for split > band.
    align: [[Svf; MAX_BANDS - 1]; MAX_BANDS - 1],
}

pub(super) struct MultibandState {
    bands: usize,
    rate: u32,
    channels: [Channel; 8],
    hz: [f64; MAX_BANDS - 1],
    coefficients: [Coefficients; MAX_BANDS - 1],
    /// Smoothed gain per band.
    gain: [f64; MAX_BANDS],
    /// Per band, the last threshold, gain, attack and release lanes and what they
    /// convert to, so constant settings cost no `exp` per sample.
    cache: [[(f64, f64); 4]; MAX_BANDS],
}
/// `compute(input)`, recomputed only when `input` changes.
fn cached(slot: &mut (f64, f64), input: f64, compute: impl FnOnce(f64) -> f64) -> f64 {
    if slot.0.to_bits() != input.to_bits() {
        *slot = (input, compute(input));
    }
    slot.1
}
impl MultibandState {
    pub(super) fn new(bands: usize, rate: u32) -> Self {
        Self {
            bands,
            rate,
            channels: [Channel::default(); 8],
            hz: [f64::NAN; MAX_BANDS - 1],
            coefficients: [Coefficients::default(); MAX_BANDS - 1],
            gain: [1.0; MAX_BANDS],
            cache: [[(f64::NAN, 0.0); 4]; MAX_BANDS],
        }
    }
    /// One frame of `channels` samples in `x`, with the parameter lanes `p`.
    #[allow(clippy::needless_range_loop)]
    pub(super) fn process(&mut self, x: &mut [f64; 8], p: &[f64; LANES], channels: usize) {
        let splits = self.bands - 1;
        for s in 0..splits {
            if self.hz[s] != p[s] {
                self.hz[s] = p[s];
                self.coefficients[s] = Coefficients::new(p[s], self.rate);
            }
        }
        // Band signals per channel: split the remaining high part at each
        // crossover, then align every lower band with the splits above it.
        let mut bands = [[0.0; MAX_BANDS]; 8];
        for (c, channel) in self.channels[..channels].iter_mut().enumerate() {
            let mut rest = x[c];
            for s in 0..splits {
                let (low, high) = channel.splits[s].run(self.coefficients[s], rest);
                let mut band = low;
                for above in s + 1..splits {
                    band = channel.align[s][above].all_pass(self.coefficients[above], band);
                }
                bands[c][s] = band;
                rest = high;
            }
            bands[c][splits] = rest;
        }
        for c in 0..channels {
            x[c] = 0.0;
        }
        for b in 0..self.bands {
            let lane = MAX_BANDS - 1 + 5 * b;
            let (threshold_db, ratio, attack_ms, release_ms, gain_db) =
                (p[lane], p[lane + 1], p[lane + 2], p[lane + 3], p[lane + 4]);
            let peak = bands[..channels]
                .iter()
                .map(|band| band[b].abs())
                .fold(0.0, f64::max);
            let rate = self.rate as f64;
            let coefficient = |ms: f64| {
                if ms == 0.0 {
                    0.0
                } else {
                    exp(-1000.0 / (ms * rate))
                }
            };
            let cache = &mut self.cache[b];
            let threshold = cached(&mut cache[0], threshold_db, db_to_gain);
            let target = if peak > threshold && ratio > 1.0 {
                exp2(log2(threshold / peak) * (1.0 - 1.0 / ratio))
            } else {
                1.0
            };
            let a = if target < self.gain[b] {
                cached(&mut cache[2], attack_ms, coefficient)
            } else {
                cached(&mut cache[3], release_ms, coefficient)
            };
            self.gain[b] = target + (self.gain[b] - target) * a;
            let g = self.gain[b] * cached(&mut cache[1], gain_db, db_to_gain);
            for c in 0..channels {
                x[c] += bands[c][b] * g;
            }
        }
    }
}

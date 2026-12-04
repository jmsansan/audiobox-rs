//! Resonant state-variable bus filters.
use super::{finite, within};
use crate::Result;
use std::f64::consts::PI;

/// Response of a [`ResonantFilter`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResonantMode {
    #[default]
    LowPass,
    HighPass,
    /// Unity gain at the cutoff, which is the centre frequency.
    BandPass,
}

/// Order of a [`ResonantFilter`]: two poles (12 dB/octave beyond the cutoff for
/// low- and high-pass) or four poles (24 dB/octave). A band-pass of either order
/// falls by half that on each side of its centre.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FilterSlope {
    Db12,
    #[default]
    Db24,
}

/// A resonant low-, high- or band-pass filter for a bus, built from
/// topology-preserving state-variable sections (one for 12 dB, two for 24 dB) that
/// stay stable while their cutoff and resonance move every sample.
///
/// A low- or high-pass has gain `q` at the cutoff at either slope: 0.7071 is
/// maximally flat (Butterworth, -3 dB at the cutoff), 1 is 0 dB, and higher values
/// raise a resonant peak just inside the cutoff, +6.3 dB at 2, +18.1 dB at 8 and
/// +26 dB at 20. At 24 dB the first section keeps the Butterworth Q 0.5412 and the
/// second takes `q` × 1.8478. A band-pass uses `q` for each section and keeps unity
/// gain at the centre; higher `q` narrows it. Responses are the bilinear transform
/// of the analogue sections, prewarped at the cutoff (`docs/resonant-filters.md`).
///
/// The mode and slope are prepared with the chain: an update cannot change them.
/// Cutoff and `q` follow the slot's ramps; coefficients are recomputed on each
/// sample where they change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResonantFilter {
    pub mode: ResonantMode,
    pub slope: FilterSlope,
    /// 10 Hz..=0.45 × the mixer rate.
    pub cutoff_hz: f32,
    /// 0.5..=20.
    pub q: f32,
}
impl Default for ResonantFilter {
    fn default() -> Self {
        Self {
            mode: ResonantMode::LowPass,
            slope: FilterSlope::Db24,
            cutoff_hz: 1000.0,
            q: BUTTERWORTH,
        }
    }
}

const BUTTERWORTH: f32 = std::f32::consts::FRAC_1_SQRT_2;
// Butterworth fourth order: section Qs 1/(2 cos(π/8)) and 1/(2 cos(3π/8)).
const FIRST_SECTION_Q: f64 = 0.541_196_100_146_197;
const SECOND_SECTION_SCALE: f64 = 1.306_562_964_876_376_7 / std::f64::consts::FRAC_1_SQRT_2;
const MIN_Q: f64 = 0.5;
const MAX_Q: f64 = 20.0;
const MIN_CUTOFF: f64 = 10.0;

impl ResonantFilter {
    /// Structural code stored as the slot's capacity.
    pub(super) fn shape(self) -> f64 {
        let mode = match self.mode {
            ResonantMode::LowPass => 0,
            ResonantMode::HighPass => 1,
            ResonantMode::BandPass => 2,
        };
        (mode * 2 + usize::from(self.slope == FilterSlope::Db24)) as f64
    }
    pub(super) fn values(self, rate: u32) -> Result<[f64; 6]> {
        within(
            self.cutoff_hz as f64,
            MIN_CUTOFF,
            super::top_frequency(rate),
        )?;
        within(self.q as f64, MIN_Q, MAX_Q)?;
        Ok([self.cutoff_hz as f64, self.q as f64, 0.0, 0.0, 0.0, 0.0])
    }
}

#[derive(Clone, Copy, Default)]
struct Section {
    a1: f64,
    a2: f64,
    a3: f64,
    k: f64,
}
impl Section {
    fn new(g: f64, q: f64) -> Self {
        let k = 1.0 / q;
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        Self {
            a1,
            a2,
            a3: g * a2,
            k,
        }
    }
    /// One Simper/Cytomic trapezoidal SVF step; `state` holds the two integrators.
    /// Returns the band (`v1`) and low (`v2`) outputs.
    fn taps(&self, state: &mut [f64; 2], v0: f64) -> (f64, f64) {
        let v3 = v0 - state[1];
        let v1 = self.a1 * state[0] + self.a2 * v3;
        let v2 = state[1] + self.a2 * state[0] + self.a3 * v3;
        state[0] = finite(2.0 * v1 - state[0]);
        state[1] = finite(2.0 * v2 - state[1]);
        (v1, v2)
    }
    fn run(&self, state: &mut [f64; 2], v0: f64, mode: u8) -> f64 {
        let (v1, v2) = self.taps(state, v0);
        match mode {
            0 => v2,
            1 => v0 - self.k * v1 - v2,
            _ => self.k * v1,
        }
    }
}

pub(super) struct Resonant {
    mode: u8,
    stages: usize,
    rate: f64,
    cutoff: f64,
    q: f64,
    sections: [Section; 2],
    state: [[[f64; 2]; 2]; 8],
}
impl Resonant {
    pub(super) fn new(shape: f64, rate: u32) -> Self {
        let shape = shape as u8;
        Self {
            mode: shape / 2,
            stages: 1 + usize::from(shape % 2 == 1),
            rate: rate as f64,
            cutoff: f64::NAN,
            q: f64::NAN,
            sections: [Section::default(); 2],
            state: [[[0.0; 2]; 2]; 8],
        }
    }
    pub(super) fn process(&mut self, x: &mut [f64; 8], p: [f64; 6], channels: usize) {
        // Nonlinear ramps between valid endpoints can cross a bound; clamp them.
        let cutoff = p[0].clamp(MIN_CUTOFF, self.rate * 0.45);
        let q = p[1].clamp(MIN_Q, MAX_Q);
        if cutoff != self.cutoff || q != self.q {
            self.cutoff = cutoff;
            self.q = q;
            let g = prewarp(cutoff / self.rate);
            let old = self.sections;
            self.sections = if self.stages == 1 || self.mode == 2 {
                [Section::new(g, q); 2]
            } else {
                [
                    Section::new(g, FIRST_SECTION_Q),
                    Section::new(g, q * SECOND_SECTION_SCALE),
                ]
            };
            if self.mode == 2 {
                for (s, (old, new)) in old.iter().zip(&self.sections).enumerate() {
                    rescale(&mut self.state, |state| &mut state[s], old.k, new.k, 2);
                }
            }
        }
        for (c, v) in x.iter_mut().enumerate().take(channels) {
            for (section, state) in self.sections[..self.stages].iter().zip(&mut self.state[c]) {
                *v = section.run(state, *v, self.mode);
            }
        }
    }
}

/// Shape of an [`EqBand`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EqShape {
    /// A bell: `gain_db` at `frequency_hz`, returning to 0 dB on both sides.
    #[default]
    Peaking,
    /// `gain_db` below `frequency_hz`, half of it in dB at `frequency_hz`.
    LowShelf,
    /// `gain_db` above `frequency_hz`, half of it in dB at `frequency_hz`.
    HighShelf,
}

/// One parametric equalizer band for a bus: a peaking bell or a low or high shelf.
/// Put several in a chain for a multi-band EQ; each slot is one band, so a bus has
/// at most [`super::MAX_EFFECTS`] of them.
///
/// The responses are the audio-EQ-cookbook ones that `Audio::filter` applies
/// offline with `FilterType::Peaking`, `Lowshelf` and `Highshelf` and the same
/// frequency, `q` and gain, computed here by a topology-preserving state-variable
/// section (Simper's form) so frequency, `q` and gain can ramp every sample while
/// the band keeps its state. For a bell, `q` sets the bandwidth (the cookbook's
/// definition, with the gain applied symmetrically in dB); for a shelf it sets the
/// steepness of the transition, 0.7071 being the steepest without overshoot.
///
/// The shape is prepared with the chain: an update cannot change it. A gain of
/// 0 dB passes the signal unchanged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqBand {
    pub shape: EqShape,
    /// 10 Hz..=0.45 × the mixer rate.
    pub frequency_hz: f32,
    /// 0.1..=18.
    pub q: f32,
    /// -24..=24 dB.
    pub gain_db: f32,
}
impl Default for EqBand {
    fn default() -> Self {
        Self {
            shape: EqShape::Peaking,
            frequency_hz: 1000.0,
            q: BUTTERWORTH,
            gain_db: 0.0,
        }
    }
}

const EQ_MIN_Q: f64 = 0.1;
const EQ_MAX_Q: f64 = 18.0;
const EQ_MAX_GAIN_DB: f64 = 24.0;

impl EqBand {
    pub(super) fn shape_code(self) -> f64 {
        match self.shape {
            EqShape::Peaking => 0.0,
            EqShape::LowShelf => 1.0,
            EqShape::HighShelf => 2.0,
        }
    }
    pub(super) fn values(self, rate: u32) -> Result<[f64; 6]> {
        within(
            self.frequency_hz as f64,
            MIN_CUTOFF,
            super::top_frequency(rate),
        )?;
        within(self.q as f64, EQ_MIN_Q, EQ_MAX_Q)?;
        within(self.gain_db as f64, -EQ_MAX_GAIN_DB, EQ_MAX_GAIN_DB)?;
        Ok([
            self.frequency_hz as f64,
            self.q as f64,
            self.gain_db as f64,
            0.0,
            0.0,
            0.0,
        ])
    }
}

pub(super) struct Equalizer {
    shape: u8,
    rate: f64,
    params: [f64; 3],
    section: Section,
    /// Output mix of the input, band and low taps.
    mix: [f64; 3],
    state: [[f64; 2]; 8],
}
impl Equalizer {
    pub(super) fn new(shape: f64, rate: u32) -> Self {
        Self {
            shape: shape as u8,
            rate: rate as f64,
            params: [f64::NAN; 3],
            section: Section::default(),
            mix: [1.0, 0.0, 0.0],
            state: [[0.0; 2]; 8],
        }
    }
    pub(super) fn process(&mut self, x: &mut [f64; 8], p: [f64; 6], channels: usize) {
        // Nonlinear ramps between valid endpoints can cross a bound; clamp them.
        let params = [
            p[0].clamp(MIN_CUTOFF, self.rate * 0.45),
            p[1].clamp(EQ_MIN_Q, EQ_MAX_Q),
            p[2].clamp(-EQ_MAX_GAIN_DB, EQ_MAX_GAIN_DB),
        ];
        if params != self.params {
            self.params = params;
            let [hz, q, gain_db] = params;
            let g = prewarp(hz / self.rate);
            // Amplitude at the half-gain point, as in the cookbook.
            let a = half_db_gain(gain_db);
            let k = 1.0 / q;
            let old = self.section.k;
            (self.section, self.mix) = match self.shape {
                0 => (Section::new(g, q * a), [1.0, (a * a - 1.0) / (q * a), 0.0]),
                1 => (
                    Section::new(g / a.sqrt(), q),
                    [1.0, k * (a - 1.0), a * a - 1.0],
                ),
                _ => {
                    let section = Section::new(g * a.sqrt(), q);
                    // Simper high shelf: a²·v0 + k·a·(1 - a)·v1 + (1 - a²)·v2.
                    (section, [a * a, k * a * (1.0 - a), 1.0 - a * a])
                }
            };
            // A bell's output reads only the band, so both integrators, which grow
            // together with `q` at resonance, are rescaled; a shelf's low output
            // carries its plateau, so only its band integrator is.
            let integrators = if self.shape == 0 { 2 } else { 1 };
            rescale(
                &mut self.state,
                |state| state,
                old,
                self.section.k,
                integrators,
            );
        }
        let [m0, m1, m2] = self.mix;
        for (v, state) in x.iter_mut().zip(&mut self.state).take(channels) {
            let (v1, v2) = self.section.taps(state, *v);
            *v = m0 * *v + m1 * v1 + m2 * v2;
        }
    }
}

/// Sheds a section's stored resonance when its damping `k` grows (its `q` falls),
/// by scaling the first `integrators` (band, then low) by `old / new`: at
/// resonance both grow in proportion to `q`. Without it, the energy a high `q`
/// builds up would reach the output through the larger `k` of a lower `q`: a fast
/// ramp of `q` from 18 to 0.1 on a +24 dB bell at its own frequency would burst
/// to about 150 times its input. A falling `k` needs nothing, since the new,
/// lighter damping lets the state grow at the filter's own pace; scaling up there
/// would amplify the low integrator's plateau instead. A section that has not run
/// (`old` zero) is left alone.
fn rescale<T>(
    states: &mut [T; 8],
    mut section: impl FnMut(&mut T) -> &mut [f64; 2],
    old: f64,
    new: f64,
    integrators: usize,
) {
    if old > 0.0 && old < new {
        let r = old / new;
        for state in states.iter_mut() {
            for v in &mut section(state)[..integrators] {
                *v *= r;
            }
        }
    }
}

/// `tan(π·x)` for `x` = frequency / rate in 0..=0.45, the bilinear prewarp. Taylor
/// series of sine and cosine to the 17th and 18th power with constant coefficients
/// (relative error below 1e-13 over the range), so ramps that recompute it every
/// sample stay cheap and deterministic.
fn prewarp(x: f64) -> f64 {
    const SIN: [f64; 9] = [
        1.0,
        -1.0 / 6.0,
        1.0 / 120.0,
        -1.0 / 5040.0,
        1.0 / 362_880.0,
        -1.0 / 39_916_800.0,
        1.0 / 6_227_020_800.0,
        -1.0 / 1_307_674_368_000.0,
        1.0 / 355_687_428_096_000.0,
    ];
    const COS: [f64; 10] = [
        1.0,
        -1.0 / 2.0,
        1.0 / 24.0,
        -1.0 / 720.0,
        1.0 / 40_320.0,
        -1.0 / 3_628_800.0,
        1.0 / 479_001_600.0,
        -1.0 / 87_178_291_200.0,
        1.0 / 20_922_789_888_000.0,
        -1.0 / 6_402_373_705_728_000.0,
    ];
    let t = PI * x;
    let t2 = t * t;
    let sin = t * SIN.iter().rev().fold(0.0, |acc, &c| acc * t2 + c);
    let cos = COS.iter().rev().fold(0.0, |acc, &c| acc * t2 + c);
    sin / cos
}

/// `10^(db / 40)`, the cookbook amplitude, for `db` in -24..=24: `2^x` by a
/// Horner series with constant coefficients on the fractional part, as
/// [`crate::math::exp2`] computes it but without its divisions.
fn half_db_gain(db: f64) -> f64 {
    let x = db * std::f64::consts::LOG2_10 / 40.0;
    let whole = x.floor();
    let f = (x - whole) * std::f64::consts::LN_2;
    const INVERSE_FACTORIALS: [f64; 19] = {
        let mut table = [1.0f64; 19];
        let mut k = 1;
        while k < 19 {
            table[k] = table[k - 1] / k as f64;
            k += 1;
        }
        table
    };
    let sum = INVERSE_FACTORIALS
        .iter()
        .rev()
        .fold(0.0, |acc, &c| acc * f + c);
    sum * f64::from_bits(((whole as i64 + 1023) as u64) << 52)
}

#[cfg(test)]
mod tests {
    #[test]
    fn half_db_gain_matches_exp2() {
        for i in -2400..=2400 {
            let db = i as f64 / 100.0;
            let want = crate::math::db_to_gain(db / 2.0);
            let got = super::half_db_gain(db);
            assert!((got - want).abs() <= 1e-14 * want, "{db}: {got} vs {want}");
        }
    }
    #[test]
    fn prewarp_matches_tan() {
        for i in 0..=4500 {
            let x = i as f64 / 10_000.0;
            let want = (std::f64::consts::PI * x).tan();
            let got = super::prewarp(x);
            assert!(
                (got - want).abs() <= 1e-13 * want.abs().max(1e-3),
                "{x}: {got} vs {want}"
            );
        }
    }
}

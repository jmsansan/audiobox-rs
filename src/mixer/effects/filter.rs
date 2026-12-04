//! Resonant state-variable bus filters.
use super::{finite, within};
use crate::Result;
use crate::math::{cos_turns, sin_turns};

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
// Butterworth fourth order: section Qs 1/(2 cos(3π/8)) and 1/(2 cos(π/8)).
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
        within(self.cutoff_hz as f64, MIN_CUTOFF, rate as f64 * 0.45)?;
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
    fn run(&self, state: &mut [f64; 2], v0: f64, mode: u8) -> f64 {
        let v3 = v0 - state[1];
        let v1 = self.a1 * state[0] + self.a2 * v3;
        let v2 = state[1] + self.a2 * state[0] + self.a3 * v3;
        state[0] = finite(2.0 * v1 - state[0]);
        state[1] = finite(2.0 * v2 - state[1]);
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
            let turns = cutoff / (2.0 * self.rate);
            let g = sin_turns(turns) / cos_turns(turns);
            self.sections = if self.stages == 1 || self.mode == 2 {
                [Section::new(g, q); 2]
            } else {
                [
                    Section::new(g, FIRST_SECTION_Q),
                    Section::new(g, q * SECOND_SECTION_SCALE),
                ]
            };
        }
        for (c, v) in x.iter_mut().enumerate().take(channels) {
            for (section, state) in self.sections[..self.stages].iter().zip(&mut self.state[c]) {
                *v = section.run(state, *v, self.mode);
            }
        }
    }
}

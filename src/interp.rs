//! Windowed-sinc interpolation tables shared by the mixer's voices and the
//! synthesizer's sampler, built with the crate's own sine so every platform reads
//! identical coefficients.
use crate::math::sin_turns;

/// Taps of the interpolation filter on each side of the position.
pub(crate) const HALF: i64 = 8;
/// Taps of the interpolation filter.
pub(crate) const TAPS: usize = 16;
/// Phases of a table; positions between two phases are interpolated linearly.
pub(crate) const PHASES: usize = 256;

/// Windowed-sinc interpolation filter for one ratio of source to output rate: 16
/// taps, Blackman window, cutoff 0.9 of the lower Nyquist frequency, 256 phases
/// interpolated linearly. Built with the crate's own sine, so it is identical on
/// every platform.
#[derive(Debug)]
pub(crate) struct SincTable {
    pub(crate) rows: Vec<[f64; TAPS]>,
}
impl SincTable {
    pub(crate) fn new(ratio: f64) -> Self {
        let cutoff = 0.9 / ratio.max(1.0);
        let rows = (0..=PHASES)
            .map(|p| {
                let frac = p as f64 / PHASES as f64;
                let mut row = [0.0; TAPS];
                for (k, tap) in row.iter_mut().enumerate() {
                    let x = (k as i64 - HALF + 1) as f64 - frac;
                    let y = cutoff * x;
                    let sinc = if y == 0.0 {
                        1.0
                    } else {
                        sin_turns(y / 2.0) / (std::f64::consts::PI * y)
                    };
                    let w = x / HALF as f64;
                    let window = if w.abs() >= 1.0 {
                        0.0
                    } else {
                        0.42 + 0.5 * sin_turns(w / 2.0 + 0.25) + 0.08 * sin_turns(w + 0.25)
                    };
                    *tap = cutoff * sinc * window;
                }
                let sum: f64 = row.iter().sum();
                row.map(|t| t / sum)
            })
            .collect();
        Self { rows }
    }
    /// The 16 coefficients for a fractional position `frac` in 0..1, taps
    /// `index - 7 ..= index + 8` around the frame `index` before the position.
    pub(crate) fn coefficients(&self, frac: f64) -> [f64; TAPS] {
        let scaled = frac * PHASES as f64;
        let p = (scaled as usize).min(PHASES - 1);
        let t = scaled - p as f64;
        let (a, b) = (&self.rows[p], &self.rows[p + 1]);
        let mut out = [0.0; TAPS];
        for (k, h) in out.iter_mut().enumerate() {
            *h = a[k] + (b[k] - a[k]) * t;
        }
        out
    }
}

/// Ratios of the interpolation tables shared by voices whose playback speed differs
/// from 1. Each covers speeds up to its ratio of source to output frames.
pub(crate) const BANK: [f64; 9] = [1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0, 6.0, 8.0];

/// Interpolation tables for changing playback speeds, built once before rendering,
/// since a render callback cannot build tables. A voice uses the table of the
/// smallest ratio at or above its current one, whose cutoff is low enough not to
/// alias.
#[derive(Debug)]
pub(crate) struct SincBank {
    pub(crate) tables: Vec<SincTable>,
}
impl SincBank {
    pub(crate) fn new() -> Self {
        Self {
            tables: BANK.iter().map(|&ratio| SincTable::new(ratio)).collect(),
        }
    }
    pub(crate) fn index(ratio: f64) -> usize {
        BANK.iter()
            .position(|&r| ratio <= r)
            .unwrap_or(BANK.len() - 1)
    }
}

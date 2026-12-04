//! Keyable gate and downward expander.
use super::super::BusId;
use super::within;
use crate::Result;
use crate::math::{db_to_gain, exp, exp2, log2};

/// Time constant of the detector's fall, in seconds.
pub(super) const DETECTOR_FALL: f64 = 0.010;
/// Detector level (-200 dBFS) under which the key counts as silent: far below the
/// lowest threshold, it ends the decay before it reaches subnormal numbers, where
/// a ratio near 1 would hold the expander short of its floor indefinitely.
const DETECTOR_SILENCE: f64 = 1e-10;

/// A gate and downward expander for a bus, keyed from its own input or from
/// another named bus's output like [`super::Compressor`].
///
/// The detector follows the linked peak of the key (the louder channel): it rises
/// at once and falls with a 10 ms time constant ([`GATE_DETECTOR_FALL_MS`]). The
/// gate opens when the detector rises above `threshold_db` and stays open while it
/// is at or above `threshold_db - hysteresis_db`. Once it falls below that, the
/// gate holds open for `hold_ms`, then closes. While closed, the gain is that of a
/// downward expander below the closing level: `ratio - 1` dB of reduction for each
/// dB the detector is under it, never below `range_db`. `ratio` 100 behaves as a
/// hard gate; `ratio` 1 leaves the signal unchanged.
///
/// The applied gain moves towards its target with exponential time constants (63.2%
/// after one): `attack_ms` while opening, `release_ms` while closing. Zero is
/// instantaneous, and an instantaneous jump is an intentional click. One gain is
/// applied to every channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gate {
    /// Opening level, -96..=0 dBFS.
    pub threshold_db: f32,
    /// How far below the threshold the detector must fall to start closing,
    /// 0..=24 dB.
    pub hysteresis_db: f32,
    /// Gain when fully closed, -96..=0 dB.
    pub range_db: f32,
    /// Expansion ratio below the closing level, 1..=100.
    pub ratio: f32,
    /// 0..=500 ms.
    pub attack_ms: f32,
    /// 0..=5000 ms.
    pub hold_ms: f32,
    /// 0..=5000 ms.
    pub release_ms: f32,
    /// `None` detects this effect's input; otherwise another named bus, after its
    /// effects, gain and pause fade.
    pub sidechain: Option<BusId>,
}
impl Default for Gate {
    fn default() -> Self {
        Self {
            threshold_db: -40.0,
            hysteresis_db: 6.0,
            range_db: -80.0,
            ratio: 100.0,
            attack_ms: 0.5,
            hold_ms: 20.0,
            release_ms: 60.0,
            sidechain: None,
        }
    }
}

/// The gate detector's fall time constant, in milliseconds.
pub const GATE_DETECTOR_FALL_MS: f64 = DETECTOR_FALL * 1000.0;

impl Gate {
    pub(super) fn values(self) -> Result<[f64; 8]> {
        for (v, lo, hi) in [
            (self.threshold_db, -96.0, 0.0),
            (self.hysteresis_db, 0.0, 24.0),
            (self.range_db, -96.0, 0.0),
            (self.ratio, 1.0, 100.0),
            (self.attack_ms, 0.0, 500.0),
            (self.hold_ms, 0.0, 5000.0),
            (self.release_ms, 0.0, 5000.0),
        ] {
            within(v as f64, lo, hi)?;
        }
        Ok([
            self.threshold_db as f64,
            self.hysteresis_db as f64,
            self.range_db as f64,
            self.ratio as f64,
            self.attack_ms as f64,
            self.hold_ms as f64,
            self.release_ms as f64,
            0.0,
        ])
    }
}

/// Recomputes `output` from `input` only when the input changes.
struct Cached<const N: usize> {
    input: [f64; N],
    output: f64,
}
impl<const N: usize> Cached<N> {
    fn new() -> Self {
        Self {
            input: [f64::NAN; N],
            output: 0.0,
        }
    }
    fn get(&mut self, input: [f64; N], compute: impl FnOnce([f64; N]) -> f64) -> f64 {
        if self.input != input {
            self.input = input;
            self.output = compute(input);
        }
        self.output
    }
}

pub(super) struct GateState {
    rate: f64,
    fall: f64,
    detector: f64,
    open: bool,
    hold: f64,
    gain: f64,
    open_level: Cached<1>,
    close_level: Cached<2>,
    floor: Cached<1>,
    /// Detector level under which the expander's gain is at the floor.
    knee: Cached<3>,
    attack: Cached<1>,
    release: Cached<1>,
}
impl GateState {
    pub(super) fn new(rate: u32) -> Self {
        let rate = rate as f64;
        Self {
            rate,
            fall: exp(-1.0 / (DETECTOR_FALL * rate)),
            detector: 0.0,
            open: false,
            hold: 0.0,
            gain: f64::NAN,
            open_level: Cached::new(),
            close_level: Cached::new(),
            floor: Cached::new(),
            knee: Cached::new(),
            attack: Cached::new(),
            release: Cached::new(),
        }
    }
    /// Returns the gain for this frame from the key's linked peak.
    pub(super) fn gain(&mut self, peak: f64, p: [f64; 8]) -> f64 {
        // Nonlinear ramps between valid endpoints can cross a bound; clamp them.
        let threshold = p[0].clamp(-96.0, 0.0);
        let hysteresis = p[1].clamp(0.0, 24.0);
        let range = p[2].clamp(-96.0, 0.0);
        let ratio = p[3].clamp(1.0, 100.0);
        let hold_frames = p[5].clamp(0.0, 5000.0) * self.rate / 1000.0;

        self.detector = peak.max(self.detector * self.fall);
        if self.detector < DETECTOR_SILENCE {
            self.detector = 0.0;
        }
        let open_level = self.open_level.get([threshold], |[t]| db_to_gain(t));
        let close_level = self
            .close_level
            .get([threshold, hysteresis], |[t, h]| db_to_gain(t - h));
        if self.detector > open_level {
            self.open = true;
        }
        if self.open {
            if self.detector >= close_level {
                self.hold = 0.0;
            } else {
                self.hold += 1.0;
                if self.hold > hold_frames {
                    self.open = false;
                }
            }
        }
        let floor = self.floor.get([range], |[r]| db_to_gain(r));
        let target = if self.open || ratio == 1.0 {
            1.0
        } else {
            // Below `knee` the expander is at the floor; skip its logarithm there.
            let knee = self
                .knee
                .get([threshold - hysteresis, range, ratio], |[c, r, k]| {
                    db_to_gain(c + r / (k - 1.0))
                });
            if self.detector <= knee {
                floor
            } else if self.detector >= close_level {
                1.0
            } else {
                exp2(log2(self.detector / close_level) * (ratio - 1.0)).max(floor)
            }
        };
        let coefficient = |ms: f64, rate: f64| {
            if ms <= 0.0 {
                0.0
            } else {
                exp(-1000.0 / (ms * rate))
            }
        };
        let rate = self.rate;
        let a = if target > self.gain {
            self.attack
                .get([p[4].clamp(0.0, 500.0)], |[ms]| coefficient(ms, rate))
        } else {
            self.release
                .get([p[6].clamp(0.0, 5000.0)], |[ms]| coefficient(ms, rate))
        };
        self.gain = if self.gain.is_nan() {
            target
        } else {
            target + (self.gain - target) * a
        };
        self.gain
    }
}

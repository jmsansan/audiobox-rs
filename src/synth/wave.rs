use std::str::FromStr;

use crate::{Error, Result};

/// Pulse duty cycle: the fraction of each period spent high.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Duty {
    /// 12.5%.
    Eighth,
    /// 25%.
    Quarter,
    /// 50%, a square wave.
    #[default]
    Half,
    /// 75%. Sounds like 25% inverted.
    ThreeQuarters,
}
impl Duty {
    pub fn fraction(self) -> f64 {
        match self {
            Self::Eighth => 0.125,
            Self::Quarter => 0.25,
            Self::Half => 0.5,
            Self::ThreeQuarters => 0.75,
        }
    }
}
impl FromStr for Duty {
    type Err = Error;
    /// Accepts the percentages `12.5`, `25`, `50` and `75`.
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "12.5" | "12" => Ok(Self::Eighth),
            "25" => Ok(Self::Quarter),
            "50" => Ok(Self::Half),
            "75" => Ok(Self::ThreeQuarters),
            _ => Err(Error::invalid(format!(
                "Duty must be 12.5, 25, 50 or 75, not {s}"
            ))),
        }
    }
}

/// Feedback tap of the noise generator's 15-bit linear-feedback shift register.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum NoiseMode {
    /// Taps bits 0 and 1: a 32,767-step sequence that sounds like hiss.
    #[default]
    Long,
    /// Taps bits 0 and 6: a 93-step sequence with a metallic, pitched tone.
    Short,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Waveform {
    Pulse(Duty),
    Triangle,
    Sawtooth,
    /// Noise clocked at 93 times the note's frequency, so the short mode's
    /// 93-step period sounds at the note's pitch.
    Noise(NoiseMode),
}
impl Default for Waveform {
    fn default() -> Self {
        Self::Pulse(Duty::Half)
    }
}

/// How oscillators treat harmonics above the Nyquist frequency.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Aliasing {
    /// PolyBLEP steps for pulse and sawtooth, PolyBLAMP corners for triangle, and
    /// noise averaged over each sample. Aliases are strongly reduced, not removed.
    #[default]
    BandLimited,
    /// Raw waveforms sampled at each frame. Harsh, aliased "period" sound.
    Naive,
}

/// Linear-feedback shift register of 15 bits, starting at 1.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Lfsr {
    state: u16,
    mode: NoiseMode,
}
impl Lfsr {
    pub fn new(mode: NoiseMode) -> Self {
        Self { state: 1, mode }
    }
    pub fn mode(&self) -> NoiseMode {
        self.mode
    }
    /// Changes the tap. The register restarts at 1, so the short mode always runs its 93-step cycle.
    pub fn set_mode(&mut self, mode: NoiseMode) {
        if mode != self.mode {
            *self = Self::new(mode);
        }
    }
    pub fn state(&self) -> u16 {
        self.state
    }
    /// +1 while bit 0 is clear, otherwise -1.
    pub fn output(&self) -> f64 {
        if self.state & 1 == 0 { 1.0 } else { -1.0 }
    }
    pub fn step(&mut self) {
        let tap = match self.mode {
            NoiseMode::Long => 1,
            NoiseMode::Short => 6,
        };
        let feedback = (self.state ^ (self.state >> tap)) & 1;
        self.state = (self.state >> 1) | (feedback << 14);
    }
}

const ONE: u64 = 1 << 32;
const FRACTION: u64 = ONE - 1;

/// A phase-continuous oscillator. Changing the waveform or frequency between
/// samples keeps the phase, so note changes do not click.
///
/// The phase is a 32.32 fixed-point accumulator and every sample is computed with
/// basic IEEE arithmetic only, so the output is identical on every platform.
#[derive(Clone, Debug)]
pub struct Oscillator {
    phase: u64,
    lfsr: Lfsr,
    aliasing: Aliasing,
    /// The last width of [`Oscillator::next_moving_pulse`], NaN before the first.
    width: f64,
    /// The phase increment, in turns, that led to the current phase in
    /// [`Oscillator::next_moving_pulse`], NaN before the first sample.
    advanced: f64,
    /// The last tone increment, for [`Oscillator::wrap`].
    increment: u64,
    /// The after-lobe of a hard-sync reset, due on the next synced sample.
    pending: f64,
}
impl Oscillator {
    pub(super) fn phase_offset(&mut self, turns: f64) {
        self.phase = ((turns - turns.floor()) * ONE as f64).round() as u64 & FRACTION;
    }
    pub fn new(aliasing: Aliasing) -> Self {
        Self {
            phase: 0,
            lfsr: Lfsr::new(NoiseMode::Long),
            aliasing,
            width: f64::NAN,
            advanced: f64::NAN,
            increment: 0,
            pending: 0.0,
        }
    }
    /// Returns the sample at the current phase, in -1..=1 for naive waveforms, then
    /// advances by one frame. `frequency` is clamped to 0..=sample_rate / 2.
    pub fn next(&mut self, waveform: Waveform, frequency: f64, sample_rate: u32) -> f64 {
        match waveform {
            Waveform::Pulse(duty) => {
                self.tone(Shape::Pulse(duty.fraction()), frequency, sample_rate)
            }
            Waveform::Triangle => self.tone(Shape::Triangle, frequency, sample_rate),
            Waveform::Sawtooth => self.tone(Shape::Sawtooth, frequency, sample_rate),
            Waveform::Noise(mode) => {
                let rate = sample_rate.max(1) as f64;
                self.lfsr.set_mode(mode);
                let increment =
                    (clamp_frequency(frequency, rate) * 93.0 / rate * ONE as f64).round() as u64;
                self.noise(increment)
            }
        }
    }
    /// Like [`Oscillator::next`] for a pulse of any duty, clamped to 0.01..=0.99.
    /// The four [`Duty`] values give the same samples as [`Waveform::Pulse`].
    pub fn next_pulse(&mut self, duty: f64, frequency: f64, sample_rate: u32) -> f64 {
        let duty = if duty.is_finite() {
            duty.clamp(0.01, 0.99)
        } else {
            0.5
        };
        self.tone(Shape::Pulse(duty), frequency, sample_rate)
    }
    /// A band-limited pulse whose width may move every sample (#121). The width
    /// follows `width` (clamped to 0.01..=0.99), but holds while the falling edge
    /// is within two phase increments of the phase, and elsewhere moves per
    /// sample at most half of both the increment that led to this sample and
    /// the next one. So the edge never crosses backwards, and every crossing
    /// happens at a fixed width, at the phase's own speed: both PolyBLEP lobes
    /// of both edges use the exact increments around the crossing, through
    /// width and pitch jumps alike. A fast sweep on a low note is slowed; above
    /// a quarter of the sample rate the edge zone covers the whole period and
    /// the width holds. At a constant width and pitch it gives the same
    /// samples as [`Oscillator::next_pulse`].
    pub(super) fn next_moving_pulse(
        &mut self,
        width: f64,
        frequency: f64,
        sample_rate: u32,
    ) -> f64 {
        let target = if width.is_finite() {
            width.clamp(0.01, 0.99)
        } else {
            0.5
        };
        let rate = sample_rate.max(1) as f64;
        let increment = (clamp_frequency(frequency, rate) / rate * ONE as f64).round() as u64;
        let dt = increment as f64 / ONE as f64;
        let advanced = if self.advanced.is_nan() {
            dt
        } else {
            self.advanced
        };
        let t = (self.phase & FRACTION) as f64 / ONE as f64;
        let d = if self.width.is_nan() {
            target
        } else {
            // The width holds while the falling edge is within two increments
            // of the phase, so every crossing happens at a fixed width and
            // exactly the phase's speed. Elsewhere it moves at most half of
            // either increment, so it cannot reach the edge zone's inner part
            // or cross the phase.
            let u = wrap(t - self.width);
            if u >= 1.0 - 2.0 * dt || u < 2.0 * advanced {
                self.width
            } else {
                let limit = advanced.min(dt) * 0.5;
                self.width + (target - self.width).clamp(-limit, limit)
            }
        };
        self.width = d;
        self.advanced = dt;
        self.phase = (self.phase & FRACTION) + increment;
        self.increment = increment;
        let mut value = if t < d { 1.0 } else { -1.0 };
        if self.aliasing == Aliasing::BandLimited {
            value += edge_residual(t, advanced, dt) - edge_residual(wrap(t - d), advanced, dt);
        }
        value
    }
    /// Whether the last tone sample's interval wrapped the phase, and if so the
    /// part of the interval left after the wrap, 0..1: the master's clock for
    /// [`Oscillator::next_synced`].
    pub(super) fn wrap(&self) -> Option<f64> {
        (self.phase >= ONE && self.increment > 0)
            .then(|| (self.phase & FRACTION) as f64 / self.increment as f64)
    }
    /// A hard-synced slave (#127): pulse (of `duty`), saw or triangle, whose
    /// phase restarts at zero when `reset` is `Some(after)`, `after` of the
    /// coming interval before the next sample. Every discontinuity in the
    /// interval, the slave's own edges and corners before and after the reset
    /// and the reset's jump in value and slope, is located in the fixed-point
    /// phase, so boundary cases are decided exactly, and band-limited with a
    /// PolyBLEP (steps) or PolyBLAMP (corners): one lobe on this sample, the
    /// other deferred to the next, both at the interval's own increment. So an
    /// edge the reset pre-empts is never corrected, an edge that coincides with
    /// the reset is corrected once, and a pitch change between samples cannot
    /// split a lobe pair. `width`, when given, replaces a pulse's duty (clamped
    /// to 0.01..=0.99); a change takes effect at the next reset, the start of a
    /// cycle, so it never moves an edge across the phase.
    pub(super) fn next_synced(
        &mut self,
        waveform: Waveform,
        width: Option<f64>,
        frequency: f64,
        sample_rate: u32,
        reset: Option<f64>,
    ) -> f64 {
        let duty = match waveform {
            Waveform::Pulse(duty) => width
                .filter(|w| w.is_finite())
                .map_or(duty.fraction(), |w| w.clamp(0.01, 0.99)),
            _ => 0.5,
        };
        if self.width.is_nan() {
            self.width = duty;
        }
        let shape = |width: f64| match waveform {
            Waveform::Pulse(_) => Shape::Pulse(width),
            Waveform::Triangle => Shape::Triangle,
            _ => Shape::Sawtooth,
        };
        let current = shape(self.width);
        let rate = sample_rate.max(1) as f64;
        let increment = (clamp_frequency(frequency, rate) / rate * ONE as f64).round() as u64;
        let dt = increment as f64 / ONE as f64;
        let start = self.phase & FRACTION;
        let end = start + increment;
        self.increment = increment;
        let mut value = right_value(current, start, dt).0 + self.pending;
        // Lobes on this sample and on the next.
        let (mut now, mut next) = (0.0, 0.0);
        // The slave's own discontinuities at phases in (from, to], or
        // (from, to) when `open`, reached `offset` phase units into the interval.
        let natural = |shape: Shape,
                       from: u64,
                       to: u64,
                       open: bool,
                       offset: u64,
                       now: &mut f64,
                       next: &mut f64| {
            for (at, step, slope) in edges(shape, dt) {
                if at > from && (at < to || (!open && at == to)) {
                    let after = 1.0 - (offset + at - from) as f64 / increment as f64;
                    lobes(after, step, slope, now, next);
                }
            }
        };
        if let Some(after) = reset {
            let cut = start + ((1.0 - after.clamp(0.0, 1.0)) * increment as f64).round() as u64;
            natural(current, start, cut, true, 0, &mut now, &mut next);
            // The value and slope just before the reset: the limit from below,
            // or the sample's own when the phase has not moved.
            let (left, left_slope) = if cut == start {
                right_value(current, start, dt)
            } else {
                left_limit(current, if cut > ONE { cut - ONE } else { cut }, dt)
            };
            // The width changes at the start of a cycle.
            self.width = duty;
            let restarted = shape(duty);
            let (zero, zero_slope) = right_value(restarted, 0, dt);
            let after = if increment == 0 {
                after.clamp(0.0, 1.0)
            } else {
                (end - cut) as f64 / increment as f64
            };
            // A reset at the sample itself: a naive slave already sounds the
            // restarted cycle (a band-limited one sits at the step's midpoint).
            if after >= 1.0 && self.aliasing == Aliasing::Naive {
                value = zero;
            }
            lobes(
                after,
                zero - left,
                zero_slope - left_slope,
                &mut now,
                &mut next,
            );
            natural(
                restarted,
                0,
                end - cut,
                false,
                cut - start,
                &mut now,
                &mut next,
            );
            self.phase = end - cut;
        } else {
            natural(current, start, end, false, 0, &mut now, &mut next);
            self.phase = end;
        }
        if self.aliasing == Aliasing::BandLimited {
            value += now;
            self.pending = next;
        } else {
            self.pending = 0.0;
        }
        value
    }
    /// Separate fixed register clock for opt-in period-table noise.
    pub(super) fn clocked_noise(&mut self, mode: NoiseMode, clock: f64, sample_rate: u32) -> f64 {
        self.lfsr.set_mode(mode);
        let increment = (clock / sample_rate as f64 * ONE as f64).round() as u64;
        self.noise(increment)
    }
    /// Returns the current phase in turns, then advances by one frame as a tone
    /// would, so [`Oscillator::wrap`] reports the interval for a synced
    /// oscillator. For sources that read their own tables, such as a morph table.
    pub(super) fn advance(&mut self, frequency: f64, sample_rate: u32) -> f64 {
        let rate = sample_rate.max(1) as f64;
        let increment = (clamp_frequency(frequency, rate) / rate * ONE as f64).round() as u64;
        let t = (self.phase & FRACTION) as f64 / ONE as f64;
        self.phase = (self.phase & FRACTION) + increment;
        self.increment = increment;
        t
    }
    fn tone(&mut self, shape: Shape, frequency: f64, sample_rate: u32) -> f64 {
        let rate = sample_rate.max(1) as f64;
        let increment = (clamp_frequency(frequency, rate) / rate * ONE as f64).round() as u64;
        let t = (self.phase & FRACTION) as f64 / ONE as f64;
        let dt = increment as f64 / ONE as f64;
        self.phase = (self.phase & FRACTION) + increment;
        self.increment = increment;
        let band_limited = self.aliasing == Aliasing::BandLimited && dt > 0.0;
        match shape {
            Shape::Pulse(d) => {
                let mut value = if t < d { 1.0 } else { -1.0 };
                if band_limited {
                    value += poly_blep(t, dt) - poly_blep(wrap(t - d), dt);
                }
                value
            }
            Shape::Sawtooth => {
                let mut value = 2.0 * t - 1.0;
                if band_limited {
                    value -= poly_blep(t, dt);
                }
                value
            }
            Shape::Triangle => {
                let mut value = if t < 0.5 {
                    4.0 * t - 1.0
                } else {
                    3.0 - 4.0 * t
                };
                if band_limited {
                    value += 8.0 * dt * (poly_blamp(t, dt) - poly_blamp(wrap(t - 0.5), dt));
                }
                value
            }
        }
    }
    fn noise(&mut self, increment: u64) -> f64 {
        let start = self.phase & FRACTION;
        let end = start + increment;
        let steps = end >> 32;
        let value = if self.aliasing == Aliasing::Naive || increment == 0 {
            let value = self.lfsr.output();
            for _ in 0..steps {
                self.lfsr.step();
            }
            value
        } else {
            let mut sum = self.lfsr.output() * (end.min(ONE) - start) as f64;
            for k in 1..=steps {
                self.lfsr.step();
                let from = k * ONE;
                sum += self.lfsr.output() * (end.min(from + ONE) - from) as f64;
            }
            sum / increment as f64
        };
        self.phase = end & FRACTION;
        value
    }
}

#[derive(Clone, Copy)]
enum Shape {
    Pulse(f64),
    Triangle,
    Sawtooth,
}

/// The discontinuities of `shape` at fixed-point phases in (0, 2), in order:
/// the phase, the step in value and the change of slope (per sample, at
/// increment `dt`).
fn edges(shape: Shape, dt: f64) -> [(u64, f64, f64); 3] {
    let never = (u64::MAX, 0.0, 0.0);
    match shape {
        Shape::Pulse(d) => {
            let d = pulse_edge(d);
            [(d, -2.0, 0.0), (ONE, 2.0, 0.0), (ONE + d, -2.0, 0.0)]
        }
        Shape::Sawtooth => [(ONE, -2.0, 0.0), never, never],
        Shape::Triangle => [
            (ONE / 2, 0.0, -8.0 * dt),
            (ONE, 0.0, 8.0 * dt),
            (ONE + ONE / 2, 0.0, -8.0 * dt),
        ],
    }
}

/// A pulse's falling edge as a fixed-point phase.
fn pulse_edge(d: f64) -> u64 {
    (d * ONE as f64).round() as u64
}

/// The value and slope (per sample) of `shape` approaching the fixed-point
/// phase `t` in 1..=ONE from below.
fn left_limit(shape: Shape, t: u64, dt: f64) -> (f64, f64) {
    let x = t as f64 / ONE as f64;
    match shape {
        Shape::Pulse(d) => (if t <= pulse_edge(d) { 1.0 } else { -1.0 }, 0.0),
        Shape::Sawtooth => (2.0 * x - 1.0, 2.0 * dt),
        Shape::Triangle => {
            if t <= ONE / 2 {
                (4.0 * x - 1.0, 4.0 * dt)
            } else {
                (3.0 - 4.0 * x, -4.0 * dt)
            }
        }
    }
}

/// The value and slope (per sample) of `shape` at, and just after, the
/// fixed-point phase `t` in 0..ONE: an edge at `t` has already happened.
fn right_value(shape: Shape, t: u64, dt: f64) -> (f64, f64) {
    let x = t as f64 / ONE as f64;
    match shape {
        Shape::Pulse(d) => (if t < pulse_edge(d) { 1.0 } else { -1.0 }, 0.0),
        Shape::Sawtooth => (2.0 * x - 1.0, 2.0 * dt),
        Shape::Triangle => {
            if t < ONE / 2 {
                (4.0 * x - 1.0, 4.0 * dt)
            } else {
                (3.0 - 4.0 * x, -4.0 * dt)
            }
        }
    }
}

/// Adds the PolyBLEP lobes of a `step` and the PolyBLAMP lobes of a change of
/// `slope` (per sample) happening `after` of an interval before its end: one
/// on the sample that starts the interval, one on the sample that ends it.
fn lobes(after: f64, step: f64, slope: f64, now: &mut f64, next: &mut f64) {
    let after = after.clamp(0.0, 1.0);
    let before = 1.0 - after;
    *now += step * 0.5 * after * after + slope * after * after * after / 6.0;
    *next += -step * 0.5 * before * before + slope * before * before * before / 6.0;
}

fn clamp_frequency(frequency: f64, rate: f64) -> f64 {
    if frequency.is_finite() {
        frequency.clamp(0.0, rate / 2.0)
    } else {
        0.0
    }
}

fn wrap(t: f64) -> f64 {
    if t < 0.0 { t + 1.0 } else { t }
}

/// Residual of a band-limited step of height 2, for a phase `t` near the step at 0.
fn poly_blep(t: f64, dt: f64) -> f64 {
    if t < dt {
        let x = t / dt;
        2.0 * x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + 2.0 * x + 1.0
    } else {
        0.0
    }
}

/// [`poly_blep`] for an edge that crossed at speed `behind` and will cross at
/// speed `ahead` (turns per sample, each up to 0.75), at phase `u` from the edge.
/// The two lobes add where they overlap, so the result stays continuous near
/// Nyquist. With equal speeds up to 0.5 it equals [`poly_blep`].
fn edge_residual(u: f64, behind: f64, ahead: f64) -> f64 {
    let mut residual = 0.0;
    if u < behind {
        let x = u / behind;
        residual += 2.0 * x - x * x - 1.0;
    }
    if u > 1.0 - ahead {
        let x = (u - 1.0) / ahead;
        residual += x * x + 2.0 * x + 1.0;
    }
    residual
}

/// Residual of a band-limited corner whose slope rises by one unit per sample,
/// for a phase `t` near the corner at 0: the integral of the PolyBLEP residual.
fn poly_blamp(t: f64, dt: f64) -> f64 {
    let x = if t < dt {
        1.0 - t / dt
    } else if t > 1.0 - dt {
        1.0 - (1.0 - t) / dt
    } else {
        return 0.0;
    };
    x * x * x / 6.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The largest change between adjacent samples. A PolyBLEP edge of height
    /// 2 changes by at most 1.5 per sample; an unsmoothed one by 2.
    fn largest_step(samples: &[f64]) -> f64 {
        samples
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f64::max)
    }
    /// Renders a moving pulse at a 1 Hz rate, so frequencies are turns per
    /// sample, from per-sample (width, frequency) pairs.
    fn moving(plan: impl Iterator<Item = (f64, f64)>) -> Vec<f64> {
        moving_with(Aliasing::BandLimited, plan)
    }
    fn moving_with(aliasing: Aliasing, plan: impl Iterator<Item = (f64, f64)>) -> Vec<f64> {
        let mut osc = Oscillator::new(aliasing);
        // A sample rate of 2^20 keeps the frequency resolution fine.
        let rate = 1 << 20;
        plan.map(|(w, f)| osc.next_moving_pulse(w, f * rate as f64, rate))
            .collect()
    }

    #[test]
    fn edge_residual_is_continuous_and_matches_poly_blep() {
        for (behind, ahead) in [
            (0.1, 0.1),
            (0.3, 0.6),
            (0.5, 0.5),
            (0.75, 0.75),
            (0.75, 0.25),
        ] {
            let step = 1e-6;
            let mut u = step;
            let mut previous = edge_residual(u, behind, ahead);
            while u < 1.0 - step {
                u += step;
                let value = edge_residual(u, behind, ahead);
                assert!(
                    (value - previous).abs() < 1e-4,
                    "{behind}/{ahead} at {u}: {previous} -> {value}"
                );
                previous = value;
            }
            // At the edge it cancels the naive step of 2 from both sides.
            assert!((edge_residual(1e-12, behind, ahead) + 1.0).abs() < 1e-6);
            assert!((edge_residual(1.0 - 1e-12, behind, ahead) - 1.0).abs() < 1e-6);
        }
        for dt in [0.01, 0.2, 0.5] {
            for i in 0..1000 {
                let u = i as f64 / 1000.0;
                assert_eq!(
                    edge_residual(u, dt, dt).to_bits(),
                    poly_blep(u, dt).to_bits()
                );
            }
        }
    }

    #[test]
    fn moving_edges_stay_smoothed_through_width_and_pitch_jumps() {
        let cases: [(&str, Vec<(f64, f64)>); 5] = [
            // Width steps across the whole range, first sample included.
            (
                "width steps",
                (0..20_000)
                    .map(|n| (if (n / 1500) % 2 == 0 { 0.01 } else { 0.99 }, 0.0071))
                    .collect(),
            ),
            // Pitch jumps up with a width jump at the same sample, and back,
            // every 97 samples so they land at every phase of the edge.
            (
                "pitch and width jumps",
                (0..20_000)
                    .map(|n| {
                        if (n / 97) % 2 == 0 {
                            (0.2, 0.0043)
                        } else {
                            (0.8, 0.091)
                        }
                    })
                    .collect(),
            ),
            // A fast LFO beyond the clamp range: entering and leaving the clamp.
            (
                "clamped sweep",
                (0..20_000)
                    .map(|n| (0.5 + 0.8 * (n as f64 * 0.003).sin(), 0.0057))
                    .collect(),
            ),
            // A glide up and down with a width LFO.
            (
                "glide",
                (0..20_000)
                    .map(|n| {
                        let f = 0.001 + 0.05 * (n as f64 / 20_000.0 * std::f64::consts::PI).sin();
                        (0.5 + 0.4 * (n as f64 * 0.01).sin(), f)
                    })
                    .collect(),
            ),
            // Vibrato and a width LFO together.
            (
                "vibrato",
                (0..20_000)
                    .map(|n| {
                        let f = 0.02 * (1.0 + 0.3 * (n as f64 * 0.02).sin());
                        (0.5 + 0.45 * (n as f64 * 0.013).cos(), f)
                    })
                    .collect(),
            ),
        ];
        for (name, plan) in cases {
            let samples = moving(plan.into_iter());
            assert!(
                samples
                    .iter()
                    .all(|s| s.is_finite() && s.abs() <= 1.0 + 1e-9),
                "{name}"
            );
            let step = largest_step(&samples);
            assert!(step <= 1.5 + 1e-9, "{name}: {step}");
        }
    }

    #[test]
    fn arbitrary_width_and_pitch_changes_never_leave_an_unsmoothed_step() {
        // The review's case: a width held, then two jumps right at an edge.
        let plan = [0.25, 0.25, 0.25, 0.25, 0.5, 0.1, 0.1, 0.1, 0.1];
        let samples = moving(plan.iter().map(|&w| (w, 1.0 / 16.0)));
        assert!(largest_step(&samples) <= 1.5 + 1e-9, "{samples:?}");
        // Random targets every sample and random pitch jumps, from many starts.
        let mut state = 0x9e37_79b9u32;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as f64 / u32::MAX as f64
        };
        for _ in 0..50 {
            let mut f = 0.002 + 0.018 * random();
            let plan: Vec<(f64, f64)> = (0..4000)
                .map(|_| {
                    if random() < 0.01 {
                        f = 0.002 + 0.018 * random();
                    }
                    (0.05 + 0.9 * random(), f)
                })
                .collect();
            let samples = moving(plan.iter().copied());
            assert!(
                samples
                    .iter()
                    .all(|s| s.is_finite() && s.abs() <= 1.0 + 1e-9)
            );
            let step = largest_step(&samples);
            assert!(step <= 1.5 + 1e-9, "{step}");
            // Corrections only next to an actual edge: the naive pulse, with the
            // same widths, changes sign on one side of every corrected sample.
            // This holds here because the edges are several samples apart
            // (increments up to 0.02, widths 5..95%); an interval crossing both
            // edges corrects a sample without a sign change. The first sample
            // is skipped: like every oscillator, it treats the phase as already
            // moving at the current increment.
            let naive = moving_with(Aliasing::Naive, plan.iter().copied());
            for n in 1..naive.len() - 1 {
                if (samples[n] - naive[n]).abs() > 1e-12 {
                    assert!(
                        naive[n - 1] != naive[n] || naive[n] != naive[n + 1],
                        "a correction away from any edge at {n}"
                    );
                }
            }
        }
    }

    /// A master saw at `master` turns per sample and a synced slave of
    /// `waveform` at `slave`, at a 2^20 Hz rate.
    fn synced(
        aliasing: Aliasing,
        waveform: Waveform,
        master: f64,
        slave: f64,
        n: usize,
    ) -> Vec<f64> {
        let rate = 1u32 << 20;
        let (mut m, mut s) = (Oscillator::new(aliasing), Oscillator::new(aliasing));
        (0..n)
            .map(|_| {
                m.next(Waveform::Sawtooth, master * rate as f64, rate);
                s.next_synced(waveform, None, slave * rate as f64, rate, m.wrap())
            })
            .collect()
    }
    #[test]
    fn a_synced_slave_restarts_at_the_masters_period() {
        // A master period of exactly 64 samples: after the first cycle the
        // slave repeats every 64 samples, whatever its own frequency.
        for waveform in [
            Waveform::Sawtooth,
            Waveform::Triangle,
            Waveform::Pulse(Duty::Quarter),
        ] {
            for slave in [0.037, 0.1, 0.23] {
                let x = synced(Aliasing::BandLimited, waveform, 1.0 / 64.0, slave, 1024);
                for n in 130..1024 - 64 {
                    assert!(
                        (x[n + 64] - x[n]).abs() < 1e-9,
                        "{waveform:?} {slave} at {n}"
                    );
                }
            }
        }
        // Without a reset it is the free-running oscillator (after the first
        // sample, where the free oscillator assumes an edge just before).
        for waveform in [
            Waveform::Sawtooth,
            Waveform::Triangle,
            Waveform::Pulse(Duty::Quarter),
        ] {
            let mut free = Oscillator::new(Aliasing::BandLimited);
            let mut slave = Oscillator::new(Aliasing::BandLimited);
            for n in 0..1000 {
                let a = free.next(waveform, 1234.0, 48_000);
                let b = slave.next_synced(waveform, None, 1234.0, 48_000, None);
                assert!(n == 0 || (a - b).abs() < 1e-9, "{waveform:?} {n}: {a} {b}");
            }
        }
    }

    #[test]
    fn resets_at_the_slaves_own_edges_are_corrected_once() {
        // A slave at the master's frequency wraps exactly when it is reset:
        // the same samples as without sync.
        for waveform in [
            Waveform::Sawtooth,
            Waveform::Triangle,
            Waveform::Pulse(Duty::Quarter),
        ] {
            for f in [1.0 / 64.0, 1.0 / 7.0] {
                let synced = synced(Aliasing::BandLimited, waveform, f, f, 500);
                let mut free = Oscillator::new(Aliasing::BandLimited);
                for (n, &x) in synced.iter().enumerate() {
                    let want =
                        free.next_synced(waveform, None, f * (1u32 << 20) as f64, 1 << 20, None);
                    assert!(
                        (x - want).abs() < 1e-9,
                        "{waveform:?} {f} {n}: {x} vs {want}"
                    );
                }
            }
        }
        // A pulse reset exactly as its falling edge arrives stays high: a
        // slave at twice the master's period with width 1/2 never falls.
        let x = synced(
            Aliasing::BandLimited,
            Waveform::Pulse(Duty::Half),
            1.0 / 64.0,
            1.0 / 128.0,
            500,
        );
        assert!(x.iter().all(|&v| (v - 1.0).abs() < 1e-9), "{x:?}");
        // A stopped slave stays at its cycle's start through resets.
        for (waveform, start) in [
            (Waveform::Sawtooth, -1.0),
            (Waveform::Triangle, -1.0),
            (Waveform::Pulse(Duty::Half), 1.0),
        ] {
            let x = synced(Aliasing::BandLimited, waveform, 0.013, 0.0, 500);
            assert!(x.iter().all(|&v| v == start), "{waveform:?}");
        }
    }

    #[test]
    fn synced_pitch_jumps_stay_bounded() {
        let rate = 1u32 << 20;
        let mut state = 0x1234_5678u32;
        let mut random = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as f64 / u32::MAX as f64
        };
        for waveform in [
            Waveform::Sawtooth,
            Waveform::Triangle,
            Waveform::Pulse(Duty::Quarter),
        ] {
            let (mut m, mut s) = (
                Oscillator::new(Aliasing::BandLimited),
                Oscillator::new(Aliasing::BandLimited),
            );
            for n in 0..20_000 {
                m.next(
                    Waveform::Sawtooth,
                    (0.002 + 0.1 * random()) * rate as f64,
                    rate,
                );
                let f = 0.5 * random();
                let width = Some(0.05 + 0.9 * random());
                let x = s.next_synced(waveform, width, f * rate as f64, rate, m.wrap());
                assert!(x.is_finite() && x.abs() <= 3.0, "{waveform:?} {n}: {x}");
            }
        }
    }

    #[test]
    fn synced_boundaries_are_decided_in_the_fixed_point_phase() {
        let rate = 1u32 << 20;
        let hz = |turns: f64| turns * rate as f64;
        let pulse = Waveform::Pulse(Duty::Quarter);
        // An edge reached exactly at the end of the restarted part is taken
        // once, at the sample: a stopped slave then sits at its midpoint.
        let mut s = Oscillator::new(Aliasing::BandLimited);
        s.next_synced(pulse, Some(0.4), hz(0.5), rate, Some(0.8));
        let x = s.next_synced(pulse, Some(0.4), 0.0, rate, None);
        assert!(x.abs() < 1e-12, "{x}");
        // A reset exactly at the wrapped falling edge pre-empts it: only the
        // wrap's rising edge is corrected, then the restarted cycle's fall.
        let mut s = Oscillator::new(Aliasing::BandLimited);
        s.phase = ONE / 8 * 7;
        let a = s.next_synced(pulse, None, hz(0.5), rate, Some(0.25));
        let b = s.next_synced(pulse, None, hz(0.5), rate, None);
        assert_eq!((a, b), (-0.4375, 0.375));
        // A stopped pulse sitting on its falling edge is low: a reset jumps it
        // up by a full, corrected step.
        let mut s = Oscillator::new(Aliasing::BandLimited);
        s.phase = ONE / 4;
        let a = s.next_synced(pulse, None, 0.0, rate, Some(0.5));
        let b = s.next_synced(pulse, None, 0.0, rate, None);
        assert_eq!((a, b), (-0.75, 0.75));
    }

    #[test]
    fn a_synced_pulse_changes_width_at_its_next_reset() {
        let rate = 1u32 << 20;
        let (mut m, mut s) = (
            Oscillator::new(Aliasing::BandLimited),
            Oscillator::new(Aliasing::BandLimited),
        );
        // The width flips every sample on a low note: no unsmoothed steps.
        let x: Vec<f64> = (0..20_000)
            .map(|n| {
                m.next(Waveform::Sawtooth, 0.0031 * rate as f64, rate);
                let width = if n % 2 == 0 { 0.2 } else { 0.8 };
                s.next_synced(
                    Waveform::Pulse(Duty::Half),
                    Some(width),
                    0.0047 * rate as f64,
                    rate,
                    m.wrap(),
                )
            })
            .collect();
        assert!(largest_step(&x) <= 1.5, "{}", largest_step(&x));
        // Between resets the width holds.
        let mut s = Oscillator::new(Aliasing::BandLimited);
        s.phase = ONE / 2;
        s.next_synced(Waveform::Pulse(Duty::Half), Some(0.75), 0.0, rate, None);
        let x = s.next_synced(Waveform::Pulse(Duty::Half), Some(0.25), 0.0, rate, None);
        assert_eq!(x, 1.0);
        let x = s.next_synced(
            Waveform::Pulse(Duty::Half),
            Some(0.25),
            0.0,
            rate,
            Some(0.5),
        );
        let y = s.next_synced(Waveform::Pulse(Duty::Half), Some(0.25), 0.0, rate, None);
        assert_eq!((x, y), (1.0, 1.0));
    }

    #[test]
    fn a_naive_reset_at_the_sample_sounds_the_restarted_cycle() {
        let rate = 1u32 << 20;
        let pulse = Waveform::Pulse(Duty::Quarter);
        for (aliasing, want) in [(Aliasing::Naive, 1.0), (Aliasing::BandLimited, 0.0)] {
            let mut s = Oscillator::new(aliasing);
            s.phase = ONE / 4;
            assert_eq!(s.next_synced(pulse, None, 0.0, rate, Some(1.0)), want);
            let mut s = Oscillator::new(aliasing);
            s.phase = ONE / 2;
            let x = s.next_synced(pulse, None, 0.01 * rate as f64, rate, Some(1.0));
            assert_eq!(x, want, "{aliasing:?}");
        }
    }
    /// Hann-windowed magnitude of `x` at `f` turns per sample.
    fn magnitude(x: &[f64], f: f64) -> f64 {
        let n = x.len() as f64;
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &v) in x.iter().enumerate() {
            let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n).cos();
            let p = std::f64::consts::TAU * f * i as f64;
            re += v * w * p.cos();
            im += v * w * p.sin();
        }
        (re * re + im * im).sqrt()
    }
    #[test]
    fn sync_resets_are_band_limited() {
        // Between the master's harmonics there is only aliasing; the PolyBLEP
        // resets lower it about 600 times below the naive resets' (as for a
        // plain PolyBLEP saw); require 100.
        let (master, slave) = (0.0123, 0.0123 * 2.71);
        for waveform in [
            Waveform::Sawtooth,
            Waveform::Pulse(Duty::Half),
            Waveform::Triangle,
        ] {
            let floor = |aliasing| {
                let x = synced(aliasing, waveform, master, slave, 1 << 15);
                let between: f64 = (1..30)
                    .map(|k| magnitude(&x, (k as f64 + 0.5) * master))
                    .sum();
                let harmonics: f64 = (1..30).map(|k| magnitude(&x, k as f64 * master)).sum();
                between / harmonics
            };
            let (smooth, naive) = (floor(Aliasing::BandLimited), floor(Aliasing::Naive));
            assert!(smooth < naive / 100.0, "{waveform:?}: {smooth} vs {naive}");
            let x = synced(Aliasing::BandLimited, waveform, master, slave, 1 << 15);
            assert!(
                largest_step(&x) <= 1.5 + 4.0 * slave,
                "{waveform:?}: {}",
                largest_step(&x)
            );
        }
    }

    #[test]
    fn a_shrinking_width_near_nyquist_stays_bounded() {
        let samples =
            moving((0..4000).map(|n| (0.95 - n as f64 * 0.0002, 0.45 + (n % 7) as f64 * 0.007)));
        assert!(samples.iter().all(|s| s.is_finite() && s.abs() <= 3.0));
    }

    #[test]
    fn a_constant_moving_pulse_equals_the_fixed_pulse() {
        let mut fixed = Oscillator::new(Aliasing::BandLimited);
        let mut moving = Oscillator::new(Aliasing::BandLimited);
        for n in 0..10_000 {
            let a = fixed.next_pulse(0.3, 523.25, 48_000);
            let b = moving.next_moving_pulse(0.3, 523.25, 48_000);
            assert_eq!(a.to_bits(), b.to_bits(), "{n}");
        }
    }
    #[test]
    fn lfsr_periods() {
        for (mode, period) in [(NoiseMode::Long, 32767), (NoiseMode::Short, 93)] {
            let mut lfsr = Lfsr::new(mode);
            let mut n = 0;
            loop {
                lfsr.step();
                n += 1;
                if lfsr.state() == 1 {
                    break;
                }
            }
            assert_eq!(n, period);
        }
    }
}

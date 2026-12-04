//! A plucked-string voice: Karplus–Strong with a tuned, linear-phase loop filter.

use crate::math::{cents_to_hz, cos_turns, exp2};
use crate::{Error, Result};

/// The plucked-string decay reference, A2, in cents from A4.
const DECAY_REFERENCE_CENTS: f64 = -2400.0;
/// Release tails end this many T60s after note-off (−90 dB).
const RELEASE_TAILS: f64 = 1.5;
/// `log2(1000)`: a T60 is a factor of 1000 in amplitude.
const LOG2_THOUSAND: f64 = 9.965_784_284_662_087;

/// A plucked string (Karplus–Strong), instead of the waveform and ADSR. Only
/// `volume` applies besides it; see [`Instrument::pluck`](super::Instrument::pluck).
///
/// A seeded noise burst, one period long, is shaped by velocity, brightness and
/// pick position, then circulates in a delay line tuned to the note. A loop filter
/// damps the high partials faster than the fundamental, as on a real string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pluck {
    /// Voice slots, 1..=16, allocated like synthwave voices. Default 6.
    pub voices: u8,
    /// Time for the fundamental to fall 60 dB while held, at A2 (110 Hz),
    /// 10..=60000 ms. Default 4000.
    pub decay_ms: u32,
    /// How much shorter higher notes ring, 0..=100 percent: the decay scales by
    /// `(110 Hz / f) ^ (tracking / 100)`. Default 50.
    pub tracking: u8,
    /// How long the high partials ring relative to the fundamental, 0..=100.
    /// Low values give a dull, nylon-like string. Default 60.
    pub tone: u8,
    /// Brightness of the pluck at full velocity, 0..=100. Softer notes are darker.
    /// Default 70.
    pub brightness: u8,
    /// Pick position as a percentage of the string from the bridge, 0..=50. It
    /// removes the harmonics with a node there. Zero leaves the burst unshaped.
    /// Default 12.
    pub position: u8,
    /// Time to fall 60 dB after note-off, 1..=10000 ms, as when a fretted note is
    /// released. Default 100.
    pub release_ms: u32,
    /// Whole-voice pan, -100..=100 percent.
    pub pan: i8,
    /// Slide time between legato notes, 0..=60000 ms. Requires `legato`.
    pub glide_ms: u32,
    /// A note starting as the previous one ends continues the string without a new
    /// pluck: a hammer-on, or a slide with `glide_ms`. Requires `voices == 1`.
    pub legato: bool,
    /// Excitation seed. Each note mixes in its own index, so repeated notes differ.
    pub seed: u32,
}
impl Default for Pluck {
    fn default() -> Self {
        Self {
            voices: 6,
            decay_ms: 4000,
            tracking: 50,
            tone: 60,
            brightness: 70,
            position: 12,
            release_ms: 100,
            pan: 0,
            glide_ms: 0,
            legato: false,
            seed: 1,
        }
    }
}
impl Pluck {
    pub fn validate(&self) -> Result<()> {
        let checks = [
            (
                (1..=16).contains(&self.voices),
                "Pluck voices must be 1..=16",
            ),
            (
                (10..=60_000).contains(&self.decay_ms),
                "Pluck decay must be 10..=60000 ms",
            ),
            (self.tracking <= 100, "Pluck tracking must be 0..=100"),
            (self.tone <= 100, "Pluck tone must be 0..=100"),
            (self.brightness <= 100, "Pluck brightness must be 0..=100"),
            (self.position <= 50, "Pluck position must be 0..=50"),
            (
                (1..=10_000).contains(&self.release_ms),
                "Pluck release must be 1..=10000 ms",
            ),
            (
                (-100..=100).contains(&self.pan),
                "Pluck pan must be -100..=100",
            ),
            (self.glide_ms <= 60_000, "Pluck glide must be 0..=60000 ms"),
            (
                self.glide_ms == 0 || self.legato,
                "Pluck glide requires legato",
            ),
            (
                !self.legato || self.voices == 1,
                "Pluck legato requires voices=1",
            ),
        ];
        match checks.into_iter().find(|(ok, _)| !ok) {
            Some((_, message)) => Err(Error::invalid(message)),
            None => Ok(()),
        }
    }
    /// The longest loop a note at `cents` needs, in samples: its period plus room
    /// for the interpolator.
    pub(super) fn line_len(rate: u32, cents: f64) -> usize {
        // The same clamp as `PluckPlan::delay`, so the highest notes fit too.
        (rate as f64 / cents_to_hz(cents)).max(3.0).ceil() as usize + 4
    }
}

#[derive(Clone, Debug)]
pub(super) struct PluckPlan {
    pub settings: Pluck,
    rate: f64,
    /// Outer taps of the loop filter `[b, 1 - 2b, b]`, 0.02..=0.25.
    b: f64,
    glide: u64,
    /// Frames a note sounds after note-off.
    pub tail: u64,
    /// Per-sample output envelope factor after note-off: 60 dB per release time.
    release_step: f64,
    /// Pole of the output DC blocker, about 5 Hz.
    dc: f64,
}
impl PluckPlan {
    pub fn new(settings: Pluck, rate: u32) -> Self {
        let r = rate as f64;
        Self {
            settings,
            rate: r,
            b: 0.02 + 0.23 * (1.0 - settings.tone as f64 / 100.0),
            glide: (settings.glide_ms as u64 * rate as u64).div_ceil(1000),
            tail: (settings.release_ms as f64 * RELEASE_TAILS * r / 1000.0).ceil() as u64,
            release_step: exp2(-LOG2_THOUSAND / (settings.release_ms as f64 / 1000.0 * r)),
            dc: 1.0 - 2.0 * std::f64::consts::PI * 5.0 / r,
        }
    }
    /// The delay-line length for `cents`: one period less the filter's one sample.
    /// Notes above a third of the sample rate play at that third.
    fn delay(&self, cents: f64) -> f64 {
        (self.rate / cents_to_hz(cents)).max(3.0) - 1.0
    }
    /// Loop gain for a 60 dB fall over `t60` seconds at `cents`, compensating the
    /// filter's loss at the fundamental. At most 1, so the loop cannot grow.
    fn gain(&self, cents: f64, t60: f64) -> f64 {
        let period = self.delay(cents) + 1.0;
        let periods = t60 * self.rate / period;
        let response = 1.0 - 2.0 * self.b + 2.0 * self.b * cos_turns(1.0 / period);
        (exp2(-LOG2_THOUSAND / periods) / response).min(1.0)
    }
    fn held_gain(&self, cents: f64) -> f64 {
        let s = self.settings;
        let octaves = (cents - DECAY_REFERENCE_CENTS) / 1200.0;
        let t60 = s.decay_ms as f64 / 1000.0 * exp2(-octaves * s.tracking as f64 / 100.0);
        self.gain(cents, t60.max(0.001))
    }
    fn released_gain(&self, cents: f64) -> f64 {
        self.gain(cents, self.settings.release_ms as f64 / 1000.0)
            .min(self.held_gain(cents))
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Pending {
    cents: f64,
    velocity: u8,
    note: usize,
}

#[derive(Clone, Debug, Default)]
pub(super) struct PluckVoice {
    /// The string: a circular delay line, allocated when the synth is prepared.
    line: Vec<f64>,
    /// One period of the excitation, shaped before it is written to the line.
    shape: Vec<f64>,
    write: usize,
    /// Samples behind the write head that belong to the current string; reads
    /// never reach further back.
    valid: usize,
    /// A pluck waiting for the voice's next sample. Only the last trigger in a frame
    /// is excited, so a frame costs at most one period of work per voice.
    pending: Option<Pending>,
    /// Note-off arrived for the pending pluck, in the frame it started.
    pending_release: bool,
    /// A string is sounding: set by a pluck, cleared when its tail ends.
    sounding: bool,
    /// The delay actually read: it may lengthen by at most half a sample per sample.
    read_delay: f64,
    /// The previous two loop samples, for the filter.
    history: [f64; 2],
    cents: f64,
    from_cents: f64,
    target_cents: f64,
    /// The delay-line length at `cents`, recomputed only while gliding.
    delay: f64,
    glide_at: u64,
    loop_gain: f64,
    released: Option<u64>,
    /// Output envelope: 1 while held, falling 60 dB per release time after note-off.
    envelope: f64,
    amplitude: f64,
    /// Output DC blocker state: previous input and output.
    dc: [f64; 2],
}
impl PluckVoice {
    /// Prepares the line for notes down to the lowest one it will play.
    pub fn allocate(&mut self, len: usize) {
        if self.line.len() < len {
            self.line = vec![0.0; len];
            self.shape = vec![0.0; len];
        }
    }
    /// Becomes a copy of `other` without allocating when this voice's line and
    /// shape are at least as long as `other`'s.
    pub fn copy_from(&mut self, other: &Self) {
        let Self {
            line,
            shape,
            write,
            valid,
            pending,
            pending_release,
            sounding,
            read_delay,
            history,
            cents,
            from_cents,
            target_cents,
            delay,
            glide_at,
            loop_gain,
            released,
            envelope,
            amplitude,
            dc,
        } = other;
        self.line.clear();
        self.line.extend_from_slice(line);
        self.shape.clear();
        self.shape.extend_from_slice(shape);
        self.write = *write;
        self.valid = *valid;
        self.pending = *pending;
        self.pending_release = *pending_release;
        self.sounding = *sounding;
        self.read_delay = *read_delay;
        self.history = *history;
        self.cents = *cents;
        self.from_cents = *from_cents;
        self.target_cents = *target_cents;
        self.delay = *delay;
        self.glide_at = *glide_at;
        self.loop_gain = *loop_gain;
        self.released = *released;
        self.envelope = *envelope;
        self.amplitude = *amplitude;
        self.dc = *dc;
    }
    /// Keeps the line's memory and forgets everything else, silencing the voice.
    pub fn clear(&mut self) {
        let line = std::mem::take(&mut self.line);
        let shape = std::mem::take(&mut self.shape);
        *self = Self {
            line,
            shape,
            ..Self::default()
        };
    }
    pub fn active(&self) -> bool {
        self.pending.is_some() || (self.sounding && self.released.is_none_or(|left| left > 0))
    }
    /// Starts a note. Legato on a sounding string keeps its level and brightness
    /// (the new note's velocity is ignored) and moves only its pitch.
    pub fn trigger(
        &mut self,
        plan: &PluckPlan,
        cents: f64,
        amplitude: f64,
        velocity: u8,
        note: usize,
        legato: bool,
    ) {
        if let Some(pending) = self.pending.as_mut().filter(|_| legato) {
            // Legato onto a pluck of this same frame: the pluck takes the new pitch
            // and keeps its own level and brightness.
            pending.cents = cents;
            self.pending_release = false;
            return;
        }
        if legato && self.active() {
            self.from_cents = self.cents;
            self.target_cents = cents;
            self.glide_at = 0;
            self.released = None;
            self.envelope = 1.0;
            self.loop_gain = plan.held_gain(cents);
            if plan.glide == 0 {
                self.cents = cents;
                self.delay = plan.delay(cents);
            }
            return;
        }
        // Too short only if allocation missed this note: stay silent rather than panic.
        if self.line.len() < plan.delay(cents).ceil() as usize + 4 {
            self.clear();
            return;
        }
        self.amplitude = amplitude;
        self.pending_release = false;
        self.pending = Some(Pending {
            cents,
            velocity,
            note,
        });
    }
    /// Writes the burst for a pending pluck: one period, so its cost is bounded.
    fn excite(&mut self, plan: &PluckPlan, p: Pending) {
        let s = plan.settings;
        let delay = plan.delay(p.cents);
        let len = self.line.len();
        self.history = [0.0; 2];
        self.dc = [0.0; 2];
        self.write = 0;
        self.cents = p.cents;
        self.from_cents = p.cents;
        self.target_cents = p.cents;
        self.delay = delay;
        self.read_delay = delay;
        self.sounding = true;
        self.glide_at = plan.glide;
        self.released = None;
        self.envelope = 1.0;
        self.loop_gain = plan.held_gain(p.cents);
        // The burst fills the samples the first period will read.
        let burst = delay.ceil() as usize + 3;
        self.valid = burst;
        let mut random = (s.seed ^ (p.note as u32).wrapping_mul(0x9e37_79b9)).max(1);
        let velocity = p.velocity as f64 / 127.0;
        let smooth = 0.03 + 0.97 * (s.brightness as f64 / 100.0) * (0.2 + 0.8 * velocity);
        // One period of noise, low-passed as a loop so that it repeats seamlessly:
        // the first pass only settles the filter.
        let period = ((delay + 1.0).round() as usize).clamp(1, len);
        let shape = &mut self.shape[..period];
        for value in shape.iter_mut() {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            *value = random as f64 / u32::MAX as f64 * 2.0 - 1.0;
        }
        let mut low = 0.0;
        for pass in 0..2 {
            for value in shape.iter_mut() {
                low += smooth * (*value - low);
                if pass == 1 {
                    *value = low;
                }
            }
        }
        // Pick position: a comb, around the period, that cancels the harmonics with a
        // node at the pick. Positions in the line run backwards from the write head.
        let pick = (s.position as f64 / 100.0 * period as f64).round() as usize;
        let mean = shape.iter().sum::<f64>() / period as f64;
        let comb_mean = if pick > 0 { mean } else { 0.0 };
        let mut peak = 0.0f64;
        for i in 0..burst {
            let comb = if pick > 0 {
                shape[(i + pick) % period]
            } else {
                0.0
            };
            // The period's mean is removed exactly, so the loop starts without DC.
            let value = shape[i % period] - mean - (comb - comb_mean);
            peak = peak.max(value.abs());
            self.line[len - 1 - i] = value;
        }
        let scale = if peak > 0.0 { 1.0 / peak } else { 0.0 };
        for value in &mut self.line[len - burst..] {
            *value *= scale;
        }
    }
    pub fn release(&mut self, plan: &PluckPlan) {
        if self.pending.is_some() {
            self.pending_release = true;
            return;
        }
        if self.released.is_none() && self.active() {
            self.released = Some(plan.tail.max(1));
            self.loop_gain = plan.released_gain(self.target_cents);
        }
    }
    pub fn sample(&mut self, plan: &PluckPlan) -> f64 {
        if let Some(p) = self.pending.take() {
            self.excite(plan, p);
            // A note released in the frame it started still plays its release.
            if std::mem::take(&mut self.pending_release) {
                self.release(plan);
            }
        }
        if !self.active() {
            return 0.0;
        }
        if let Some(left) = &mut self.released {
            *left -= 1;
            self.envelope *= plan.release_step;
        }
        if self.glide_at < plan.glide {
            self.glide_at += 1;
            let t = self.glide_at as f64 / plan.glide as f64;
            self.cents = self.from_cents + (self.target_cents - self.from_cents) * t;
            self.delay = plan.delay(self.cents);
        }
        let len = self.line.len();
        // The read head never stops: the delay lengthens by at most half a sample per
        // sample (at most an octave below the string's pitch for the moment), and
        // never reaches older than the string's own history, which grows one
        // sample per sample. Shortening is immediate.
        self.read_delay = self
            .delay
            .min(self.read_delay + 0.5)
            .min(self.valid as f64 - 3.0);
        let delay = self.read_delay;
        let whole = delay.floor();
        let d = delay - whole;
        let whole = whole as usize;
        let tap = |k: usize| self.line[(self.write + len - whole - k + 1) % len];
        // Third-order Lagrange interpolation over delays whole-1 ..= whole+2.
        let value = -d * (d - 1.0) * (d - 2.0) / 6.0 * tap(0)
            + (d + 1.0) * (d - 1.0) * (d - 2.0) / 2.0 * tap(1)
            - (d + 1.0) * d * (d - 2.0) / 2.0 * tap(2)
            + (d + 1.0) * d * (d - 1.0) / 6.0 * tap(3);
        let b = plan.b;
        let filtered = b * value + (1.0 - 2.0 * b) * self.history[0] + b * self.history[1];
        self.history = [value, self.history[0]];
        self.line[self.write] = filtered * self.loop_gain;
        self.write = (self.write + 1) % len;
        self.valid = (self.valid + 1).min(len);
        if self.released == Some(0) {
            self.loop_gain = 0.0;
            self.sounding = false;
        }
        // A one-pole DC blocker at about 5 Hz keeps rounding drift in a lossless
        // loop out of the output.
        let out = value - self.dc[0] + plan.dc * self.dc[1];
        self.dc = [value, out];
        out * self.amplitude * self.envelope
    }
}

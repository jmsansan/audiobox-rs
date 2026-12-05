//! Opt-in polyphonic, stereo instruments. Legacy instruments keep their sample bits.
use super::controls::{ControlParameter, Values};
use super::morph::MorphPlan;
use super::prepared::BeatClock;
use super::strings::StringsPlan;
use super::{Envelope, MorphTable, Oscillator, StringMachine, Waveform};
use crate::math::{cos_turns, exp2, sin_turns};
use crate::{Error, Result};

/// Low/high-pass have a 12 dB/octave slope; band-pass has a normalized peak.
/// The ladder is a four-pole, 24 dB/octave low-pass (#127).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FilterMode {
    LowPass,
    HighPass,
    BandPass,
    /// Four one-pole low-pass stages in a resonant feedback loop, in the style of
    /// the transistor ladder: 24 dB/octave, and for small signals -12 dB at the
    /// cutoff without resonance. `resonance` maps linearly from Q 0.5 (no feedback) to Q 10
    /// (feedback 4.4; the loop oscillates above 4, from Q 9.1). The input is
    /// compensated so the bass keeps unity small-signal gain as the resonance
    /// rises, and the
    /// loop saturates softly, so it stays bounded at any setting. See
    /// `docs/sync-ladder.md`.
    Ladder,
}
/// A per-note trapezoidal state-variable filter. Output is not limited: resonance
/// can exceed full scale. Applied before the amplitude envelope, so tails are bounded.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct VoiceFilter {
    pub mode: FilterMode,
    /// Base cutoff, 1..=96000 Hz. Modulated cutoff clamps to 1..=0.45*sample_rate Hz.
    pub cutoff_hz: u32,
    /// Q multiplied by 100, 50..=1000 (Q 0.5..=10).
    pub resonance: u16,
    /// Cutoff tracking relative to C4: 0..=200 percent; 100 follows note pitch.
    pub keytrack: u16,
    /// Independent cutoff ADSR (same units/bounds as the amplitude envelope).
    pub envelope: Envelope,
    /// Peak envelope offset, -9600..=9600 cents.
    pub envelope_cents: i16,
    /// Ladder input drive, 0..=100 percent: 0 to 24 dB of gain into the
    /// ladder's saturation, with the output scaled back by the same gain. Only
    /// the ladder takes it.
    pub drive: u8,
}
impl Default for VoiceFilter {
    fn default() -> Self {
        Self {
            mode: FilterMode::LowPass,
            cutoff_hz: 2000,
            resonance: 71,
            keytrack: 0,
            envelope: Envelope::default(),
            envelope_cents: 0,
            drive: 0,
        }
    }
}
/// A free-running frequency or a rational period in quarter-note beats.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LfoRate {
    /// 1..=20000 millihertz (0.001..=20 Hz).
    MilliHertz(u32),
    /// `numerator / denominator` quarter-note beats per cycle, both 1..=64.
    Beats { numerator: u16, denominator: u16 },
}
/// Sinusoidal modulation. All LFOs follow total rendered frames, including loops
/// (unless [`RenderOptions::periodic_loops`](crate::synth::RenderOptions)); note
/// triggers/legato do not reset their phase. Synth reset starts at phase zero.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Lfo {
    pub rate: LfoRate,
    /// Pitch/cutoff cents (0..=2400 / 0..=9600); amplitude/pan percent (0..=100).
    pub depth: u16,
}
impl Lfo {
    pub(super) fn validate(self, max: u16) -> Result<()> {
        let rate = match self.rate {
            LfoRate::MilliHertz(n) => (1..=20000).contains(&n),
            LfoRate::Beats {
                numerator,
                denominator,
            } => (1..=64).contains(&numerator) && (1..=64).contains(&denominator),
        };
        if !rate || self.depth > max {
            return Err(Error::invalid("Invalid LFO rate or depth"));
        }
        Ok(())
    }
    fn value(self, clock: u64, rate: u32, tempo: u16) -> f64 {
        let (num, den) = match self.rate {
            LfoRate::MilliHertz(n) => (n as u128, rate as u128 * 1000),
            LfoRate::Beats {
                numerator,
                denominator,
            } => (
                tempo as u128 * denominator as u128,
                rate as u128 * 60 * numerator as u128,
            ),
        };
        // The phase's integer numerator, in 64 bits while the product fits: the same
        // value as the 128-bit form, without a 128-bit division per sample.
        let phase = match ((clock as u128).checked_mul(num), u64::try_from(den)) {
            (Some(product), Ok(den64)) if product <= u64::MAX as u128 => {
                (product as u64 % den64) as u128
            }
            _ => (clock as u128 * num) % den,
        };
        sin_turns(phase as f64 / den as f64) * self.depth as f64
    }
    fn value_clock(self, clock: u64, rate: u32, tempo: u16, musical: Option<BeatClock>) -> f64 {
        if let (
            Some(c),
            LfoRate::Beats {
                numerator,
                denominator,
            },
        ) = (musical, self.rate)
        {
            let den = c.denominator * numerator as u128;
            let phase = c.numerator * denominator as u128 % den;
            sin_turns(phase as f64 / den as f64) * self.depth as f64
        } else {
            self.value(clock, rate, tempo)
        }
    }
}
/// A second oscillator per unison layer (#121), mixed with the first before the
/// voice filter. It shares the layer's detune and stereo position.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SecondOscillator {
    /// Pulse, saw or triangle; noise is refused.
    pub waveform: Waveform,
    /// Pitch offset from the first oscillator, -24..=24 semitones.
    pub semitones: i8,
    /// Fine detune, -100..=100 cents, added to `semitones`.
    pub cents: i8,
    /// Level relative to the first oscillator, 0..=100 percent.
    pub level: u8,
    /// Hard sync (#127): the first oscillator of the layer restarts this one's
    /// cycle at every one of its own, so this one's pitch shapes the timbre
    /// rather than the note. A synced pulse takes the set width but not the
    /// width LFO, and a width change waits for the next reset.
    pub sync: bool,
    /// Pitch envelope of this oscillator, an ADSR with the amplitude envelope's
    /// units and bounds, scaled by `envelope_cents`.
    pub envelope: Envelope,
    /// Peak pitch offset of the envelope, -4800..=4800 cents; 0 disables it.
    pub envelope_cents: i16,
    /// Pitch LFO of this oscillator alone, depth 0..=2400 cents.
    pub lfo: Option<Lfo>,
}
impl Default for SecondOscillator {
    /// A saw one octave down at full level, free-running.
    fn default() -> Self {
        Self {
            waveform: Waveform::Sawtooth,
            semitones: -12,
            cents: 0,
            level: 100,
            sync: false,
            envelope: Envelope::default(),
            envelope_cents: 0,
            lfo: None,
        }
    }
}
/// A square sub-oscillator one or two octaves below the note (#121), one per
/// voice, centred and added before the voice filter.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SubOscillator {
    /// 1 or 2 octaves below.
    pub octaves: u8,
    /// Level relative to the first oscillator, 0..=100 percent.
    pub level: u8,
}
impl Default for SubOscillator {
    fn default() -> Self {
        Self {
            octaves: 1,
            level: 50,
        }
    }
}
/// The narrowest and widest pulse, as fractions of the period: the range that
/// keeps a pulse audible under modulation.
pub const MIN_PULSE_WIDTH: f64 = 0.05;
/// See [`MIN_PULSE_WIDTH`].
pub const MAX_PULSE_WIDTH: f64 = 0.95;

/// Opt-in synthwave controls, combined with an instrument's waveform and amplitude
/// ADSR. Supports pulse/square, saw and triangle. Mutually exclusive with chip/drum,
/// except that a wavetable chip source takes `voices` alone, with every other field at
/// its default, for per-note voices.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Synthwave {
    /// Oscillators per note, 1..=8, normalized by their count.
    pub unison: u8,
    /// Symmetric outer detune, 0..=100 cents; one oscillator has zero detune.
    pub detune: u16,
    /// Symmetric linear stereo spread, 0..=100 percent.
    pub spread: u8,
    /// Whole-note stereo pan, -100..=100 percent.
    pub pan: i8,
    /// Voice slots per channel, 1..=16. Idle, then oldest releasing, then oldest
    /// held voice is reused, ties by slot index. Stealing is immediate.
    pub voices: u8,
    /// Portamento duration in milliseconds, 0..=60000. Requires voices=1.
    /// Active-note retriggers interpolate in cents from the previous current pitch.
    pub glide_ms: u32,
    /// With voices=1, adjacent full-gate notes of the same instrument preserve
    /// amplitude/filter envelopes, phase and filter state. Gaps retrigger.
    pub legato: bool,
    pub filter: Option<VoiceFilter>,
    pub pitch_lfo: Option<Lfo>,
    pub cutoff_lfo: Option<Lfo>,
    pub amplitude_lfo: Option<Lfo>,
    pub pan_lfo: Option<Lfo>,
    /// Pulse width of every pulse oscillator of the voice, 5..=95 percent,
    /// replacing their duty (#121). `None` keeps each waveform's duty.
    pub pulse_width: Option<u8>,
    /// Pulse-width modulation: depth 0..=45 percentage points around the width,
    /// clamped to [`MIN_PULSE_WIDTH`]..=[`MAX_PULSE_WIDTH`]. Needs a pulse
    /// oscillator.
    pub pulse_width_lfo: Option<Lfo>,
    /// A second oscillator per unison layer.
    pub osc2: Option<SecondOscillator>,
    /// A square sub-oscillator.
    pub sub: Option<SubOscillator>,
}
impl Default for Synthwave {
    fn default() -> Self {
        Self {
            unison: 1,
            detune: 0,
            spread: 0,
            pan: 0,
            voices: 8,
            glide_ms: 0,
            legato: false,
            filter: None,
            pitch_lfo: None,
            cutoff_lfo: None,
            amplitude_lfo: None,
            pan_lfo: None,
            pulse_width: None,
            pulse_width_lfo: None,
            osc2: None,
            sub: None,
        }
    }
}
impl Synthwave {
    pub fn validate(&self) -> Result<()> {
        if !(1..=8).contains(&self.unison)
            || self.detune > 100
            || self.spread > 100
            || !(-100..=100).contains(&self.pan)
            || !(1..=16).contains(&self.voices)
            || self.glide_ms > 60000
            || ((self.glide_ms != 0 || self.legato) && self.voices != 1)
        {
            return Err(Error::invalid(
                "Invalid unison, spread, pan, voice limit or mono glide/legato settings",
            ));
        }
        if let Some(f) = self.filter {
            let e = f.envelope;
            if !(1..=96000).contains(&f.cutoff_hz)
                || !(50..=1000).contains(&f.resonance)
                || f.keytrack > 200
                || !(-9600..=9600).contains(&f.envelope_cents)
                || f.drive > 100
                || (f.drive > 0 && f.mode != FilterMode::Ladder)
                || e.sustain > 100
                || [e.attack_ms, e.decay_ms, e.release_ms]
                    .iter()
                    .any(|&t| t > 60000)
            {
                return Err(Error::invalid(
                    "Invalid voice filter or filter envelope (drive is 0..=100, ladder only)",
                ));
            }
        } else if self.cutoff_lfo.is_some() {
            return Err(Error::invalid("Cutoff LFO requires a filter"));
        }
        for (lfo, max) in [
            (self.pitch_lfo, 2400),
            (self.cutoff_lfo, 9600),
            (self.amplitude_lfo, 100),
            (self.pan_lfo, 100),
            (self.pulse_width_lfo, 45),
        ] {
            if let Some(lfo) = lfo {
                lfo.validate(max)?;
            }
        }
        if self.pulse_width.is_some_and(|w| !(5..=95).contains(&w)) {
            return Err(Error::invalid("Pulse width must be 5..=95 percent"));
        }
        if self.osc2.is_some_and(|o| {
            matches!(o.waveform, Waveform::Noise(_))
                || !(-24..=24).contains(&o.semitones)
                || !(-100..=100).contains(&o.cents)
                || o.level > 100
        }) {
            return Err(Error::invalid(
                "The second oscillator needs pulse, saw or triangle, -24..=24 semitones, -100..=100 cents and level 0..=100",
            ));
        }
        if let Some(o) = self.osc2 {
            let e = o.envelope;
            if !(-4800..=4800).contains(&o.envelope_cents)
                || e.sustain > 100
                || [e.attack_ms, e.decay_ms, e.release_ms]
                    .iter()
                    .any(|&t| t > 60000)
            {
                return Err(Error::invalid(
                    "The second oscillator's pitch envelope needs -4800..=4800 cents and ADSR bounds",
                ));
            }
            if let Some(lfo) = o.lfo {
                lfo.validate(2400)?;
            }
        }
        if self
            .sub
            .is_some_and(|s| !(1..=2).contains(&s.octaves) || s.level > 100)
        {
            return Err(Error::invalid(
                "The sub-oscillator needs 1 or 2 octaves and level 0..=100",
            ));
        }
        Ok(())
    }
    /// Whether the voice has a pulse oscillator for the width controls, with
    /// `waveform` as the first oscillator.
    pub(super) fn has_pulse(&self, waveform: Waveform) -> bool {
        matches!(waveform, Waveform::Pulse(_))
            || self
                .osc2
                .is_some_and(|o| matches!(o.waveform, Waveform::Pulse(_)))
    }
}
#[derive(Clone, Debug)]
pub(super) struct WidePlan {
    pub settings: Synthwave,
    rate: u32,
    tempo: u16,
    ratios: [f64; 8],
    pans: [f64; 8],
    glide: u64,
    /// The second oscillator's frequency ratio to the first.
    osc2_ratio: f64,
    /// The sub-oscillator's frequency ratio to the note.
    sub_ratio: f64,
    /// The prepared morph table replacing the first oscillator.
    morph: Option<MorphPlan>,
    /// The prepared string machine replacing the first oscillator.
    strings: Option<StringsPlan>,
}
impl WidePlan {
    pub fn new(
        settings: Synthwave,
        rate: u32,
        tempo: u16,
        morph: Option<&MorphTable>,
        strings: Option<StringMachine>,
    ) -> Self {
        let mut ratios = [1.0; 8];
        let mut pans = [0.0; 8];
        for i in 0..settings.unison as usize {
            let offset = if settings.unison == 1 {
                0.0
            } else {
                2.0 * i as f64 / (settings.unison - 1) as f64 - 1.0
            };
            ratios[i] = exp2(offset * settings.detune as f64 / 1200.0);
            pans[i] = offset * settings.spread as f64 / 100.0;
        }
        Self {
            settings,
            rate,
            tempo,
            ratios,
            pans,
            glide: (settings.glide_ms as u64 * rate as u64 + 500) / 1000,
            osc2_ratio: settings.osc2.map_or(1.0, |o| {
                exp2((o.semitones as f64 * 100.0 + o.cents as f64) / 1200.0)
            }),
            sub_ratio: settings
                .sub
                .map_or(1.0, |s| if s.octaves == 1 { 0.5 } else { 0.25 }),
            morph: morph.map(MorphPlan::new),
            strings: strings.map(StringsPlan::new),
        }
    }
    /// The morph table's settings, if the voice has one.
    pub fn morph(&self) -> Option<&MorphTable> {
        self.morph.as_ref().map(|m| &m.settings)
    }
}
// Trapezoidal SVF equations: Andrew Simper, Cytomic, 2013.
// https://cytomic.com/files/dsp/SvfLinearTrapOptimised2.pdf
#[derive(Clone, Copy, Debug, Default)]
struct FilterState {
    ic1: f64,
    ic2: f64,
}
impl FilterState {
    fn sample(&mut self, x: f64, mode: FilterMode, g: f64, k: f64) -> f64 {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        match mode {
            FilterMode::LowPass | FilterMode::Ladder => v2,
            FilterMode::HighPass => x - k * v1 - v2,
            FilterMode::BandPass => k * v1,
        }
    }
}
/// log2(10) / 20: decibels to a base-2 exponent.
const LOG2_10_OVER_20: f64 = 0.166_096_404_744_368_1;
/// The ladder's feedback at Q 10. The loop oscillates above 4; 4.4 makes the
/// top of the range sustain a tone, held by the saturation.
const MAX_LADDER_FEEDBACK: f64 = 4.4;
/// The level around which the ladder's loop saturates.
const LADDER_LIMIT: f64 = 2.0;

/// `LADDER_LIMIT * tanh(x / LADDER_LIMIT)`, with the crate's deterministic `exp`.
fn saturate(x: f64) -> f64 {
    let e = crate::math::exp(2.0 * x / LADDER_LIMIT);
    if e.is_infinite() {
        LADDER_LIMIT
    } else {
        LADDER_LIMIT * (1.0 - 2.0 / (e + 1.0))
    }
}

/// A four-pole ladder low-pass with zero-delay feedback (#127): four
/// trapezoidal one-pole stages, the loop solved linearly, then the loop input
/// saturated, with the passband gain compensated. Vadim Zavalishin, "The Art
/// of VA Filter Design", 2018, ch. 5.
#[derive(Clone, Copy, Debug, Default)]
struct Ladder {
    stages: [f64; 4],
}
impl Ladder {
    /// One sample: `g` is the prewarped `tan(pi * cutoff / rate)`, `feedback`
    /// 0..=4.4 and `drive` the input gain.
    fn sample(&mut self, x: f64, g: f64, feedback: f64, drive: f64) -> f64 {
        let gain = g / (1.0 + g);
        // Each stage gives y = G x + (1 - G) s, so the cascade gives
        // G^4 * input + part, where part collects the stored states.
        let g4 = gain * gain * gain * gain;
        let mut part = 0.0;
        for s in self.stages {
            part = gain * part + (1.0 - gain) * s;
        }
        // The input is raised by 1 + feedback, so the passband keeps unity
        // gain as the resonance rises (an uncompensated ladder loses its bass).
        let x = x * drive * (1.0 + feedback);
        let estimate = (g4 * x + part) / (1.0 + feedback * g4);
        let mut u = saturate(x - feedback * estimate);
        for s in &mut self.stages {
            let v = (u - *s) * gain;
            let y = v + *s;
            *s = y + v;
            u = y;
        }
        u / drive
    }
}

#[derive(Clone, Debug)]
pub(super) struct WideVoice {
    oscillators: [Oscillator; 8],
    second: [Oscillator; 8],
    sub: Oscillator,
    filters: [FilterState; 2],
    ladders: [Ladder; 2],
    age: u64,
    released: Option<(u64, f64)>,
    filter_level: f64,
    /// The second oscillator's pitch-envelope level, and its age and level at
    /// release.
    osc2_level: f64,
    osc2_released: Option<(u64, f64)>,
    /// The morph table's position-envelope level, and its age and level at
    /// release.
    table_level: f64,
    table_released: Option<(u64, f64)>,
    /// Whether each layer's string-machine 8-foot phase is in an odd cycle.
    odd: [bool; 8],
    pub pitch: f64,
    from: f64,
    target: f64,
    glide_age: u64,
    /// The last frequency's input cents (as bits) and result, reused while unchanged.
    hz: (u64, f64),
    /// The last filter coefficient's inputs (cents bits, base cutoff, rate) and `g`.
    coefficient: (u64, u64, u32, f64),
}
impl WideVoice {
    pub fn new() -> Self {
        Self {
            oscillators: std::array::from_fn(|_| Oscillator::new(super::Aliasing::BandLimited)),
            second: std::array::from_fn(|_| Oscillator::new(super::Aliasing::BandLimited)),
            sub: Oscillator::new(super::Aliasing::BandLimited),
            filters: [FilterState::default(); 2],
            ladders: [Ladder::default(); 2],
            age: 0,
            released: None,
            filter_level: 0.0,
            osc2_level: 0.0,
            osc2_released: None,
            table_level: 0.0,
            table_released: None,
            odd: [false; 8],
            pitch: 0.0,
            from: 0.0,
            target: 0.0,
            glide_age: 0,
            hz: (f64::NAN.to_bits(), 0.0),
            coefficient: (f64::NAN.to_bits(), 0, 0, 0.0),
        }
    }
    pub fn trigger(&mut self, plan: &WidePlan, cents: f64, active: bool, legato: bool) {
        self.from = if active && plan.settings.voices == 1 && plan.glide > 0 {
            self.pitch
        } else {
            cents
        };
        self.target = cents;
        self.glide_age = 0;
        self.pitch = self.from;
        if !legato {
            self.age = 0;
            self.released = None;
            self.filter_level = 0.0;
            self.osc2_level = 0.0;
            self.osc2_released = None;
            self.table_level = 0.0;
            self.table_released = None;
            self.odd = [false; 8];
            self.filters = [FilterState::default(); 2];
            self.ladders = [Ladder::default(); 2];
            for (i, (osc, second)) in self
                .oscillators
                .iter_mut()
                .zip(&mut self.second)
                .enumerate()
            {
                *osc = Oscillator::new(super::Aliasing::BandLimited);
                // A small fixed offset decorrelates voices without cancelling a
                // zero-detune square wave into silence.
                osc.phase_offset(i as f64 * 0.037);
                // The second oscillator starts a quarter turn later, so an
                // identical layer does not merely double the first.
                *second = Oscillator::new(super::Aliasing::BandLimited);
                second.phase_offset(i as f64 * 0.037 + 0.25);
            }
            self.sub = Oscillator::new(super::Aliasing::BandLimited);
        }
    }
    pub fn release(&mut self) {
        if self.released.is_none() {
            self.released = Some((0, self.filter_level));
        }
        if self.osc2_released.is_none() {
            self.osc2_released = Some((0, self.osc2_level));
        }
        if self.table_released.is_none() {
            self.table_released = Some((0, self.table_level));
        }
    }
    pub fn sample(
        &mut self,
        plan: &WidePlan,
        wave: Waveform,
        cents_offset: f64,
        clock: u64,
        musical: Option<BeatClock>,
        controls: Option<Values>,
    ) -> [f64; 2] {
        let s = plan.settings;
        self.pitch = if plan.glide == 0 {
            self.target
        } else {
            self.from
                + (self.target - self.from)
                    * (self.glide_age.min(plan.glide) as f64 / plan.glide as f64)
        };
        self.glide_age = self.glide_age.saturating_add(1);
        let get = |p| controls.and_then(|c| c.get(p));
        let lfo = |l: Option<Lfo>, parameter: ControlParameter| {
            l.map_or(0.0, |l| {
                if let Some(depth) = get(parameter) {
                    Lfo { depth: 1, ..l }.value_clock(clock, plan.rate, plan.tempo, musical) * depth
                } else {
                    l.value_clock(clock, plan.rate, plan.tempo, musical)
                }
            })
        };
        let mut cents =
            self.pitch + cents_offset + lfo(s.pitch_lfo, ControlParameter::PitchLfoDepth);
        if let Some(offset) = get(ControlParameter::PitchCents) {
            cents += offset;
        }
        if self.hz.0 != cents.to_bits() {
            self.hz = (cents.to_bits(), crate::math::cents_to_hz(cents));
        }
        let hz = self.hz.1;
        // Pulse width: the set or controlled width, or each wave's duty, plus
        // the LFO, within the audible range.
        let width = if s.pulse_width.is_some() || s.pulse_width_lfo.is_some() {
            let base = get(ControlParameter::PulseWidth)
                .or(s.pulse_width.map(|w| w as f64))
                .map(|w| w / 100.0);
            let swing = lfo(s.pulse_width_lfo, ControlParameter::PulseWidthLfoDepth) / 100.0;
            Some((base, swing))
        } else {
            None
        };
        let next = |osc: &mut Oscillator, wave: Waveform, hz: f64| match (width, wave) {
            (Some((base, swing)), Waveform::Pulse(duty)) => osc.next_moving_pulse(
                (base.unwrap_or(duty.fraction()) + swing).clamp(MIN_PULSE_WIDTH, MAX_PULSE_WIDTH),
                hz,
                plan.rate,
            ),
            _ => osc.next(wave, hz, plan.rate),
        };
        let second = s.osc2.map(|o| {
            let level = get(ControlParameter::Osc2Level).unwrap_or(o.level as f64) / 100.0;
            // The pitch envelope, LFO and control, as one ratio.
            let mut cents = 0.0;
            if o.envelope_cents != 0 {
                self.osc2_level = if let Some((age, from)) = &mut self.osc2_released {
                    let release = frames(o.envelope.release_ms, plan.rate);
                    let level = if release == 0 {
                        0.0
                    } else {
                        *from * (1.0 - (*age as f64 / release as f64).min(1.0))
                    };
                    *age += 1;
                    level
                } else {
                    envelope(o.envelope, self.age, plan.rate)
                };
                cents += o.envelope_cents as f64 * self.osc2_level;
            }
            cents += lfo(o.lfo, ControlParameter::Osc2LfoDepth);
            if let Some(offset) = get(ControlParameter::Osc2PitchCents) {
                cents += offset;
            }
            let ratio = if cents == 0.0 {
                plan.osc2_ratio
            } else {
                plan.osc2_ratio * exp2(cents / 1200.0)
            };
            // A synced pulse takes the set width, without its LFO.
            let width = get(ControlParameter::PulseWidth)
                .or(s.pulse_width.map(|w| w as f64))
                .map(|w| w / 100.0);
            (o.waveform, level, ratio, o.sync, width)
        });
        // The morph table's position: the set or controlled base, plus the
        // envelope and LFO, within the frames.
        let table = plan.morph.as_ref().map(|m| {
            let t = &m.settings;
            let mut points = get(ControlParameter::TablePosition).unwrap_or(t.position as f64);
            if t.envelope_amount != 0 {
                self.table_level = if let Some((age, from)) = &mut self.table_released {
                    let release = frames(t.envelope.release_ms, plan.rate);
                    let level = if release == 0 {
                        0.0
                    } else {
                        *from * (1.0 - (*age as f64 / release as f64).min(1.0))
                    };
                    *age += 1;
                    level
                } else {
                    envelope(t.envelope, self.age, plan.rate)
                };
                points += t.envelope_amount as f64 * self.table_level;
            }
            points += lfo(t.lfo, ControlParameter::TableLfoDepth);
            (m, (points / 100.0).clamp(0.0, 1.0))
        });
        // The string machine's ensemble taps, shared by every layer.
        let delays = plan
            .strings
            .as_ref()
            .map(|st| (st, st.delays(clock, plan.rate)));
        let mut out = [0.0; 2];
        for i in 0..s.unison as usize {
            let layer = hz * plan.ratios[i];
            let mut pair = if let Some((m, position)) = table {
                let phase = self.oscillators[i].advance(layer, plan.rate);
                [m.sample(position, phase, layer, plan.rate as f64); 2]
            } else if let Some((st, delays)) = &delays {
                let phase = self.oscillators[i].advance(layer, plan.rate);
                let pair = st.sample(phase, self.odd[i], layer, plan.rate, delays);
                // The 16-foot divider flips at each wrap of the 8-foot phase.
                if self.oscillators[i].wrap().is_some() {
                    self.odd[i] = !self.odd[i];
                }
                pair
            } else {
                [next(&mut self.oscillators[i], wave, layer); 2]
            };
            if let Some((wave, level, ratio, sync, width)) = second {
                let hz = hz * plan.ratios[i] * ratio;
                let sample = if sync {
                    let reset = self.oscillators[i].wrap();
                    self.second[i].next_synced(wave, width, hz, plan.rate, reset)
                } else {
                    next(&mut self.second[i], wave, hz)
                } * level;
                for value in &mut pair {
                    *value += sample;
                }
            }
            let pan = plan.pans[i];
            out[0] += pair[0] / s.unison as f64 * (1.0 - pan.max(0.0));
            out[1] += pair[1] / s.unison as f64 * (1.0 + pan.min(0.0));
        }
        if let Some(sub) = s.sub {
            let level = get(ControlParameter::SubLevel).unwrap_or(sub.level as f64) / 100.0;
            let sample = self.sub.next(
                Waveform::Pulse(super::Duty::Half),
                hz * plan.sub_ratio,
                plan.rate,
            ) * level;
            out[0] += sample;
            out[1] += sample;
        }
        if let Some(f) = s.filter {
            self.filter_level = if let Some((age, from)) = &mut self.released {
                let release = frames(f.envelope.release_ms, plan.rate);
                let level = if release == 0 {
                    0.0
                } else {
                    *from * (1.0 - (*age as f64 / release as f64).min(1.0))
                };
                *age += 1;
                level
            } else {
                envelope(f.envelope, self.age, plan.rate)
            };
            let cents = f.envelope_cents as f64 * self.filter_level
                + (self.pitch + 900.0) * f.keytrack as f64 / 100.0
                + lfo(s.cutoff_lfo, ControlParameter::CutoffLfoDepth);
            let base = get(ControlParameter::CutoffHz).unwrap_or(f.cutoff_hz as f64);
            let key = (cents.to_bits(), base.to_bits(), plan.rate);
            if (self.coefficient.0, self.coefficient.1, self.coefficient.2) != key {
                let cutoff = (base * exp2(cents / 1200.0)).clamp(1.0, plan.rate as f64 * 0.45);
                let turns = cutoff / (2.0 * plan.rate as f64);
                self.coefficient = (key.0, key.1, key.2, sin_turns(turns) / cos_turns(turns));
            }
            let g = self.coefficient.3;
            let k = get(ControlParameter::ResonanceQ)
                .map_or_else(|| 100.0 / f.resonance as f64, |q| 1.0 / q);
            if f.mode == FilterMode::Ladder {
                // Q 0.5..=10 to feedback 0..=4.4.
                let q = get(ControlParameter::ResonanceQ).unwrap_or(f.resonance as f64 / 100.0);
                let feedback = (q - 0.5) * (MAX_LADDER_FEEDBACK / 9.5);
                let drive = exp2(f.drive as f64 * 0.24 * LOG2_10_OVER_20);
                for (state, value) in self.ladders.iter_mut().zip(&mut out) {
                    *value = state.sample(*value, g, feedback, drive);
                }
            } else {
                for (state, value) in self.filters.iter_mut().zip(&mut out) {
                    *value = state.sample(*value, f.mode, g, k);
                }
            }
        }
        let amp = s.amplitude_lfo.map_or(1.0, |l| {
            1.0 - (get(ControlParameter::AmplitudeLfoDepth).unwrap_or(l.depth as f64)
                + lfo(Some(l), ControlParameter::AmplitudeLfoDepth))
                / 200.0
        });
        let pan_lfo = lfo(s.pan_lfo, ControlParameter::PanLfoDepth);
        let pan = if let Some(p) = get(ControlParameter::Pan) {
            (p + pan_lfo / 100.0).clamp(-1.0, 1.0)
        } else {
            ((s.pan as f64 + pan_lfo) / 100.0).clamp(-1.0, 1.0)
        };
        out[0] *= amp * (1.0 - pan.max(0.0));
        out[1] *= amp * (1.0 + pan.min(0.0));
        self.age += 1;
        out
    }
}
fn frames(ms: u32, rate: u32) -> u64 {
    (ms as u64 * rate as u64 + 500) / 1000
}
fn envelope(e: Envelope, age: u64, rate: u32) -> f64 {
    let attack = frames(e.attack_ms, rate);
    let decay = frames(e.decay_ms, rate);
    let sustain = e.sustain as f64 / 100.0;
    if age < attack {
        age as f64 / attack as f64
    } else if age - attack < decay {
        1.0 - (1.0 - sustain) * (age - attack) as f64 / decay as f64
    } else {
        sustain
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_have_measured_pass_stop_and_resonance_responses() {
        let rate = 48000.0;
        let cutoff = 1000.0;
        let g = sin_turns(cutoff / (2.0 * rate)) / cos_turns(cutoff / (2.0 * rate));
        let response = |mode, q, freq| {
            let mut state = FilterState::default();
            let mut input = 0.0;
            let mut output = 0.0;
            for n in 0..24000 {
                let x = sin_turns(n as f64 * freq / rate);
                let y = state.sample(x, mode, g, 1.0 / q);
                if n > 12000 {
                    input += x * x;
                    output += y * y;
                }
            }
            (output / input).sqrt()
        };
        for mode in [
            FilterMode::LowPass,
            FilterMode::HighPass,
            FilterMode::BandPass,
        ] {
            for q in [0.5, 1.0, 4.0, 10.0] {
                let centre = response(mode, q, cutoff);
                let expected = if mode == FilterMode::BandPass { 1.0 } else { q };
                assert!(
                    (centre / expected - 1.0).abs() < 0.003,
                    "{mode:?} Q={q}: {centre}"
                );
            }
        }
        assert!(response(FilterMode::LowPass, 0.71, 125.0) > 0.98);
        assert!(response(FilterMode::LowPass, 0.71, 8000.0) < 0.02);
        assert!(response(FilterMode::HighPass, 0.71, 125.0) < 0.02);
        assert!(response(FilterMode::HighPass, 0.71, 8000.0) > 0.98);
        for freq in [125.0, 8000.0] {
            assert!(response(FilterMode::BandPass, 4.0, freq) < 0.04);
        }
    }
    /// The ladder's gain at `freq` for a small sine, with feedback `k`.
    fn ladder_response(k: f64, freq: f64, amplitude: f64, drive: f64) -> f64 {
        let rate = 48000.0;
        let g = sin_turns(1000.0 / (2.0 * rate)) / cos_turns(1000.0 / (2.0 * rate));
        let mut ladder = Ladder::default();
        let (mut input, mut output) = (0.0, 0.0);
        for n in 0..96000 {
            let x = amplitude * sin_turns(n as f64 * freq / rate);
            let y = ladder.sample(x, g, k, drive);
            if n >= 48000 {
                input += x * x;
                output += y * y;
            }
        }
        (output / input).sqrt()
    }
    #[test]
    fn the_ladder_has_its_designed_slope_cutoff_and_resonance() {
        let db = |gain: f64| 20.0 * gain.log10();
        // Without feedback: -12 dB at the cutoff, flat well below, and 24 dB per
        // octave well above.
        let small = 1e-3;
        assert!((db(ladder_response(0.0, 1000.0, small, 1.0)) + 12.04).abs() < 0.1);
        assert!(db(ladder_response(0.0, 50.0, small, 1.0)).abs() < 0.05);
        // Four prewarped one-pole stages: the analogue response with
        // frequencies warped by tan; about 24 dB per octave well above.
        let warp = |f: f64| (std::f64::consts::PI * f / 48000.0).tan();
        for f in [2000.0, 4000.0, 8000.0, 16000.0] {
            let want = -40.0 * (1.0 + (warp(f) / warp(1000.0)).powi(2)).log10();
            let got = db(ladder_response(0.0, f, small, 1.0));
            assert!((got - want).abs() < 0.2, "{f} Hz: {got} vs {want}");
        }
        let octave = db(ladder_response(0.0, 2000.0, small, 1.0))
            - db(ladder_response(0.0, 4000.0, small, 1.0));
        assert!(octave > 21.0, "{octave}");
        // With feedback k the cutoff gain is (1 + k) / (4 - k) (the analogue
        // ladder's H(j wc) = -1/4 in a loop, with the input compensation), and
        // the bass stays at unity.
        for k in [1.0, 2.0, 3.0, 3.5] {
            let peak = ladder_response(k, 1000.0, small, 1.0);
            assert!(
                (peak * (4.0 - k) / (1.0 + k) - 1.0).abs() < 0.03,
                "k={k}: {peak}"
            );
            let bass = ladder_response(k, 20.0, small, 1.0);
            assert!((bass - 1.0).abs() < 0.02, "k={k}: {bass}");
        }
        // Drive saturates loud input but leaves quiet input as without drive.
        let clean = ladder_response(0.0, 100.0, small, 1.0);
        let quiet = ladder_response(0.0, 100.0, small, 16.0);
        assert!((quiet / clean - 1.0).abs() < 0.001, "{quiet} vs {clean}");
        let loud = ladder_response(0.0, 100.0, 1.0, 16.0);
        assert!(loud / clean < 0.3, "{loud}");
    }
    #[test]
    fn the_ladder_self_oscillates_boundedly_and_survives_sweeps() {
        let rate = 48000.0;
        // At the top feedback a click starts a sustained tone at the cutoff.
        let g = sin_turns(1000.0 / (2.0 * rate)) / cos_turns(1000.0 / (2.0 * rate));
        let mut ladder = Ladder::default();
        let mut out = Vec::new();
        for n in 0..48000 {
            out.push(ladder.sample(if n == 0 { 1.0 } else { 0.0 }, g, MAX_LADDER_FEEDBACK, 1.0));
        }
        let late = &out[40000..];
        let peak = late.iter().fold(0.0f64, |m, x| m.max(x.abs()));
        assert!(peak > 0.1 && peak < 2.0 * LADDER_LIMIT, "{peak}");
        let crossings = late
            .windows(2)
            .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
            .count();
        let hz = crossings as f64 * rate / late.len() as f64;
        assert!((hz / 1000.0 - 1.0).abs() < 0.05, "{hz}");
        // Extreme drive, feedback and cutoff sweeps stay finite and bounded.
        let mut ladder = Ladder::default();
        for n in 0..200_000 {
            let turns =
                (20.0 + 21_580.0 * (0.5 + 0.5 * sin_turns(n as f64 * 7.0 / rate))) / (2.0 * rate);
            let g = sin_turns(turns) / cos_turns(turns);
            let x = if (n / 37) % 2 == 0 { 1.0 } else { -1.0 };
            let y = ladder.sample(x, g, MAX_LADDER_FEEDBACK, 16.0);
            assert!(y.is_finite() && y.abs() < 4.0 * LADDER_LIMIT, "{n}: {y}");
        }
    }
    #[test]
    fn glide_reaches_target_at_the_exact_prepared_duration() {
        let plan = WidePlan::new(
            Synthwave {
                voices: 1,
                glide_ms: 100,
                legato: true,
                ..Default::default()
            },
            1000,
            120,
            None,
            None,
        );
        let mut voice = WideVoice::new();
        voice.trigger(&plan, 0.0, false, false);
        voice.sample(&plan, Waveform::Triangle, 0.0, 0, None, None);
        voice.trigger(&plan, 1200.0, true, true);
        for frame in 0..=100 {
            voice.sample(&plan, Waveform::Triangle, 0.0, frame, None, None);
            assert!((voice.pitch - frame as f64 * 12.0).abs() < 1e-9);
        }
        voice.sample(&plan, Waveform::Triangle, 0.0, 101, None, None);
        assert_eq!(voice.pitch, 1200.0);
        voice.trigger(&plan, -1200.0, true, true);
        voice.sample(&plan, Waveform::Triangle, 0.0, 102, None, None);
        assert_eq!(voice.pitch, 1200.0);
    }
    #[test]
    fn modulation_extremes_remain_finite_at_supported_rate_edges() {
        for rate in [1000, 8000, 48000, 768000] {
            for mode in [
                FilterMode::LowPass,
                FilterMode::HighPass,
                FilterMode::BandPass,
                FilterMode::Ladder,
            ] {
                let plan = WidePlan::new(
                    Synthwave {
                        unison: 8,
                        detune: 100,
                        spread: 100,
                        filter: Some(VoiceFilter {
                            mode,
                            cutoff_hz: 96000,
                            resonance: 1000,
                            keytrack: 200,
                            envelope_cents: 9600,
                            drive: if mode == FilterMode::Ladder { 100 } else { 0 },
                            envelope: Envelope {
                                attack_ms: 1,
                                decay_ms: 2,
                                sustain: 0,
                                release_ms: 1,
                            },
                        }),
                        cutoff_lfo: Some(Lfo {
                            rate: LfoRate::MilliHertz(20000),
                            depth: 9600,
                        }),
                        pitch_lfo: Some(Lfo {
                            rate: LfoRate::MilliHertz(20000),
                            depth: 2400,
                        }),
                        ..Default::default()
                    },
                    rate,
                    999,
                    None,
                    None,
                );
                let mut voice = WideVoice::new();
                voice.trigger(&plan, -6900.0, false, false);
                for n in 0..4000 {
                    let frame = voice.sample(&plan, Waveform::Sawtooth, 0.0, n, None, None);
                    assert!(
                        frame.iter().all(|x| x.is_finite() && x.abs() < 1000.0),
                        "rate={rate} {mode:?}: {frame:?}"
                    );
                }
            }
        }
    }
}

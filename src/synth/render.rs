use super::chip::{ChipPlan, ChipVoice};
use super::controls::{
    self, ControlEvent, ControlId, ControlParameter, ControlReport, ControlState, ControlTarget,
    MAX_SYNTH_CONTROLS, Resolved, Values,
};
use super::drum::{DrumPlan, DrumVoice};
use super::fm::{FmPlan, FmVoice};
use super::pluck::{Pluck, PluckPlan, PluckVoice};
use super::prepared::{BeatClock, FrameScore, TempoMap};
use super::sampler::{SamplerPlan, SamplerVoice};
use super::score::{Instrument, Score};
use super::synthwave::{WidePlan, WideVoice};
use super::wave::{Aliasing, Duty, Oscillator, Waveform};
use crate::interp::SincBank;
use crate::math::cents_to_hz;
use crate::{Audio, Error, Limits, Result};
use std::sync::Arc;

/// `Event::zone` of a note that no sampler zone plays.
const NO_ZONE: u16 = u16::MAX;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderOptions {
    pub aliasing: Aliasing,
    /// Times the loop section repeats after the first pass through the song, or
    /// `None` to loop forever (incremental rendering only). The default is `Some(0)`.
    pub loops: Option<u32>,
    /// Linear gain applied to the sum of the channels. The default, 0.25, lets
    /// four channels at full volume reach 1.0.
    pub gain: f32,
    /// Makes every repeat of the loop section render the same samples as the first
    /// repeat. On the first return to the loop point the synth saves the whole
    /// state of every voice (oscillator phases, noise registers, envelopes, tails,
    /// filters, pluck strings, voice-stealing order); every later return restores
    /// it, and the synthwave and FM LFOs replay the first repeat's clock. The render
    /// is unchanged up to the second return. There, a sound that would have run on
    /// differently jumps back to its state at the first return, exactly as a
    /// first repeat exported as a game loop does when it wraps. The default,
    /// `false`, keeps renders unchanged.
    pub periodic_loops: bool,
}
impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            aliasing: Aliasing::BandLimited,
            loops: Some(0),
            gain: 0.25,
            periodic_loops: false,
        }
    }
}

impl Score {
    /// Renders the song once through, followed by the release of its last notes.
    pub fn render(&self, sample_rate: u32) -> Result<Audio> {
        self.render_with(sample_rate, &RenderOptions::default())
    }
    /// Renders the song into mono audio. Equal to concatenating every chunk of a [`Synth`].
    pub fn render_with(&self, sample_rate: u32, options: &RenderOptions) -> Result<Audio> {
        self.render_channels(sample_rate, options, false)
    }
    /// Renders stereo, preserving synthwave unison spread and pan. Legacy channels
    /// are duplicated to left/right. No automatic limiting is applied.
    pub fn render_stereo(&self, sample_rate: u32) -> Result<Audio> {
        self.render_stereo_with(sample_rate, &RenderOptions::default())
    }
    pub fn render_stereo_with(&self, sample_rate: u32, options: &RenderOptions) -> Result<Audio> {
        self.render_channels(sample_rate, options, true)
    }
    fn render_channels(
        &self,
        sample_rate: u32,
        options: &RenderOptions,
        stereo: bool,
    ) -> Result<Audio> {
        let mut synth = if stereo {
            Synth::new_stereo(self, sample_rate, options)?
        } else {
            Synth::new(self, sample_rate, options)?
        };
        let frames = synth
            .max_frames()
            .ok_or_else(|| Error::invalid("Cannot render an endless loop offline"))?;
        let frames = usize::try_from(frames).map_err(|_| Error::limit("Song is too long"))?;
        let channels = synth.channels();
        Limits::default().check(frames, channels, sample_rate)?;
        let mut samples = vec![0.0; frames * channels];
        let written = synth.fill(&mut samples);
        samples.truncate(written * channels);
        if channels == 1 {
            Audio::new(vec![samples], sample_rate)
        } else {
            Audio::new(
                (0..channels)
                    .map(|c| samples.iter().skip(c).step_by(channels).copied().collect())
                    .collect(),
                sample_rate,
            )
        }
    }
}

#[derive(Clone, Debug)]
struct Plan {
    wide: Option<WidePlan>,
    /// Size of the track's voice pool for this instrument's notes: synthwave voices,
    /// or the opt-in voices of a wavetable source. Zero uses the single legacy voice.
    voices: usize,
    chip: Option<ChipPlan>,
    drum: Option<DrumPlan>,
    fm: Option<FmPlan>,
    pluck: Option<PluckPlan>,
    sampler: Option<SamplerPlan>,
    waveform: Waveform,
    attack: u64,
    decay: u64,
    sustain: f64,
    release: u64,
    /// Multi-stage envelope (#73): each stage's length in samples and target level.
    stages: [(u64, f64); crate::synth::MAX_ENVELOPE_STAGES],
    stage_count: usize,
    volume: f64,
    slide: f64,
    vibrato: Option<(f64, u64, u64)>,
    arpeggio: Option<(Vec<i8>, u64)>,
    duty_sweep: Option<(Vec<Duty>, u64)>,
}
impl Plan {
    fn control_base(&self, parameter: ControlParameter) -> Option<f64> {
        use ControlParameter::*;
        if let Some(sampler) = &self.sampler {
            return match parameter {
                Expression => Some(1.0),
                Pan => Some(sampler.pan),
                _ => None,
            };
        }
        if let Some(pluck) = &self.pluck {
            return match parameter {
                Expression => Some(1.0),
                Pan => Some(pluck.settings.pan as f64 / 100.0),
                _ => None,
            };
        }
        if let Some(fm) = &self.fm {
            let s = &fm.settings;
            let tremolo = (s.operators.iter().flatten()).any(|o| o.amplitude_sensitivity > 0);
            return match parameter {
                Expression => Some(1.0),
                Pan => Some(s.pan as f64 / 100.0),
                PitchCents => Some(0.0),
                FmFeedback => Some(s.feedback as f64),
                FmLfoPitchDepth if s.lfo.pitch_depth > 0 => Some(s.lfo.pitch_depth as f64),
                FmLfoAmplitudeDepth if s.lfo.amplitude_depth > 0 && tremolo => {
                    Some(s.lfo.amplitude_depth as f64)
                }
                p => s.operators[p.fm_operator()?].map(|o| o.level as f64),
            };
        }
        match parameter {
            Expression => Some(1.0),
            Pan => Some(
                self.wide
                    .as_ref()
                    .map_or(0.0, |p| p.settings.pan as f64 / 100.0),
            ),
            _ => {
                let s = self.wide.as_ref()?.settings;
                match parameter {
                    CutoffHz => Some(s.filter?.cutoff_hz as f64),
                    ResonanceQ => Some(s.filter?.resonance as f64 / 100.0),
                    PitchCents => Some(0.0),
                    PitchLfoDepth => Some(s.pitch_lfo?.depth as f64),
                    CutoffLfoDepth => Some(s.cutoff_lfo?.depth as f64),
                    AmplitudeLfoDepth => Some(s.amplitude_lfo?.depth as f64),
                    PanLfoDepth => Some(s.pan_lfo?.depth as f64),
                    PulseWidth => Some(s.pulse_width? as f64),
                    PulseWidthLfoDepth => Some(s.pulse_width_lfo?.depth as f64),
                    Osc2Level => Some(s.osc2?.level as f64),
                    SubLevel => Some(s.sub?.level as f64),
                    Osc2PitchCents => s.osc2.map(|_| 0.0),
                    Osc2LfoDepth => Some(s.osc2?.lfo?.depth as f64),
                    TablePosition => Some(self.wide.as_ref()?.morph()?.position as f64),
                    TableLfoDepth => Some(self.wide.as_ref()?.morph()?.lfo?.depth as f64),
                    _ => None,
                }
            }
        }
    }
    /// `bank` holds the interpolation tables that sampler instruments share; it is
    /// `Some` whenever the instrument is a sampler.
    fn new(
        instrument: &Instrument,
        rate: u32,
        tempo: u16,
        ticks: u16,
        bank: Option<&Arc<SincBank>>,
    ) -> Self {
        let samples = |ms: u32| (ms as u64 * rate as u64 + 500) / 1000;
        let step = |ms: u32| samples(ms).max(1);
        let e = instrument.envelope;
        Self {
            // A wavetable source with synthwave `voices` keeps its chip rendering and
            // only borrows the voice pool; validation admits no other combination.
            wide: instrument
                .synthwave
                .filter(|_| instrument.chip.is_none())
                .map(|s| {
                    WidePlan::new(
                        s,
                        rate,
                        tempo,
                        instrument.morph.as_ref(),
                        instrument.strings,
                    )
                }),
            voices: match (
                instrument.synthwave,
                &instrument.fm,
                instrument.pluck,
                &instrument.sampler,
            ) {
                (.., Some(s)) => s.voices as usize,
                (Some(s), ..) => s.voices as usize,
                (_, Some(f), ..) => f.voices as usize,
                (_, _, Some(p), _) => p.voices as usize,
                _ => 0,
            },
            chip: instrument
                .chip
                .as_ref()
                .map(|chip| ChipPlan::new(chip, rate, tempo, ticks)),
            drum: instrument.drum.map(|d| DrumPlan::new(d, rate)),
            fm: instrument.fm.map(|f| FmPlan::new(f, rate, tempo)),
            pluck: instrument.pluck.map(|p| PluckPlan::new(p, rate)),
            sampler: instrument.sampler.as_ref().map(|s| {
                let bank = bank.expect("sampler plans get the shared tables");
                SamplerPlan::new(s, rate, Arc::clone(bank))
            }),
            waveform: instrument.waveform,
            attack: samples(e.attack_ms),
            decay: samples(e.decay_ms),
            sustain: instrument
                .stages
                .map_or(e.sustain as f64 / 100.0, |s| s.sustain()),
            release: samples(e.release_ms),
            stages: {
                let mut stages = [(0, 0.0); crate::synth::MAX_ENVELOPE_STAGES];
                for (to, s) in stages
                    .iter_mut()
                    .zip(instrument.stages.iter().flat_map(|s| s.stages()))
                {
                    *to = (samples(s.ms), s.level as f64 / 100.0);
                }
                stages
            },
            stage_count: instrument.stages.map_or(0, |s| s.stages().len()),
            volume: instrument.volume as f64 / 15.0,
            slide: instrument.slide as f64 / rate as f64,
            vibrato: instrument
                .vibrato
                .map(|v| (v.depth_cents as f64, step(v.period_ms), samples(v.delay_ms))),
            arpeggio: instrument
                .arpeggio
                .as_ref()
                .map(|a| (a.offsets.clone(), step(a.step_ms))),
            duty_sweep: instrument
                .duty_sweep
                .as_ref()
                .map(|d| (d.duties.clone(), step(d.step_ms))),
        }
    }
    /// Frames a note of this instrument can sound after its gate ends.
    fn tail(&self) -> u64 {
        self.release
            .max(self.drum.as_ref().map_or(0, |d| d.frames))
            .max(self.fm.as_ref().map_or(0, |f| f.tail))
            .max(self.pluck.as_ref().map_or(0, |p| p.tail))
    }
    fn modulated(&self) -> bool {
        self.slide != 0.0 || self.vibrato.is_some() || self.arpeggio.is_some()
    }
    fn cents(&self, base: f64, elapsed: u64) -> f64 {
        let mut cents = base + self.slide * elapsed as f64;
        if let Some((depth, period, delay)) = self.vibrato {
            if elapsed >= delay {
                let phase = ((elapsed - delay) % period) as f64 / period as f64;
                cents += depth * crate::math::sin_turns(phase);
            }
        }
        if let Some((offsets, step)) = &self.arpeggio {
            cents += offsets[(elapsed / step) as usize % offsets.len()] as f64 * 100.0;
        }
        cents
    }
    fn waveform(&self, elapsed: u64) -> Waveform {
        match (&self.duty_sweep, self.waveform) {
            (Some((duties, step)), Waveform::Pulse(_)) if elapsed >= *step => {
                let index = (elapsed / step - 1).min(duties.len() as u64 - 1) as usize;
                Waveform::Pulse(duties[index])
            }
            (_, waveform) => waveform,
        }
    }
}

/// A note scheduled in samples.
#[derive(Clone, Copy, Debug)]
struct Event {
    note: usize,
    on: u64,
    off: u64,
    cents: f64,
    instrument: usize,
    amplitude: f64,
    /// Channel volume alone: FM takes velocity through its operators.
    volume: f64,
    velocity: u8,
    /// The sampler zone the note plays, chosen before rendering, or [`NO_ZONE`].
    zone: u16,
}

/// The interpolation tables that the sampler instruments of a synth share, built
/// once when any instrument is a sampler.
fn sinc_bank<'a>(mut instruments: impl Iterator<Item = &'a Instrument>) -> Option<Arc<SincBank>> {
    instruments
        .any(|i| i.sampler.is_some())
        .then(|| Arc::new(SincBank::new()))
}

/// Chooses the sampler zone of every note of a track, in order, so round robin
/// counts and seeded draws are fixed before rendering. Returns the frames the
/// longest one-shot note sounds, which can outlast its gate.
fn assign_zones(events: &mut [Event], plans: &[Plan], track: usize) -> u64 {
    let mut counters: Vec<Vec<u32>> = vec![Vec::new(); plans.len()];
    let mut longest = 0;
    for event in events.iter_mut() {
        if let Some(sampler) = &plans[event.instrument].sampler {
            let counters = &mut counters[event.instrument];
            counters.resize(sampler.zones.len(), 0);
            let midi = (event.cents / 100.0).round() as i64 + 69;
            event.zone = sampler
                .select(midi as u8, event.velocity, track, event.note, counters)
                .unwrap_or(NO_ZONE);
            if sampler.one_shot && event.zone != NO_ZONE {
                longest = longest.max(sampler.sound_frames(event.zone, event.cents));
            }
        }
    }
    longest
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
    /// A stage of a multi-stage envelope (#73).
    Step(u8),
}

#[derive(Clone, Debug)]
struct Voice {
    wide: WideVoice,
    started: u64,
    chip: ChipVoice,
    drum: DrumVoice,
    drumming: bool,
    fm: FmVoice,
    fming: bool,
    pluck: PluckVoice,
    plucking: bool,
    sampler: SamplerVoice,
    sampling: bool,
    oscillator: Oscillator,
    event: Option<Event>,
    held: bool,
    stage: Stage,
    position: u64,
    from: f64,
    level: f64,
    elapsed: u64,
    frequency: f64,
    beat_start: Option<u128>,
}
impl Voice {
    fn new(aliasing: Aliasing) -> Self {
        Self {
            wide: WideVoice::new(),
            started: 0,
            chip: ChipVoice::new(aliasing),
            drum: DrumVoice::new(aliasing),
            drumming: false,
            fm: FmVoice::new(),
            fming: false,
            pluck: PluckVoice::default(),
            plucking: false,
            sampler: SamplerVoice::default(),
            sampling: false,
            oscillator: Oscillator::new(aliasing),
            event: None,
            held: false,
            stage: Stage::Idle,
            position: 0,
            from: 0.0,
            level: 0.0,
            elapsed: 0,
            frequency: 0.0,
            beat_start: None,
        }
    }
    fn start(&mut self, event: Event, plans: &[Plan]) {
        let active = self.active();
        let plan = &plans[event.instrument];
        let legato = (plan.wide.as_ref().is_some_and(|p| p.settings.legato)
            || plan.fm.as_ref().is_some_and(|p| p.settings.legato)
            || plan.pluck.as_ref().is_some_and(|p| p.settings.legato))
            && active
            && self.held
            && self
                .event
                .is_some_and(|old| old.instrument == event.instrument && old.off == event.on);
        // A pooled voice that is free starts from silence, even if a release without
        // a tail left its last level behind. A pooled wavetable note always attacks
        // from silence, also on a stolen voice: stealing cuts the old note.
        let plan = &plans[event.instrument];
        if plan.voices > 0 && (!active || plan.wide.is_none()) {
            self.level = 0.0;
        }
        if let Some(plan) = &plans[event.instrument].wide {
            // Glide starts from the synthwave pitch, which only a synthwave note sets:
            // a voice last used by a pooled wavetable note has none to glide from.
            let gliding = active
                && self
                    .event
                    .is_some_and(|old| plans[old.instrument].wide.is_some());
            self.wide.trigger(plan, event.cents, gliding, legato);
        }
        let was_fm = std::mem::replace(&mut self.fming, plan.fm.is_some());
        let was_pluck = std::mem::replace(&mut self.plucking, plan.pluck.is_some());
        self.sampling = plan.sampler.is_some();
        if let Some(sampler) = &plan.sampler {
            // The envelope below starts from silence: a pooled voice always does.
            self.sampler.trigger(sampler, event.zone, event.cents);
        }
        if let Some(pluck) = &plan.pluck {
            self.pluck.trigger(
                pluck,
                event.cents,
                event.amplitude,
                event.velocity,
                event.note,
                legato && was_pluck,
            );
            self.event = Some(event);
            self.held = true;
            self.stage = Stage::Idle;
            self.drumming = false;
            return;
        }
        if let Some(fm) = &plan.fm {
            // Only another FM note leaves a pitch and envelopes to continue from.
            if !was_fm {
                self.fm = FmVoice::new();
            }
            self.fm
                .trigger(fm, event.cents, event.velocity, active && was_fm, legato);
            self.event = Some(event);
            self.held = true;
            self.stage = Stage::Idle;
            self.drumming = false;
            return;
        }
        self.event = Some(event);
        self.held = true;
        if legato {
            return;
        }
        // Stages start from silence on an idle voice, whatever an instant release
        // left in its level. An ADSR voice keeps the level through a restart on
        // the release's own frame (a loop point), and loses it once it has sat
        // idle for a frame (see `sample`, #188).
        let stages = plans[event.instrument].stage_count > 0;
        if stages && !active {
            self.level = 0.0;
        }
        self.stage = if stages {
            Stage::Step(0)
        } else {
            Stage::Attack
        };
        self.position = 0;
        self.from = self.level;
        self.elapsed = 0;
        self.beat_start = None;
        self.frequency = cents_to_hz(event.cents);
        if plans[event.instrument].chip.is_some() {
            self.chip.reset();
        }
        self.drumming = plans[event.instrument].drum.is_some();
        if let Some(drum) = &plans[event.instrument].drum {
            self.level = 0.0;
            self.drum
                .trigger(drum, crate::math::exp2((event.cents + 900.0) / 1200.0));
        }
    }
    fn release(&mut self, plans: &[Plan]) {
        self.held = false;
        self.wide.release();
        if self.plucking {
            if let Some(pluck) = self.event.and_then(|e| plans[e.instrument].pluck.as_ref()) {
                self.pluck.release(pluck);
            }
            return;
        }
        if self.fming {
            if let Some(fm) = self.event.and_then(|e| plans[e.instrument].fm.as_ref()) {
                self.fm.release(fm);
            }
            return;
        }
        if self.drumming {
            return;
        }
        // A one-shot sampler note plays its zone to the end.
        if self.sampling
            && self
                .event
                .and_then(|e| plans[e.instrument].sampler.as_ref())
                .is_some_and(|s| s.one_shot)
        {
            return;
        }
        if self.stage != Stage::Idle {
            let release = self.event.map_or(0, |e| plans[e.instrument].release);
            self.stage = if release == 0 {
                Stage::Idle
            } else {
                Stage::Release
            };
            self.position = 0;
            self.from = self.level;
            // A staged note's release of 0 cuts it to silence, so whatever plays
            // next on the voice starts from there.
            if release == 0
                && self
                    .event
                    .is_some_and(|e| plans[e.instrument].stage_count > 0)
            {
                self.level = 0.0;
            }
        }
    }
    fn envelope(&mut self, plan: &Plan) -> f64 {
        let level = loop {
            let p = self.position as f64;
            match self.stage {
                Stage::Attack if self.position < plan.attack => {
                    break self.from + (1.0 - self.from) * p / plan.attack as f64;
                }
                Stage::Attack => (self.stage, self.position) = (Stage::Decay, 0),
                Stage::Decay if self.position < plan.decay => {
                    break 1.0 - (1.0 - plan.sustain) * p / plan.decay as f64;
                }
                Stage::Decay => self.stage = Stage::Sustain,
                Stage::Step(i) => {
                    let i = i as usize;
                    let (length, target) = plan.stages[i];
                    if self.position < length {
                        let start = if i == 0 {
                            self.from
                        } else {
                            plan.stages[i - 1].1
                        };
                        break start + (target - start) * p / length as f64;
                    }
                    self.position = 0;
                    self.stage = if i + 1 < plan.stage_count {
                        Stage::Step(i as u8 + 1)
                    } else {
                        Stage::Sustain
                    };
                }
                Stage::Sustain => break plan.sustain,
                Stage::Release if self.position < plan.release => {
                    break self.from * (1.0 - p / plan.release as f64);
                }
                Stage::Release | Stage::Idle => break 0.0,
            }
        };
        self.position += 1;
        if self.stage == Stage::Release && self.position >= plan.release {
            self.stage = Stage::Idle;
            self.level = 0.0;
        } else {
            self.level = level;
        }
        level
    }
    fn sample(
        &mut self,
        plans: &[Plan],
        rate: u32,
        musical: Option<BeatClock>,
        controls: Option<Values>,
    ) -> f64 {
        let Some(event) = self.event else {
            return 0.0;
        };
        let plan = &plans[event.instrument];
        let expression = controls.and_then(|c| c.get(ControlParameter::Expression));
        let express = |sample| expression.map_or(sample, |gain| sample * gain);
        if let Some(drum) = &plan.drum {
            return express(self.drum.sample(drum) * event.amplitude * plan.volume);
        }
        if self.stage == Stage::Idle {
            // A frame of silence: whatever plays next attacks from it (#188).
            self.level = 0.0;
            return 0.0;
        }
        let level = self.envelope(plan);
        let frequency = if plan.modulated() {
            cents_to_hz(plan.cents(event.cents, self.elapsed))
        } else {
            self.frequency
        };
        let waveform = plan.waveform(self.elapsed);
        if let Some(chip) = &plan.chip {
            let relative = musical.map(|clock| BeatClock {
                numerator: clock.numerator - *self.beat_start.get_or_insert(clock.numerator),
                ..clock
            });
            let frequency = chip.frequency(frequency, self.elapsed, relative);
            let (sample, finished) =
                self.chip
                    .sample(chip, waveform, frequency, self.elapsed, relative);
            let gain = chip.gain(
                level * event.amplitude * plan.volume,
                self.elapsed,
                relative,
            );
            self.elapsed += 1;
            if finished {
                self.stage = Stage::Idle;
                self.level = 0.0;
            }
            return express(sample * gain);
        }
        self.elapsed += 1;
        express(
            self.oscillator.next(waveform, frequency, rate) * level * event.amplitude * plan.volume,
        )
    }
    /// Becomes a copy of `other` without allocating: the pluck delay lines are
    /// copied into this voice's own, which are as long.
    fn copy_from(&mut self, other: &Voice) {
        let Voice {
            wide,
            started,
            chip,
            drum,
            drumming,
            fm,
            fming,
            pluck,
            plucking,
            sampler,
            sampling,
            oscillator,
            event,
            held,
            stage,
            position,
            from,
            level,
            elapsed,
            frequency,
            beat_start,
        } = other;
        self.wide = wide.clone();
        self.started = *started;
        self.chip = chip.clone();
        self.drum = drum.clone();
        self.drumming = *drumming;
        self.fm = fm.clone();
        self.fming = *fming;
        self.pluck.copy_from(pluck);
        self.plucking = *plucking;
        self.sampler = *sampler;
        self.sampling = *sampling;
        self.oscillator = oscillator.clone();
        self.event = *event;
        self.held = *held;
        self.stage = *stage;
        self.position = *position;
        self.from = *from;
        self.level = *level;
        self.elapsed = *elapsed;
        self.frequency = *frequency;
        self.beat_start = *beat_start;
    }
    fn active(&self) -> bool {
        if self.plucking {
            self.pluck.active()
        } else if self.fming {
            self.fm.active()
        } else if self.drumming {
            self.drum.active()
        } else {
            self.stage != Stage::Idle
        }
    }
    fn sample_stereo(
        &mut self,
        plans: &[Plan],
        rate: u32,
        clock: u64,
        musical: Option<BeatClock>,
        controls: Option<Values>,
    ) -> [f64; 2] {
        let Some(event) = self.event else {
            return [0.0; 2];
        };
        let plan = &plans[event.instrument];
        if let Some(pluck) = &plan.pluck {
            let expression = controls
                .and_then(|c| c.get(ControlParameter::Expression))
                .unwrap_or(1.0);
            let pan = controls
                .and_then(|c| c.get(ControlParameter::Pan))
                .unwrap_or(pluck.settings.pan as f64 / 100.0);
            let sample = self.pluck.sample(pluck) * plan.volume * expression;
            return [sample * (1.0 - pan.max(0.0)), sample * (1.0 + pan.min(0.0))];
        }
        if let Some(fm) = &plan.fm {
            let expression = controls
                .and_then(|c| c.get(ControlParameter::Expression))
                .unwrap_or(1.0);
            let gain = event.volume * plan.volume * expression;
            return self
                .fm
                .sample(fm, clock, musical, controls)
                .map(|side| side * gain);
        }
        if let Some(sampler) = &plan.sampler {
            if self.stage == Stage::Idle {
                self.level = 0.0;
                return [0.0; 2];
            }
            let level = self.envelope(plan);
            let Some([l, r]) = self.sampler.next(sampler) else {
                // The zone ended: the voice is free, and its next note attacks
                // from silence.
                self.stage = Stage::Idle;
                self.level = 0.0;
                return [0.0; 2];
            };
            let zone = &sampler.zones[self.sampler.zone()];
            let expression = controls
                .and_then(|c| c.get(ControlParameter::Expression))
                .unwrap_or(1.0);
            let pan = (controls
                .and_then(|c| c.get(ControlParameter::Pan))
                .unwrap_or(sampler.pan)
                + zone.pan)
                .clamp(-1.0, 1.0);
            let gain = level * event.amplitude * plan.volume * zone.gain * expression;
            self.elapsed += 1;
            return [
                l * gain * (1.0 - pan.max(0.0)),
                r * gain * (1.0 + pan.min(0.0)),
            ];
        }
        let Some(wide) = &plan.wide else {
            let sample = self.sample(plans, rate, musical, controls);
            return controls
                .and_then(|c| c.get(ControlParameter::Pan))
                .map_or([sample; 2], |pan| {
                    [sample * (1.0 - pan.max(0.0)), sample * (1.0 + pan.min(0.0))]
                });
        };
        if self.stage == Stage::Idle {
            self.level = 0.0;
            return [0.0; 2];
        }
        let gain = self.envelope(plan) * event.amplitude * plan.volume;
        let offset = plan.cents(0.0, self.elapsed);
        let mut result = self.wide.sample(
            wide,
            plan.waveform(self.elapsed),
            offset,
            clock,
            musical,
            controls,
        );
        if let Some(expression) = controls.and_then(|c| c.get(ControlParameter::Expression)) {
            for value in &mut result {
                *value *= expression;
            }
        }
        self.elapsed += 1;
        for value in &mut result {
            *value *= gain;
        }
        result
    }
}

/// A track's voice pool. Voices that play plucked strings get a delay line long
/// enough for the lowest plucked note on the track; nothing allocates later.
fn pool(
    events: &[Event],
    plans: &[Plan],
    count: usize,
    rate: u32,
    aliasing: Aliasing,
) -> Vec<Voice> {
    let line = events
        .iter()
        .filter(|e| plans[e.instrument].pluck.is_some())
        .map(|e| Pluck::line_len(rate, e.cents))
        .max();
    (0..count)
        .map(|_| {
            let mut voice = Voice::new(aliasing);
            if let Some(len) = line {
                voice.pluck.allocate(len);
            }
            voice
        })
        .collect()
}

#[derive(Clone, Debug)]
struct Track {
    events: Vec<Event>,
    next: usize,
    /// First event at or after the loop start, and an event sounding across it.
    loop_next: usize,
    loop_carry: Option<Event>,
    /// With periodic loops, the state of `voice` and then `poly` on the first
    /// return to the loop point, which every later return restores.
    loop_state: Vec<Voice>,
    voice: Voice,
    poly: Vec<Voice>,
    poly_carry: Vec<Event>,
}
impl Track {
    fn trigger(&mut self, event: Event, plans: &[Plan], clock: u64) {
        if let Some(sampler) = &plans[event.instrument].sampler {
            // A note outside every zone is silent and takes no voice.
            if event.zone == NO_ZONE {
                return;
            }
            let cut = sampler.zones[event.zone as usize].cut;
            if cut > 0 {
                for voice in &mut self.poly {
                    if !voice.sampling || !voice.active() {
                        continue;
                    }
                    let plan = voice
                        .event
                        .and_then(|e| plans[e.instrument].sampler.as_ref());
                    if let Some(s) = plan.filter(|s| s.zones[voice.sampler.zone()].cut == cut) {
                        voice.sampler.choke(s);
                    }
                }
            }
        }
        let limit = plans[event.instrument].voices;
        if limit > 0 {
            if self.voice.held {
                self.voice.release(plans);
            }
            for voice in self.poly.iter_mut().skip(limit) {
                voice.stage = Stage::Idle;
                voice.held = false;
                voice.level = 0.0;
                voice.fming = false;
                voice.plucking = false;
                voice.sampling = false;
                voice.pluck.clear();
            }
            let voices = &mut self.poly[..limit];
            let slot = voices.iter().position(|v| !v.active()).unwrap_or_else(|| {
                voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(i, v)| (v.held, v.started, *i))
                    .unwrap()
                    .0
            });
            voices[slot].start(event, plans);
            voices[slot].started = clock;
        } else {
            for voice in &mut self.poly {
                if voice.held {
                    voice.release(plans);
                }
            }
            self.voice.start(event, plans);
        }
    }
    fn release(&mut self, plans: &[Plan]) {
        if self.voice.held {
            self.voice.release(plans);
        }
        for voice in &mut self.poly {
            if voice.held {
                voice.release(plans);
            }
        }
    }
    fn active(&self) -> bool {
        self.voice.active() || self.poly.iter().any(Voice::active)
    }
}

/// Incremental, allocation-free rendering of a [`Score`] or [`FrameScore`] into
/// mono or stereo frames.
///
/// All memory is allocated by the constructors, including [`Synth::from_frames`].
/// [`Synth::fill`] allocates nothing,
/// takes no lock and does not block, so it can run on an audio thread. The samples
/// do not depend on how the output is split into chunks, and are identical on every
/// platform: pitch and vibrato use the crate's own polynomials, not `sin` or `exp`.
///
/// At the song's end it continues from the loop point while loops remain. A note
/// that sounds across the loop point restarts there on every repeat. After the last
/// pass it renders the release of the sounding notes, then finishes.
#[derive(Clone, Debug)]
pub struct Synth {
    rate: u32,
    channels: usize,
    aliasing: Aliasing,
    gain: f64,
    plans: Vec<Plan>,
    tracks: Vec<Track>,
    song_end: u64,
    loop_start: u64,
    loops: Option<u32>,
    loops_left: Option<u32>,
    periodic: bool,
    /// Whether the tracks' `loop_state` holds the first return's state.
    captured: bool,
    /// Frames the LFO clock lags `produced` by: one loop body per return after
    /// the first, so every repeat replays the first repeat's clock.
    lap_offset: u64,
    position: u64,
    ending: bool,
    finished: bool,
    produced: u64,
    max_release: u64,
    tempo_map: Option<TempoMap>,
    controls: Option<ControlState>,
}
impl Synth {
    pub fn new(score: &Score, sample_rate: u32, options: &RenderOptions) -> Result<Self> {
        Self::with_channels(score, sample_rate, options, 1)
    }
    /// Builds a stereo renderer, with interleaved output through `fill` and the
    /// mixer's `Stream` adapter. Preparation may allocate; fill/reset do not.
    pub fn new_stereo(score: &Score, sample_rate: u32, options: &RenderOptions) -> Result<Self> {
        Self::with_channels(score, sample_rate, options, 2)
    }
    fn with_channels(
        score: &Score,
        sample_rate: u32,
        options: &RenderOptions,
        channels: usize,
    ) -> Result<Self> {
        Limits::default().check(0, 1, sample_rate)?;
        if !options.gain.is_finite() {
            return Err(Error::invalid("Gain must be finite"));
        }
        let to_samples = |tick: u64| {
            (tick as u128 * sample_rate as u128 * 60
                / (score.tempo() as u128 * score.ticks_per_quarter() as u128)) as u64
        };
        let bank = sinc_bank(score.instruments().iter().map(|(_, i)| i));
        let plans: Vec<Plan> = score
            .instruments()
            .iter()
            .map(|(_, i)| {
                Plan::new(
                    i,
                    sample_rate,
                    score.tempo(),
                    score.ticks_per_quarter(),
                    bank.as_ref(),
                )
            })
            .collect();
        let song_end = to_samples(score.length_ticks());
        let loop_start = to_samples(score.loop_tick().unwrap_or(0));
        if options.loops.is_none() && loop_start >= song_end {
            return Err(Error::invalid(
                "Cannot loop forever over an empty loop section",
            ));
        }
        let mut sounding = 0;
        let tracks = score
            .channels()
            .iter()
            .enumerate()
            .map(|(track, channel)| {
                let mut events: Vec<Event> = channel
                    .notes()
                    .iter()
                    .enumerate()
                    .map(|(note, n)| {
                        let on = to_samples(n.start);
                        let end = to_samples(n.start + n.length);
                        Event {
                            note,
                            on,
                            off: on + (end - on) * n.gate as u64 / 8,
                            cents: (n.pitch.midi() as f64 - 69.0) * 100.0,
                            instrument: n.instrument,
                            amplitude: if n.velocity == 127 {
                                n.volume as f64 / 15.0
                            } else {
                                (n.volume as f64 / 15.0) * (n.velocity as f64 / 127.0)
                            },
                            volume: n.volume as f64 / 15.0,
                            velocity: n.velocity,
                            zone: NO_ZONE,
                        }
                    })
                    .collect();
                sounding = sounding.max(assign_zones(&mut events, &plans, track));
                let loop_next = events.partition_point(|e| e.on < loop_start);
                let loop_carry = loop_next
                    .checked_sub(1)
                    .map(|i| events[i])
                    .filter(|e| {
                        e.off > loop_start
                            && plans[e.instrument].drum.is_none()
                            && plans[e.instrument].voices == 0
                    })
                    .map(|e| Event {
                        on: loop_start,
                        ..e
                    });
                let poly_count = events
                    .iter()
                    .map(|e| plans[e.instrument].voices)
                    .max()
                    .unwrap_or(0);
                let poly = pool(&events, &plans, poly_count, sample_rate, options.aliasing);
                let poly_carry = events
                    .iter()
                    .filter(|e| {
                        e.on < loop_start && e.off > loop_start && plans[e.instrument].voices > 0
                    })
                    .map(|e| Event {
                        on: loop_start,
                        ..*e
                    })
                    .collect();
                // Only a second return restores, so fewer loops need no copy.
                let restores = options.loops.is_none_or(|n| n >= 2);
                Track {
                    events,
                    next: 0,
                    loop_next,
                    loop_carry,
                    // Copies of fresh voices, with pluck lines as long as the pool's.
                    loop_state: if options.periodic_loops && restores && loop_start < song_end {
                        std::iter::once(Voice::new(options.aliasing))
                            .chain(poly.iter().cloned())
                            .collect()
                    } else {
                        Vec::new()
                    },
                    voice: Voice::new(options.aliasing),
                    poly,
                    poly_carry,
                }
            })
            .collect();
        Ok(Self {
            rate: sample_rate,
            channels,
            aliasing: options.aliasing,
            gain: options.gain as f64,
            max_release: plans
                .iter()
                .map(Plan::tail)
                .max()
                .unwrap_or(0)
                .max(sounding),
            plans,
            tracks,
            song_end,
            loop_start,
            loops: options.loops,
            loops_left: options.loops,
            periodic: options.periodic_loops,
            captured: false,
            lap_offset: 0,
            position: 0,
            ending: false,
            finished: false,
            produced: 0,
            tempo_map: None,
            controls: None,
        })
    }
    /// Prepare absolute note frames for mono output, using existing instruments
    /// and allocation-free `fill`. Unlike Score, the map supports fractional and
    /// changing tempo. Preparation is bounded to 8 tracks, 256 instruments,
    /// 200000 notes and a 1200-second body. Map changes must be within that body.
    ///
    /// Notes require `on < off <= end_frame`, ordered onsets, a valid instrument,
    /// volume 0..=15 and velocity 0..=127. Invalid arguments return
    /// `InvalidArgument`, resource limits `LimitExceeded`. Expand repetitions
    /// before preparation; `options.loops` must be `Some(0)` on this path.
    ///
    /// At each frame, onsets run first in track/input order, followed by gate-offs
    /// on the remaining held voices, as on Score. Single-voice replacement and
    /// pooled stealing retain their semantics. A tie is one extended FrameNote;
    /// it preserves oscillator/envelope/filter state across tempo boundaries.
    ///
    /// Beat LFO phase integrates scheduled tempos continuously from frame zero;
    /// tick macros integrate it relative to note start. Other clocks retain their
    /// original units. Release tails drain after the exclusive body end; no
    /// leading latency, post-render retiming or automatic limiting is added.
    pub fn from_frames(
        score: &FrameScore,
        map: &TempoMap,
        options: &RenderOptions,
    ) -> Result<Self> {
        Self::from_frame_channels(score, map, options, 1)
    }
    /// Stereo counterpart of [`Self::from_frames`], including existing synthwave
    /// spread/pan. Multiple prepared sources can use the existing mixer Stream
    /// adapter, with a common map and a shared scheduled start.
    pub fn from_frames_stereo(
        score: &FrameScore,
        map: &TempoMap,
        options: &RenderOptions,
    ) -> Result<Self> {
        Self::from_frame_channels(score, map, options, 2)
    }
    fn from_frame_channels(
        score: &FrameScore,
        map: &TempoMap,
        options: &RenderOptions,
        channels: usize,
    ) -> Result<Self> {
        score.validate(map)?;
        if options.loops != Some(0) || !options.gain.is_finite() {
            return Err(Error::invalid(
                "Prepared synth requires finite gain and no implicit loops",
            ));
        }
        let rate = map.sample_rate();
        // The prepared musical clock replaces every tempo-dependent calculation;
        // these legacy plan fields are used only by the unchanged Score path.
        let bank = sinc_bank(score.instruments.iter());
        let plans: Vec<_> = score
            .instruments
            .iter()
            .map(|i| Plan::new(i, rate, 120, map.ticks_per_quarter(), bank.as_ref()))
            .collect();
        let mut sounding = 0;
        let tracks = score
            .tracks
            .iter()
            .enumerate()
            .map(|(track, notes)| {
                let mut events: Vec<_> = notes
                    .iter()
                    .enumerate()
                    .map(|(note, n)| Event {
                        note,
                        on: n.on,
                        off: n.off,
                        cents: (n.pitch.midi() as f64 - 69.0) * 100.0,
                        instrument: n.instrument,
                        amplitude: if n.velocity == 127 {
                            n.volume as f64 / 15.0
                        } else {
                            (n.volume as f64 / 15.0) * (n.velocity as f64 / 127.0)
                        },
                        volume: n.volume as f64 / 15.0,
                        velocity: n.velocity,
                        zone: NO_ZONE,
                    })
                    .collect();
                sounding = sounding.max(assign_zones(&mut events, &plans, track));
                let count = events
                    .iter()
                    .map(|e| plans[e.instrument].voices)
                    .max()
                    .unwrap_or(0);
                let poly = pool(&events, &plans, count, rate, options.aliasing);
                Track {
                    events,
                    next: 0,
                    loop_next: 0,
                    loop_carry: None,
                    loop_state: Vec::new(),
                    poly_carry: Vec::new(),
                    voice: Voice::new(options.aliasing),
                    poly,
                }
            })
            .collect();
        Ok(Self {
            rate,
            channels,
            aliasing: options.aliasing,
            gain: options.gain as f64,
            max_release: plans
                .iter()
                .map(Plan::tail)
                .max()
                .unwrap_or(0)
                .max(sounding),
            plans,
            tracks,
            song_end: score.end_frame,
            loop_start: 0,
            loops: Some(0),
            loops_left: Some(0),
            periodic: false,
            captured: false,
            lap_offset: 0,
            position: 0,
            ending: false,
            finished: false,
            produced: 0,
            tempo_map: Some(map.clone()),
            controls: None,
        })
    }
    /// Prepare a replayable control plan before the first fill (or after reset).
    /// Events must be frame-ordered; equal frames follow input order after note
    /// onsets/gate-offs. Capacity includes retained history for reset, up to
    /// 65536 events/results. Zero capacity with no events disables controls.
    /// Preparation allocates; rejection preserves the current plan and renderer.
    /// Implicit loops must be disabled. Controls start before the body end and
    /// ramps end by it; held/releasing voices retain final values afterward.
    pub fn prepare_controls(&mut self, events: &[ControlEvent], capacity: usize) -> Result<()> {
        if self.produced != 0 || self.finished {
            return Err(Error::invalid(
                "Prepare synth controls before playback or after reset",
            ));
        }
        if capacity > MAX_SYNTH_CONTROLS || events.len() > capacity {
            return Err(Error::limit("Synth control capacity exceeded"));
        }
        if capacity == 0 {
            self.controls = None;
            return Ok(());
        }
        if self.loops != Some(0) {
            return Err(Error::invalid("Synth controls require no implicit loops"));
        }
        let mut used = vec![false; self.tracks.len() * self.plans.len()];
        for (t, track) in self.tracks.iter().enumerate() {
            for event in &track.events {
                used[t * self.plans.len() + event.instrument] = true;
            }
        }
        let mut state =
            ControlState::new(used, self.tracks.iter().map(|t| t.poly.len() + 1), capacity)?;
        let entries: Vec<_> = events
            .iter()
            .copied()
            .enumerate()
            .map(|(id, event)| (ControlId(id as u32), event))
            .collect();
        state.queue = controls::compile(&entries, capacity, |event| {
            self.resolve_control(&state, event)
        })?;
        self.controls = Some(state);
        Ok(())
    }
    /// Add/retarget future control under exclusive source ownership, between
    /// fills. This is a control-thread operation: it may allocate and recompile
    /// queued ramps. Past frames, unsupported/missing targets, invalid ranges or
    /// exponential endpoints fail atomically. A full retained plan is
    /// `LimitExceeded`. Same-frame ordering is submission order; IDs stay stable.
    pub fn schedule_control(&mut self, event: ControlEvent) -> Result<ControlId> {
        let state = self
            .controls
            .as_ref()
            .ok_or_else(|| Error::limit("No synth control capacity prepared"))?;
        if state.queue.len() >= state.capacity {
            return Err(Error::limit("Synth control plan is full"));
        }
        if event.frame < self.produced || self.finished {
            return Err(Error::invalid(
                "Cannot schedule a past/finished synth control",
            ));
        }
        let id = ControlId(state.queue.len() as u32);
        let mut entries: Vec<_> = state.queue.iter().map(|c| (c.id, c.event)).collect();
        let index = entries.partition_point(|(_, e)| e.frame <= event.frame);
        entries.insert(index, (id, event));
        let queue = controls::compile(&entries, state.capacity, |event| {
            self.resolve_control(state, event)
        })?;
        self.controls.as_mut().unwrap().queue = queue;
        Ok(id)
    }
    pub fn controls_len(&self) -> usize {
        self.controls.as_ref().map_or(0, |s| s.queue.len())
    }
    pub fn controls_capacity(&self) -> usize {
        self.controls.as_ref().map_or(0, |s| s.capacity)
    }
    /// One result for every executed event. An authored note stolen/ended before
    /// its event reports TargetInactive without changing any other voice/lane.
    pub fn poll_control_event(&mut self) -> Option<ControlReport> {
        self.controls.as_mut()?.poll()
    }
    /// Applied controller value at the next source frame (`frames_rendered`),
    /// before queued events at that frame execute. Note targets must be active.
    /// Returns base values until their first event. Requires a prepared plan.
    pub fn control_value(&self, target: ControlTarget, parameter: ControlParameter) -> Result<f64> {
        let state = self
            .controls
            .as_ref()
            .ok_or_else(|| Error::invalid("No synth controls prepared"))?;
        let (resolved, base) = self.resolve_control_target(state, target, parameter)?;
        if let Some((track, note)) = resolved.note {
            let slot = std::iter::once(&self.tracks[track].voice)
                .chain(&self.tracks[track].poly)
                .position(|v| v.active() && v.event.is_some_and(|e| e.note == note))
                .ok_or_else(|| Error::invalid("Synth control note is inactive"))?;
            Ok(state
                .values(resolved.group, track, slot, self.produced)
                .get(parameter)
                .unwrap_or(base))
        } else {
            Ok(state
                .group_value(resolved.group, parameter, self.produced)
                .unwrap_or(base))
        }
    }
    fn resolve_control_target(
        &self,
        state: &ControlState,
        target: ControlTarget,
        parameter: ControlParameter,
    ) -> Result<(Resolved, f64)> {
        let (track, instrument, note) = match target {
            ControlTarget::Instrument { track, instrument } => (track, instrument, None),
            ControlTarget::Note { track, note } => {
                let event = self
                    .tracks
                    .get(track)
                    .and_then(|t| t.events.get(note))
                    .ok_or_else(|| Error::invalid("Missing synth control note"))?;
                (track, event.instrument, Some((track, note)))
            }
        };
        if track >= self.tracks.len()
            || instrument >= self.plans.len()
            || !state.used[track * self.plans.len() + instrument]
        {
            return Err(Error::invalid("Missing synth control track/instrument"));
        }
        let base = self.plans[instrument]
            .control_base(parameter)
            .ok_or_else(|| Error::invalid("Control is unsupported by this instrument"))?;
        Ok((
            Resolved {
                group: track * self.plans.len() + instrument,
                note,
            },
            base,
        ))
    }
    fn resolve_control(
        &self,
        state: &ControlState,
        event: ControlEvent,
    ) -> Result<(Resolved, f64)> {
        let end = event
            .frame
            .checked_add(event.ramp_frames)
            .ok_or_else(|| Error::limit("Synth ramp frame overflow"))?;
        if event.frame >= self.song_end || end > self.song_end {
            return Err(Error::invalid("Synth control exceeds the body"));
        }
        let resolved = self.resolve_control_target(state, event.target, event.parameter)?;
        if let Some((track, note)) = resolved.0.note {
            let n = self.tracks[track].events[note];
            if event.frame < n.on || event.frame >= n.off {
                return Err(Error::invalid(
                    "Note control must start inside its authored gate",
                ));
            }
        }
        Ok(resolved)
    }
    pub fn sample_rate(&self) -> u32 {
        self.rate
    }
    /// 1 for mono constructors, 2 for stereo constructors.
    pub fn channels(&self) -> usize {
        self.channels
    }
    pub fn is_finished(&self) -> bool {
        self.finished
    }
    /// Frames rendered since the start or the last [`Synth::reset`].
    pub fn frames_rendered(&self) -> u64 {
        self.produced
    }
    /// An upper bound on the frames this synthesizer renders, or `None` if it loops forever.
    pub fn max_frames(&self) -> Option<u64> {
        let body = self.song_end.saturating_sub(self.loop_start);
        self.loops.map(|n| {
            (n as u64)
                .saturating_mul(body)
                .saturating_add(self.song_end + self.max_release + 1)
        })
    }
    /// Starts again from the beginning, as if newly created.
    pub fn reset(&mut self) {
        if let Some(controls) = &mut self.controls {
            controls.reset();
        }
        for track in &mut self.tracks {
            track.next = 0;
            track.voice = Voice::new(self.aliasing);
            for voice in &mut track.poly {
                let mut fresh = Voice::new(self.aliasing);
                fresh.pluck = std::mem::take(&mut voice.pluck);
                fresh.pluck.clear();
                *voice = fresh;
            }
        }
        self.loops_left = self.loops;
        self.captured = false;
        self.lap_offset = 0;
        self.position = 0;
        self.ending = false;
        self.finished = false;
        self.produced = 0;
    }
    /// Fills whole interleaved frames and returns their count. Mono uses one sample
    /// per frame, stereo two. Unused samples (including an incomplete frame) are untouched.
    pub fn fill(&mut self, out: &mut [f32]) -> usize {
        let frames = out.len() / self.channels;
        for (written, slot) in out.chunks_exact_mut(self.channels).enumerate() {
            if self.finished {
                return written;
            }
            if !self.ending {
                self.schedule();
            }
            if self.ending && self.tracks.iter().all(|t| !t.active()) {
                self.finished = true;
                return written;
            }
            let mut sum = 0.0;
            let mut right = 0.0;
            let musical = self.tempo_map.as_ref().map(|map| map.clock(self.produced));
            // The LFO clock; periodic loops replay the first repeat's on each later one.
            let clock = self.produced - self.lap_offset;
            if let Some(state) = &mut self.controls {
                for (t, track) in self.tracks.iter().enumerate() {
                    for (slot, voice) in
                        std::iter::once(&track.voice).chain(&track.poly).enumerate()
                    {
                        state.sync(
                            t,
                            slot,
                            voice.event.filter(|_| voice.active()).map(|e| e.note),
                        );
                    }
                }
                state.advance(self.produced);
            }
            for (t, track) in self.tracks.iter_mut().enumerate() {
                let values = |slot: usize, instrument: usize| {
                    self.controls.as_ref().and_then(|s| {
                        s.values(t * self.plans.len() + instrument, t, slot, self.produced)
                            .some()
                    })
                };
                let control = track.voice.event.and_then(|e| values(0, e.instrument));
                if control.is_some() {
                    let [l, r] =
                        track
                            .voice
                            .sample_stereo(&self.plans, self.rate, clock, musical, control);
                    if self.channels == 1 {
                        sum += (l + r) * 0.5;
                    } else {
                        sum += l;
                        right += r;
                    }
                } else {
                    let legacy = track.voice.sample(&self.plans, self.rate, musical, None);
                    sum += legacy;
                    right += legacy;
                }
                for (slot, voice) in track.poly.iter_mut().enumerate() {
                    let control = voice.event.and_then(|e| values(slot + 1, e.instrument));
                    let [l, r] =
                        voice.sample_stereo(&self.plans, self.rate, clock, musical, control);
                    if self.channels == 1 {
                        sum += (l + r) * 0.5;
                    } else {
                        sum += l;
                        right += r;
                    }
                }
            }
            slot[0] = (sum * self.gain) as f32;
            if self.channels == 2 {
                slot[1] = (right * self.gain) as f32;
            }
            self.position += 1;
            self.produced += 1;
        }
        frames
    }
    fn schedule(&mut self) {
        if self.position >= self.song_end {
            for track in &mut self.tracks {
                track.release(&self.plans);
            }
            let can_loop = self.loop_start < self.song_end && self.loops_left != Some(0);
            if !can_loop {
                self.ending = true;
                return;
            }
            if let Some(n) = &mut self.loops_left {
                *n -= 1;
            }
            self.position = self.loop_start;
            for track in &mut self.tracks {
                track.next = track.loop_next;
                // Periodic loops: the first return saves every voice, the later ones
                // restore them, so each repeat starts as the first repeat did.
                let voices = std::iter::once(&mut track.voice).chain(&mut track.poly);
                for (voice, saved) in voices.zip(&mut track.loop_state) {
                    if self.captured {
                        voice.copy_from(saved);
                    } else {
                        saved.copy_from(voice);
                    }
                }
                if let Some(event) = track.loop_carry {
                    track.voice.start(event, &self.plans);
                }
                // Carries are precompiled; no clone/temporary allocation on audio.
                for i in 0..track.poly_carry.len() {
                    let event = track.poly_carry[i];
                    track.trigger(event, &self.plans, self.produced);
                }
            }
            if self.periodic {
                if self.captured {
                    self.lap_offset += self.song_end - self.loop_start;
                }
                self.captured = true;
            }
        }
        let position = self.position;
        for track in &mut self.tracks {
            while let Some(&event) = track.events.get(track.next) {
                if event.on > position {
                    break;
                }
                track.trigger(event, &self.plans, self.produced);
                track.next += 1;
            }
            let voice = &mut track.voice;
            if voice.held && voice.event.is_some_and(|e| e.off <= position) {
                voice.release(&self.plans);
            }
            for voice in &mut track.poly {
                if voice.held && voice.event.is_some_and(|e| e.off <= position) {
                    voice.release(&self.plans);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scheduled_sweeps_preserve_oscillator_filter_and_envelope_state() {
        use super::super::ControlCurve;
        let score=Score::parse("tempo 120\ninstrument pad voices=1 wave=saw adsr=1000,0,100,40 filter=lowpass cutoff=1000 filter-adsr=1000,0,100,40 filter-env=1200\nchannel a=@pad c1").unwrap();
        let mut source = Synth::new_stereo(&score, 1000, &Default::default()).unwrap();
        let mut reference = source.clone();
        source.prepare_controls(&[], 4).unwrap();
        let mut a = [0.0; 800];
        let mut b = [0.0; 800];
        source.fill(&mut a);
        reference.fill(&mut b);
        assert_eq!(a, b);
        let before = format!("{:?}", source.tracks[0].poly[0]);
        for (parameter, value) in [
            (ControlParameter::CutoffHz, 6000.0),
            (ControlParameter::Expression, 0.2),
        ] {
            source
                .schedule_control(ControlEvent {
                    frame: 400,
                    target: ControlTarget::Instrument {
                        track: 0,
                        instrument: 0,
                    },
                    parameter,
                    value,
                    ramp_frames: 400,
                    curve: ControlCurve::Linear,
                })
                .unwrap();
        }
        assert_eq!(
            format!("{:?}", source.tracks[0].poly[0]),
            before,
            "submission changes no DSP state"
        );
        let mut a = [0.0; 2];
        let mut b = [0.0; 2];
        source.fill(&mut a);
        reference.fill(&mut b);
        assert_eq!(a, b, "ramp start retains the current parameter values");
        assert_eq!(
            format!("{:?}", source.tracks[0].poly[0].wide),
            format!("{:?}", reference.tracks[0].poly[0].wide),
            "filter histories and oscillator phases retain their exact state"
        );
        source.fill(&mut [0.0; 798]);
        assert_eq!(source.tracks[0].poly[0].elapsed, 800);
        assert_eq!(source.tracks[0].poly[0].position, 800);
        assert_eq!(source.tracks[0].poly[0].stage, Stage::Attack);
        assert_eq!(
            source
                .control_value(
                    ControlTarget::Instrument {
                        track: 0,
                        instrument: 0
                    },
                    ControlParameter::CutoffHz
                )
                .unwrap(),
            6000.0
        );
    }
    #[test]
    fn legato_keeps_envelopes_but_short_gates_and_gaps_retrigger() {
        for gate in [4, 8] {
            let score=Score::parse(&format!("tempo 600\ninstrument p voices=1 legato=on glide=50 adsr=200,0,100,20 filter=lowpass cutoff=1000 filter-adsr=200,0,100,20\nchannel a=@p q{gate} a4 b4 r4 c4")).unwrap();
            let mut synth = Synth::new(&score, 1000, &Default::default()).unwrap();
            synth.fill(&mut [0.0; 126]);
            let voice = &synth.tracks[0].poly[0];
            assert_eq!(voice.position, if gate == 8 { 126 } else { 26 });
            synth.fill(&mut [0.0; 175]);
            let voice = &synth.tracks[0].poly[0];
            assert_eq!(voice.position, 1);
            assert!(voice.held);
        }
    }
    #[test]
    fn stealing_reuses_oldest_release_and_its_new_note_off() {
        let score = Score::parse(
            "tempo 600\ninstrument p voices=2 adsr=0,0,100,500\nchannel a=@p a4 b4 c4 d4",
        )
        .unwrap();
        let mut synth = Synth::new(&score, 1000, &Default::default()).unwrap();
        synth.fill(&mut [0.0; 201]);
        let voices = &synth.tracks[0].poly;
        assert_eq!(voices.len(), 2);
        assert_eq!(voices[0].event.unwrap().cents, -900.0); // C4 replaced A4's release.
        assert!(voices[0].held);
        assert!(!voices[1].held);
        synth.fill(&mut [0.0; 50]);
        assert!(synth.tracks[0].poly[0].held);
    }
    #[test]
    fn reducing_and_restoring_a_voice_limit_restarts_retired_slots_from_silence() {
        let score=Score::parse("tempo 600\ninstrument wide voices=3 adsr=100,0,100,0\ninstrument narrow voices=1 adsr=100,0,100,0\nchannel a=@wide {c e g}4 @narrow c4 @wide {c e g}4").unwrap();
        let mut synth = Synth::new(&score, 1000, &Default::default()).unwrap();
        synth.fill(&mut [0.0; 201]);
        for v in &synth.tracks[0].poly[1..] {
            assert_eq!(v.from, 0.0);
            assert_eq!(v.level, 0.0);
            assert_eq!(v.position, 1);
        }
    }
}

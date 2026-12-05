//! A string-machine source for synthwave voices (#132): divide-down registers
//! of band-limited saws and a built-in three-phase ensemble.
use super::morph::{MorphPlan, MorphTable, TableFrames};
use crate::math::sin_turns;
use crate::{Error, Result};

/// The ensemble's centre delay, slow and fast depths, in seconds, and rates in
/// hertz: the defaults of the bus [`crate::mixer::effects::Ensemble`].
const DELAY: f64 = 0.008;
const SLOW_DEPTH: f64 = 0.002;
const FAST_DEPTH: f64 = 0.000_25;
const SLOW_HZ: f64 = 0.6;
const FAST_HZ: f64 = 6.0;
/// The saw's position in the basic frames (sine, triangle, saw, square).
const SAW: f64 = 2.0 / 3.0;

/// A string machine replacing a synthwave voice's first oscillator in every
/// unison layer (#132). Three registers, phase-locked as in a divide-down
/// organ, mix band-limited saws an octave apart, and a three-phase ensemble
/// animates them. The voice's filter, envelope, voices and second oscillator
/// work as usual; a slow `adsr` and a low-pass give the classic pad.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct StringMachine {
    /// The 16-foot register, an octave below the note, 0..=100.
    pub cello: u8,
    /// The 8-foot register, at the note, 0..=100.
    pub viola: u8,
    /// The 4-foot register, an octave above the note, 0..=100.
    pub violin: u8,
    /// Ensemble wet mix, 0..=100 percent; 0 leaves the dry registers, in mono.
    pub ensemble: u8,
}
impl Default for StringMachine {
    /// Viola with some violin, through the ensemble.
    fn default() -> Self {
        Self {
            cello: 0,
            viola: 100,
            violin: 60,
            ensemble: 70,
        }
    }
}
impl StringMachine {
    pub fn validate(&self) -> Result<()> {
        if [self.cello, self.viola, self.violin, self.ensemble]
            .iter()
            .any(|&v| v > 100)
            || self.cello == 0 && self.viola == 0 && self.violin == 0
        {
            return Err(Error::invalid(
                "A string machine needs register levels and ensemble 0..=100, and a register above 0",
            ));
        }
        Ok(())
    }
}

/// A prepared [`StringMachine`].
#[derive(Clone, Debug)]
pub(super) struct StringsPlan {
    table: MorphPlan,
    /// Register levels, normalized so they sum to at most one.
    levels: [f64; 3],
    mix: f64,
}
impl StringsPlan {
    pub fn new(settings: StringMachine) -> Self {
        let raw = [settings.cello, settings.viola, settings.violin].map(|l| l as f64 / 100.0);
        let total = raw.iter().sum::<f64>().max(1.0);
        Self {
            table: MorphPlan::new(&MorphTable::new(TableFrames::Basic)),
            levels: raw.map(|l| l / total),
            mix: settings.ensemble as f64 / 100.0,
        }
    }
    /// The ensemble taps' delays in seconds, per channel, at `clock` frames.
    /// Every voice reads the same clock, so the per-voice ensemble equals one
    /// on the sum.
    pub fn delays(&self, clock: u64, rate: u32) -> [[f64; 3]; 2] {
        let turns = |hz: f64| {
            let t = clock as f64 * hz / rate as f64;
            t - t.floor()
        };
        let (slow, fast) = (turns(SLOW_HZ), turns(FAST_HZ));
        std::array::from_fn(|c| {
            std::array::from_fn(|k| {
                let turn = c as f64 / 6.0 + k as f64 / 3.0;
                DELAY + SLOW_DEPTH * sin_turns(slow + turn) + FAST_DEPTH * sin_turns(fast + turn)
            })
        })
    }
    /// One layer's stereo sample. `phase` is the 8-foot phase in turns and
    /// `odd` whether it is in an odd cycle, for the 16-foot divider. A delayed
    /// tap reads each register where its phase was `delay` seconds earlier,
    /// which for a steady pitch is exactly a delay line's output.
    pub fn sample(
        &self,
        phase: f64,
        odd: bool,
        hz: f64,
        rate: u32,
        delays: &[[f64; 3]; 2],
    ) -> [f64; 2] {
        let rate = rate as f64;
        // Above Nyquist the 8-foot phase is clamped and cannot divide down to
        // the right pitch, and a register there would fold: both are silent.
        let nyquist = 0.5 * rate;
        if hz >= nyquist {
            return [0.0; 2];
        }
        let registers = [
            ((phase + f64::from(u8::from(odd))) * 0.5, hz * 0.5),
            (phase, hz),
            (wrap(phase * 2.0), hz * 2.0),
        ];
        let mut dry = 0.0;
        let mut wet = [0.0; 2];
        for (&(phase, hz), &level) in registers.iter().zip(&self.levels) {
            if level == 0.0 || hz >= nyquist {
                continue;
            }
            let band = self.table.band(hz, rate);
            dry += level * self.table.sample_band(band, SAW, phase);
            if self.mix > 0.0 {
                for (wet, delays) in wet.iter_mut().zip(delays) {
                    for d in delays {
                        *wet += level * self.table.sample_band(band, SAW, wrap(phase - hz * d));
                    }
                }
            }
        }
        if self.mix == 0.0 {
            return [dry; 2];
        }
        wet.map(|w| dry * (1.0 - self.mix) + w / 3.0 * self.mix)
    }
}
fn wrap(turns: f64) -> f64 {
    let t = turns - turns.floor();
    if t >= 1.0 { 0.0 } else { t }
}

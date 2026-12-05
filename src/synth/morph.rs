//! Morphing wavetables (#133): a set of single-cycle frames scanned by a
//! position that an envelope, an LFO or a control moves over the note.
//!
//! Preparation turns every frame into a harmonic spectrum and synthesizes one
//! band-limited table per frame and octave ("mip level"), each holding only the
//! harmonics that fit below Nyquist for the pitches that read it. Rendering
//! reads two adjacent frames and two adjacent levels with linear interpolation
//! and allocates nothing.
use super::{Envelope, Lfo};
use crate::math::{cos_turns, log2, sin_turns};
use crate::{Error, Result};
use std::sync::{Arc, OnceLock};

/// Most frames in a [`MorphTable`].
pub const MAX_TABLE_FRAMES: usize = 64;
/// Most samples in one custom frame.
pub const MAX_FRAME_SAMPLES: usize = 256;
/// Harmonics of the built-in frame sets.
const BUILT_IN_HARMONICS: usize = 256;

/// The frames of a [`MorphTable`].
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum TableFrames {
    /// Four frames: sine, triangle, saw and square.
    Basic,
    /// Sixteen frames: a pulse narrowing from 50% to 5% width.
    Pulse,
    /// 1..=64 frames of unsigned 8-bit samples (128 is zero, 0 is -1, 255 is
    /// almost +1), each 4..=256 samples long (an even count), all the same
    /// length. A frame of N samples holds N/2 harmonics; DC is removed.
    Custom(Vec<Vec<u8>>),
}
impl TableFrames {
    /// The number of frames.
    pub fn len(&self) -> usize {
        match self {
            Self::Basic => 4,
            Self::Pulse => 16,
            Self::Custom(frames) => frames.len(),
        }
    }
    /// Whether there are no frames (only an invalid custom set).
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A morphing wavetable that replaces a synthwave voice's first oscillator in
/// every unison layer (#133). The position runs from the first frame (0) to the
/// last (100); between two frames it crossfades them.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct MorphTable {
    pub frames: TableFrames,
    /// Base position, 0..=100 percent of the way through the frames.
    pub position: u8,
    /// Position envelope, an ADSR with the amplitude envelope's units and
    /// bounds, scaled by `envelope_amount`.
    pub envelope: Envelope,
    /// Peak position offset of the envelope, -100..=100 points; 0 disables it.
    pub envelope_amount: i8,
    /// Position LFO, depth 0..=100 points.
    pub lfo: Option<Lfo>,
}
impl Default for MorphTable {
    /// The basic frames at the first (sine), without modulation.
    fn default() -> Self {
        Self::new(TableFrames::Basic)
    }
}
impl MorphTable {
    /// `frames` at position 0, without modulation.
    pub fn new(frames: TableFrames) -> Self {
        Self {
            frames,
            position: 0,
            envelope: Envelope::default(),
            envelope_amount: 0,
            lfo: None,
        }
    }
    pub fn validate(&self) -> Result<()> {
        if let TableFrames::Custom(frames) = &self.frames {
            let length = frames.first().map_or(0, Vec::len);
            if !(1..=MAX_TABLE_FRAMES).contains(&frames.len())
                || !(4..=MAX_FRAME_SAMPLES).contains(&length)
                || length % 2 != 0
                || frames.iter().any(|f| f.len() != length)
            {
                return Err(Error::invalid(
                    "A morph table needs 1..=64 frames of the same even length, 4..=256 samples",
                ));
            }
        }
        let e = self.envelope;
        if self.position > 100
            || !(-100..=100).contains(&self.envelope_amount)
            || e.sustain > 100
            || [e.attack_ms, e.decay_ms, e.release_ms]
                .iter()
                .any(|&t| t > 60000)
        {
            return Err(Error::invalid(
                "A morph table needs position 0..=100, an envelope amount of -100..=100 and ADSR bounds",
            ));
        }
        if let Some(lfo) = self.lfo {
            lfo.validate(100)?;
        }
        Ok(())
    }
}

/// One band-limited table per frame for one mip level.
#[derive(Clone, Debug)]
struct Level {
    /// Samples per cycle; each frame stores one more, a copy of its first.
    size: usize,
    data: Vec<f32>,
}

/// The mip levels read for one pitch, and the crossfade between them.
#[derive(Clone, Copy, Debug)]
pub(super) struct Band {
    lower: usize,
    upper: usize,
    fade: f64,
}

/// A prepared [`MorphTable`].
#[derive(Clone, Debug)]
pub(super) struct MorphPlan {
    pub settings: MorphTable,
    frames: usize,
    /// Level k holds min(2^k, all) harmonics.
    levels: Arc<[Level]>,
}
impl MorphPlan {
    pub fn new(settings: &MorphTable) -> Self {
        // The built-in sets are prepared once per process and shared.
        static BASIC: OnceLock<Arc<[Level]>> = OnceLock::new();
        static PULSE: OnceLock<Arc<[Level]>> = OnceLock::new();
        let levels = match &settings.frames {
            TableFrames::Basic => BASIC.get_or_init(|| levels(&settings.frames)).clone(),
            TableFrames::Pulse => PULSE.get_or_init(|| levels(&settings.frames)).clone(),
            TableFrames::Custom(_) => levels(&settings.frames),
        };
        Self {
            settings: settings.clone(),
            frames: settings.frames.len(),
            levels,
        }
    }
    /// The table at `position` (0..=1 through the frames) and `phase` (turns,
    /// 0..1), band-limited for `hz` at `rate`: the levels whose harmonics stay
    /// below Nyquist, crossfaded across each octave so a gliding pitch changes
    /// brightness smoothly.
    pub fn sample(&self, position: f64, phase: f64, hz: f64, rate: f64) -> f64 {
        self.sample_band(self.band(hz, rate), position, phase)
    }
    /// The levels and crossfade that [`MorphPlan::sample`] reads for `hz`, to
    /// read several phases at one pitch.
    pub fn band(&self, hz: f64, rate: f64) -> Band {
        let top = self.levels.len() - 1;
        let allowed = if hz > 0.0 {
            0.5 * rate / hz
        } else {
            f64::INFINITY
        };
        let octave = if allowed.is_finite() {
            log2(allowed.max(1.0))
        } else {
            f64::INFINITY
        };
        if octave >= (top + 1) as f64 {
            return Band {
                lower: top,
                upper: top,
                fade: 0.0,
            };
        }
        let k = octave as usize;
        Band {
            lower: k.saturating_sub(1),
            upper: k,
            fade: octave - k as f64,
        }
    }
    /// The table at `position` and `phase` in a band from [`MorphPlan::band`].
    pub fn sample_band(&self, band: Band, position: f64, phase: f64) -> f64 {
        let lower = self.read(band.lower, position, phase);
        if band.fade == 0.0 {
            return lower;
        }
        lower + (self.read(band.upper, position, phase) - lower) * band.fade
    }
    fn read(&self, level: usize, position: f64, phase: f64) -> f64 {
        let level = &self.levels[level];
        let place = position.clamp(0.0, 1.0) * (self.frames - 1) as f64;
        let first = (place as usize).min(self.frames - 1);
        let blend = place - first as f64;
        let x = phase * level.size as f64;
        let j = (x as usize).min(level.size - 1);
        let within = x - j as f64;
        let at = |frame: usize| {
            let base = frame * (level.size + 1) + j;
            let (a, b) = (level.data[base] as f64, level.data[base + 1] as f64);
            a + (b - a) * within
        };
        let a = at(first);
        if blend == 0.0 {
            return a;
        }
        a + (at(first + 1) - a) * blend
    }
}

/// Each frame's harmonics 1..=H as (cosine, sine) amplitudes.
fn spectra(frames: &TableFrames) -> Vec<Vec<(f64, f64)>> {
    let law = |coefficient: &dyn Fn(usize) -> (f64, f64)| {
        (1..=BUILT_IN_HARMONICS)
            .map(coefficient)
            .collect::<Vec<_>>()
    };
    let pi = std::f64::consts::PI;
    match frames {
        TableFrames::Basic => vec![
            law(&|m| (0.0, if m == 1 { 1.0 } else { 0.0 })),
            // All in sine phase, rising through the first quarter, so
            // neighbouring frames do not cancel as they crossfade.
            law(&|m| {
                let sign = if m % 4 == 1 { 1.0 } else { -1.0 };
                let b = if m % 2 == 1 {
                    sign * 8.0 / (pi * pi * (m * m) as f64)
                } else {
                    0.0
                };
                (0.0, b)
            }),
            law(&|m| (0.0, 2.0 / (pi * m as f64))),
            law(&|m| {
                (
                    0.0,
                    if m % 2 == 1 {
                        4.0 / (pi * m as f64)
                    } else {
                        0.0
                    },
                )
            }),
        ],
        TableFrames::Pulse => (0..16)
            .map(|i| {
                let width = 0.5 - 0.45 * i as f64 / 15.0;
                law(&|m| {
                    let scale = 2.0 / (pi * m as f64);
                    let turn = m as f64 * width;
                    (scale * sin_turns(turn), scale * (1.0 - cos_turns(turn)))
                })
            })
            .collect(),
        TableFrames::Custom(frames) => frames
            .iter()
            .map(|frame| {
                let n = frame.len();
                (1..=n / 2)
                    .map(|m| {
                        let (mut a, mut b) = (0.0, 0.0);
                        for (i, &v) in frame.iter().enumerate() {
                            let x = (v as f64 - 128.0) / 128.0;
                            let turn = ((m * i) % n) as f64 / n as f64;
                            a += x * cos_turns(turn);
                            b += x * sin_turns(turn);
                        }
                        let scale = if 2 * m == n { 1.0 } else { 2.0 } / n as f64;
                        (a * scale, b * scale)
                    })
                    .collect()
            })
            .collect(),
    }
}

/// Every mip level of `frames`: level k holds min(2^k, all) harmonics.
fn levels(frames: &TableFrames) -> Arc<[Level]> {
    let spectra = spectra(frames);
    let harmonics = spectra.first().map_or(1, Vec::len).max(1);
    let mut levels = Vec::new();
    let mut k = 0;
    loop {
        let h = (1usize << k).min(harmonics);
        levels.push(level(&spectra, h));
        if h == harmonics {
            break;
        }
        k += 1;
    }
    levels.into()
}

/// The tables of every frame holding its first `harmonics` harmonics, at 16
/// samples per period of the highest, and at least 256 samples, so the images
/// of the linear interpolation stay at least about 60 dB down.
fn level(spectra: &[Vec<(f64, f64)>], harmonics: usize) -> Level {
    let size = (16 * harmonics).next_power_of_two().max(256);
    // e^(2 pi i k / size) for the first half turn.
    let twiddles: Vec<(f64, f64)> = (0..size / 2)
        .map(|k| {
            let turns = k as f64 / size as f64;
            (cos_turns(turns), sin_turns(turns))
        })
        .collect();
    let mut data = Vec::with_capacity(spectra.len() * (size + 1));
    let mut bins = vec![(0.0, 0.0); size];
    for spectrum in spectra {
        // Re(sum (a - ib) e^(2 pi i m j / N)) = sum a cos + b sin.
        bins.fill((0.0, 0.0));
        for (m, &(a, b)) in spectrum.iter().take(harmonics).enumerate() {
            bins[m + 1] = (a, -b);
        }
        inverse_fft(&mut bins, &twiddles);
        let start = data.len();
        data.extend(bins.iter().map(|&(re, _)| re as f32));
        data.push(data[start]);
    }
    Level { size, data }
}

/// An unnormalized in-place radix-2 transform with positive exponent:
/// x[j] = sum X[m] e^(2 pi i m j / N), for N a power of two. `twiddles` holds
/// e^(2 pi i k / N) for k below N / 2. Basic IEEE arithmetic only.
fn inverse_fft(x: &mut [(f64, f64)], twiddles: &[(f64, f64)]) {
    let n = x.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            x.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let stride = n / len;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (wr, wi) = twiddles[k * stride];
                let (ur, ui) = x[start + k];
                let (vr, vi) = x[start + k + len / 2];
                let (tr, ti) = (vr * wr - vi * wi, vr * wi + vi * wr);
                x[start + k] = (ur + tr, ui + ti);
                x[start + k + len / 2] = (ur - tr, ui - ti);
            }
        }
        len *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The amplitude of harmonic `m` of a table read at a fixed position.
    fn harmonic(plan: &MorphPlan, position: f64, hz: f64, m: usize) -> f64 {
        let n = 4096;
        let (mut re, mut im) = (0.0, 0.0);
        for i in 0..n {
            let t = i as f64 / n as f64;
            let x = plan.sample(position, t, hz, 48000.0);
            re += x * cos_turns((m * i % n) as f64 / n as f64);
            im += x * sin_turns((m * i % n) as f64 / n as f64);
        }
        2.0 * (re * re + im * im).sqrt() / n as f64
    }

    #[test]
    fn frames_have_their_designed_spectra() {
        let plan = MorphPlan::new(&MorphTable::default());
        let pi = std::f64::consts::PI;
        // At 50 Hz every built-in harmonic fits below Nyquist.
        for (position, law) in [
            (0.0, [1.0, 0.0, 0.0, 0.0, 0.0]),
            (
                1.0 / 3.0,
                [
                    8.0 / (pi * pi),
                    0.0,
                    8.0 / (9.0 * pi * pi),
                    0.0,
                    8.0 / (25.0 * pi * pi),
                ],
            ),
            (
                2.0 / 3.0,
                [
                    2.0 / pi,
                    1.0 / pi,
                    2.0 / (3.0 * pi),
                    1.0 / (2.0 * pi),
                    2.0 / (5.0 * pi),
                ],
            ),
            (
                1.0,
                [4.0 / pi, 0.0, 4.0 / (3.0 * pi), 0.0, 4.0 / (5.0 * pi)],
            ),
        ] {
            for (m, want) in law.iter().enumerate() {
                let got = harmonic(&plan, position, 50.0, m + 1);
                assert!(
                    (got - want).abs() < 2e-3,
                    "{position} h{}: {got} vs {want}",
                    m + 1
                );
            }
        }
        // Halfway between saw and square, each harmonic is the average.
        let mid = harmonic(&plan, 5.0 / 6.0, 50.0, 2);
        assert!((mid - 0.5 / pi).abs() < 2e-3, "{mid}");
        // A custom frame recovers its own harmonics: a square of 8 samples.
        let square = MorphPlan::new(&MorphTable::new(TableFrames::Custom(vec![vec![
            255, 255, 255, 255, 1, 1, 1, 1,
        ]])));
        let fundamental = harmonic(&square, 0.0, 50.0, 1);
        // The sampled square's fundamental: (2/8) * sum over the first half.
        let want = 127.0 / 128.0 / (2.0 * sin_turns(1.0 / 16.0));
        assert!(
            (fundamental - want).abs() < 2e-3 * want,
            "{fundamental} vs {want}"
        );
        assert!(harmonic(&square, 0.0, 50.0, 2) < 1e-6);
    }

    #[test]
    fn high_notes_drop_the_harmonics_above_nyquist() {
        let plan = MorphPlan::new(&MorphTable {
            position: 100,
            ..MorphTable::new(TableFrames::Basic)
        });
        for hz in [100.0, 440.0, 1000.0, 3000.0, 7000.0, 12000.0, 20000.0] {
            let nyquist = 24000.0;
            for m in 1..=64usize {
                let got = harmonic(&plan, 1.0, hz, m);
                if m as f64 * hz > nyquist {
                    assert!(got < 5e-4, "{hz} Hz h{m}: {got}");
                }
            }
            // And every harmonic below a quarter of the limit stays: the two
            // levels read hold at least that many.
            for m in (1..=64usize).step_by(2) {
                if 4.0 * m as f64 * hz <= nyquist {
                    let want = 4.0 / (std::f64::consts::PI * m as f64);
                    let got = harmonic(&plan, 1.0, hz, m);
                    assert!((got - want).abs() < 0.02 * want, "{hz} Hz h{m}: {got}");
                }
            }
        }
    }

    #[test]
    fn levels_and_frames_crossfade_continuously() {
        let plan = MorphPlan::new(&MorphTable::new(TableFrames::Pulse));
        let mut previous: Option<f64> = None;
        // A slow glide over five octaves at a fixed phase and position.
        for i in 0..=20_000 {
            let hz = 200.0 * crate::math::exp2(5.0 * i as f64 / 20_000.0);
            let x = plan.sample(0.37, 0.1, hz, 48000.0);
            if let Some(p) = previous {
                assert!((x - p).abs() < 0.01, "{hz}: {p} -> {x}");
            }
            previous = Some(x);
        }
        // A slow position sweep.
        previous = None;
        for i in 0..=20_000 {
            let x = plan.sample(i as f64 / 20_000.0, 0.1, 300.0, 48000.0);
            if let Some(p) = previous {
                assert!((x - p).abs() < 0.01, "{i}: {p} -> {x}");
            }
            previous = Some(x);
        }
    }

    #[test]
    fn custom_frames_keep_sign_drop_dc_and_scale_nyquist() {
        // A sine sampled at 8 points plus an offset of 32: the table is the
        // sine alone, rising through the first quarter.
        let frame: Vec<u8> = (0..8)
            .map(|i| (160.0 + 90.0 * sin_turns(i as f64 / 8.0)).round() as u8)
            .collect();
        let plan = MorphPlan::new(&MorphTable::new(TableFrames::Custom(vec![frame])));
        let mean: f64 = (0..64)
            .map(|i| plan.sample(0.0, i as f64 / 64.0, 50.0, 48000.0))
            .sum::<f64>()
            / 64.0;
        assert!(mean.abs() < 1e-6, "{mean}");
        let quarter = plan.sample(0.0, 0.25, 50.0, 48000.0);
        assert!((quarter - 90.0 / 128.0).abs() < 1e-3, "{quarter}");
        // Alternating samples are the Nyquist harmonic alone, at full scale.
        let nyquist = MorphPlan::new(&MorphTable::new(TableFrames::Custom(vec![vec![
            228, 28, 228, 28,
        ]])));
        let want = 100.0 / 128.0;
        assert!((harmonic(&nyquist, 0.0, 50.0, 2) - want).abs() < 1e-3);
        assert!(harmonic(&nyquist, 0.0, 50.0, 1) < 1e-6);
        assert!((nyquist.sample(0.0, 0.0, 50.0, 48000.0) - want).abs() < 1e-3);
    }

    #[test]
    fn invalid_tables_are_refused() {
        for frames in [
            vec![],
            vec![vec![128; 3]],
            vec![vec![128; 6], vec![128; 8]],
            vec![vec![128; 258]],
            vec![vec![128; 4]; 65],
        ] {
            assert!(
                MorphTable::new(TableFrames::Custom(frames))
                    .validate()
                    .is_err()
            );
        }
        for table in [
            MorphTable {
                position: 101,
                ..Default::default()
            },
            MorphTable {
                envelope_amount: -101,
                ..Default::default()
            },
            MorphTable {
                lfo: Some(Lfo {
                    rate: super::super::LfoRate::MilliHertz(1000),
                    depth: 101,
                }),
                ..Default::default()
            },
        ] {
            assert!(table.validate().is_err());
        }
    }
}

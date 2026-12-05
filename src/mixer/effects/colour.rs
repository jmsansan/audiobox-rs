//! Modulation and colour DSP shared by the prepared chain machinery.
use super::{EffectTime, finite, within};
use crate::Result;
use crate::math::{cos_turns, db_to_gain, exp2, sin_turns};

/// LFO speed in cycles/second or one cycle per stated number of quarter-note beats.
/// Beat mode takes an explicit BPM. Send updated settings to follow tempo changes.
/// Speed updates preserve phase; this is period sync, not transport phase lock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ModulationRate {
    /// 0..=20 Hz; zero freezes the phase.
    Hertz(f64),
    Beats {
        beats: f64,
        bpm: f64,
    },
}
impl ModulationRate {
    fn hz(self) -> Result<f64> {
        let hz = match self {
            Self::Hertz(hz) => hz,
            Self::Beats { beats, bpm } => 1.0 / EffectTime::Beats { beats, bpm }.seconds()?,
        };
        within(hz, 0.0, 20.0)?;
        Ok(hz)
    }
}

/// Two sinusoidally modulated delay taps per channel, with a quarter-cycle offset
/// between taps. The wet signal is their average. Linear interpolation; no added
/// dry-path latency. Delay +/- depth must fit 1 sample..=80 ms at preparation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chorus {
    pub rate: ModulationRate,
    pub delay_ms: f32,
    pub depth_ms: f32,
    /// -0.95..=0.95, fed back from the averaged wet signal.
    pub feedback: f32,
    /// Right-channel LFO offset in turns, 0..=1; mono uses zero offset.
    pub stereo_phase: f32,
    /// Linear dry/wet blend, 0..=1.
    pub mix: f32,
}
impl Default for Chorus {
    fn default() -> Self {
        Self {
            rate: ModulationRate::Hertz(0.8),
            delay_ms: 18.0,
            depth_ms: 6.0,
            feedback: 0.0,
            stereo_phase: 0.5,
            mix: 0.35,
        }
    }
}
impl Chorus {
    pub(super) fn values(self, rate: u32) -> Result<[f64; 6]> {
        modulation(
            self.rate,
            self.delay_ms,
            self.depth_ms,
            self.feedback,
            self.stereo_phase,
            self.mix,
            0.08,
            rate,
        )
    }
}

/// The longest ensemble delay, including its modulation.
const ENSEMBLE_MAX_SECONDS: f64 = 0.04;

/// A three-phase ensemble (#132), the string-machine chorus: three delay taps
/// per channel, each modulated by a slow and a fast sine, the taps a third of a
/// cycle apart on both. The wet signal is their average, so the taps' pitch
/// wobble largely cancels while their moving phases leave a dense shimmer. The
/// right channel's taps run a sixth of a cycle further on, between the left's,
/// for width; a mono bus uses the left's. Linear interpolation, no feedback, no
/// added dry-path latency. `delay_ms` plus both depths, and minus both, must fit
/// 1 sample..=40 ms at preparation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ensemble {
    /// The slow sweep, typically below 1 Hz.
    pub slow_rate: ModulationRate,
    /// Its depth in milliseconds.
    pub slow_depth_ms: f32,
    /// The fast vibrato, typically about 6 Hz.
    pub fast_rate: ModulationRate,
    /// Its depth in milliseconds.
    pub fast_depth_ms: f32,
    /// The taps' centre delay.
    pub delay_ms: f32,
    /// Linear dry/wet blend, 0..=1.
    pub mix: f32,
}
impl Default for Ensemble {
    fn default() -> Self {
        Self {
            slow_rate: ModulationRate::Hertz(0.6),
            slow_depth_ms: 2.0,
            fast_rate: ModulationRate::Hertz(6.0),
            fast_depth_ms: 0.25,
            delay_ms: 8.0,
            mix: 0.6,
        }
    }
}
impl Ensemble {
    pub(super) fn values(self, rate: u32) -> Result<[f64; 6]> {
        let samples = |ms: f32| ms as f64 * rate as f64 / 1000.0;
        let (delay, slow, fast) = (
            samples(self.delay_ms),
            samples(self.slow_depth_ms),
            samples(self.fast_depth_ms),
        );
        let max = ENSEMBLE_MAX_SECONDS * rate as f64;
        within(slow, 0.0, max)?;
        within(fast, 0.0, max)?;
        within(delay - slow - fast, 1.0, max)?;
        within(delay + slow + fast, 1.0, max)?;
        within(self.mix as f64, 0.0, 1.0)?;
        Ok([
            self.slow_rate.hz()?,
            self.fast_rate.hz()?,
            delay,
            slow,
            fast,
            self.mix as f64,
        ])
    }
}

/// One sinusoidally modulated short delay tap per channel, creating a moving comb
/// response when mixed with dry audio. Delay +/- depth must fit 1 sample..=20 ms.
/// Default settings need at least 2000 Hz; reduce depth or increase delay below it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flanger {
    pub rate: ModulationRate,
    pub delay_ms: f32,
    pub depth_ms: f32,
    /// -0.95..=0.95.
    pub feedback: f32,
    /// Right-channel LFO offset in turns, 0..=1.
    pub stereo_phase: f32,
    /// Linear dry/wet blend, 0..=1.
    pub mix: f32,
}
impl Default for Flanger {
    fn default() -> Self {
        Self {
            rate: ModulationRate::Hertz(0.25),
            delay_ms: 2.0,
            depth_ms: 1.5,
            feedback: 0.5,
            stereo_phase: 0.0,
            mix: 0.5,
        }
    }
}
impl Flanger {
    pub(super) fn values(self, rate: u32) -> Result<[f64; 6]> {
        modulation(
            self.rate,
            self.delay_ms,
            self.depth_ms,
            self.feedback,
            self.stereo_phase,
            self.mix,
            0.02,
            rate,
        )
    }
}
#[allow(clippy::too_many_arguments)]
fn modulation(
    speed: ModulationRate,
    delay: f32,
    depth: f32,
    feedback: f32,
    spread: f32,
    mix: f32,
    maximum: f64,
    rate: u32,
) -> Result<[f64; 6]> {
    let delay = delay as f64 * rate as f64 / 1000.0;
    let depth = depth as f64 * rate as f64 / 1000.0;
    within(depth, 0.0, maximum * rate as f64)?;
    within(delay - depth, 1.0, maximum * rate as f64)?;
    within(delay + depth, 1.0, maximum * rate as f64)?;
    feedback_range(feedback)?;
    within(spread as f64, 0.0, 1.0)?;
    within(mix as f64, 0.0, 1.0)?;
    Ok([
        speed.hz()?,
        delay,
        depth,
        feedback as f64,
        spread as f64,
        mix as f64,
    ])
}
fn feedback_range(feedback: f32) -> Result<()> {
    within(feedback as f64, -(0.95f32 as f64), 0.95f32 as f64)
}

/// Four first-order allpass stages per channel. Full wet with zero feedback has
/// unity magnitude at a fixed frequency; blending dry/wet creates two notches.
/// The default 800 Hz centre needs at least 1778 Hz output; lower it at lower rates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Phaser {
    pub rate: ModulationRate,
    /// Centre of the logarithmic sweep, 1 Hz..=0.45 * sample rate.
    pub centre_hz: f32,
    /// Sweep +/- this many octaves, 0..=4. Instantaneous frequency is clamped to
    /// 1 Hz..=0.45 * sample rate, including during ramps.
    pub depth_octaves: f32,
    /// -0.95..=0.95, from the previous frame's allpass output.
    pub feedback: f32,
    /// Right-channel LFO offset in turns, 0..=1.
    pub stereo_phase: f32,
    /// Linear dry/wet blend, 0..=1.
    pub mix: f32,
}
impl Default for Phaser {
    fn default() -> Self {
        Self {
            rate: ModulationRate::Hertz(0.4),
            centre_hz: 800.0,
            depth_octaves: 2.0,
            feedback: 0.2,
            stereo_phase: 0.5,
            mix: 0.5,
        }
    }
}
impl Phaser {
    pub(super) fn values(self, rate: u32) -> Result<[f64; 6]> {
        within(self.centre_hz as f64, 1.0, super::top_frequency(rate))?;
        within(self.depth_octaves as f64, 0.0, 4.0)?;
        feedback_range(self.feedback)?;
        within(self.stereo_phase as f64, 0.0, 1.0)?;
        within(self.mix as f64, 0.0, 1.0)?;
        Ok([
            self.rate.hz()?,
            self.centre_hz as f64,
            self.depth_octaves as f64,
            self.feedback as f64,
            self.stereo_phase as f64,
            self.mix as f64,
        ])
    }
}

/// Signed PCM quantization plus sample-and-hold rate reduction. At integer `bits`,
/// exactly 2^bits levels span -1..=1-2^(1-bits), rounded to nearest (ties away from
/// zero). Fractional bits blend adjacent integer quantizers for smooth automation.
/// Captures the first frame, then advances one shared stereo phase per frame.
/// Aliasing and quantization/hold steps are intentional; no dither or anti-aliasing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bitcrusher {
    /// 2..=24, including fractional values for automation.
    pub bits: f32,
    /// Capture rate / output rate, 0.001..=1. Default 0.25 (one in four frames).
    pub rate_ratio: f32,
    /// Linear dry/wet blend, 0..=1.
    pub mix: f32,
}
impl Default for Bitcrusher {
    fn default() -> Self {
        Self {
            bits: 8.0,
            rate_ratio: 0.25,
            mix: 1.0,
        }
    }
}
impl Bitcrusher {
    pub(super) fn values(self) -> Result<[f64; 6]> {
        within(self.bits as f64, 2.0, 24.0)?;
        within(self.rate_ratio as f64, 0.001f32 as f64, 1.0)?;
        within(self.mix as f64, 0.0, 1.0)?;
        Ok([
            self.bits as f64,
            self.rate_ratio as f64,
            self.mix as f64,
            0.0,
            0.0,
            0.0,
        ])
    }
}

/// Symmetric cubic soft saturation. For driven input v, f(v)=v-v^3/3 when |v|<1,
/// otherwise sign(v)*2/3. The slope joins continuously at +/-1. This is a colour
/// effect, not a physical tape model.
///
/// With `oversample: 1` (the default) the curve runs at the bus rate, with no
/// latency, and harmonics above Nyquist alias. `oversample: 2` or `4` runs it at that
/// multiple of the rate between linear-phase windowed-sinc filters, which removes
/// most aliasing (see `docs/saturation-oversampling.md` for the measurements). The
/// filters delay the whole effect, dry path included, by
/// [`SATURATION_OVERSAMPLE_LATENCY`] frames, reported by [`Saturation::latency_frames`].
/// The factor is prepared with the chain: an update cannot change it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Saturation {
    /// Input drive, 0..=36 dB.
    pub drive_db: f32,
    /// Wet output gain, -24..=24 dB.
    pub output_db: f32,
    /// Linear dry/wet blend, 0..=1.
    pub mix: f32,
    /// 1, 2 or 4. Fixed when the chain is installed.
    pub oversample: u8,
}
impl Default for Saturation {
    fn default() -> Self {
        Self {
            drive_db: 6.0,
            output_db: 0.0,
            mix: 1.0,
            oversample: 1,
        }
    }
}

/// Frames by which an oversampled [`Saturation`] delays its output, dry path
/// included, at either factor: 40 frames, 0.83 ms at 48 kHz.
pub const SATURATION_OVERSAMPLE_LATENCY: usize = 40;

impl Saturation {
    /// Frames this effect delays the bus: zero without oversampling, otherwise
    /// [`SATURATION_OVERSAMPLE_LATENCY`].
    pub fn latency_frames(&self) -> usize {
        if self.oversample > 1 {
            SATURATION_OVERSAMPLE_LATENCY
        } else {
            0
        }
    }
    pub(super) fn factor(self) -> Result<usize> {
        match self.oversample {
            1 | 2 | 4 => Ok(self.oversample as usize),
            _ => Err(crate::Error::invalid(
                "Saturation oversampling must be 1, 2 or 4",
            )),
        }
    }
    pub(super) fn values(self) -> Result<[f64; 6]> {
        within(self.drive_db as f64, 0.0, 36.0)?;
        within(self.output_db as f64, -24.0, 24.0)?;
        within(self.mix as f64, 0.0, 1.0)?;
        self.factor()?;
        Ok([
            self.drive_db as f64,
            self.output_db as f64,
            self.mix as f64,
            0.0,
            0.0,
            0.0,
        ])
    }
}

pub(super) enum Processor {
    ModDelay {
        ring: Vec<f64>,
        at: usize,
        phase: f64,
        chorus: bool,
    },
    Phaser {
        memory: Box<[[f64; 4]]>,
        feedback: [f64; 8],
        phase: f64,
    },
    Crusher {
        held: [f64; 8],
        phase: f64,
    },
    Ensemble {
        ring: Vec<f64>,
        at: usize,
        slow: f64,
        fast: f64,
    },
    Saturation,
    Oversampled(Box<Oversampler>),
}
impl Processor {
    pub(super) fn new(kind: u8, rate: u32, channels: usize, factor: usize) -> Self {
        match kind {
            5 | 6 => Self::ModDelay {
                ring: vec![
                    0.0;
                    ((rate as f64 * if kind == 5 { 0.08 } else { 0.02 }).ceil() as usize + 2)
                        * channels
                ],
                at: 0,
                phase: 0.0,
                chorus: kind == 5,
            },
            7 => Self::Phaser {
                memory: vec![[0.0; 4]; channels].into_boxed_slice(),
                feedback: [0.0; 8],
                phase: 0.0,
            },
            8 => Self::Crusher {
                held: [0.0; 8],
                phase: 1.0,
            },
            18 => Self::Ensemble {
                ring: vec![
                    0.0;
                    ((rate as f64 * ENSEMBLE_MAX_SECONDS).ceil() as usize + 2) * channels
                ],
                at: 0,
                slow: 0.0,
                fast: 0.0,
            },
            _ if factor > 1 => Self::Oversampled(Box::new(Oversampler::new(factor, channels))),
            _ => Self::Saturation,
        }
    }
    pub(super) fn process(&mut self, x: &mut [f64; 8], p: [f64; 8], rate: u32, channels: usize) {
        match self {
            Self::ModDelay {
                ring,
                at,
                phase,
                chorus,
            } => {
                // Endpoint-valid settings can cross a bound during nonlinear ramps.
                let max = rate as f64 * if *chorus { 0.08 } else { 0.02 };
                for c in 0..channels {
                    let phase = *phase + c as f64 * p[4];
                    let delay = (p[1] + p[2] * sin_turns(phase)).clamp(1.0, max);
                    let mut wet = read(ring, *at, delay, c, channels);
                    if *chorus {
                        let delay = (p[1] + p[2] * sin_turns(phase + 0.25)).clamp(1.0, max);
                        wet = (wet + read(ring, *at, delay, c, channels)) * 0.5;
                    }
                    ring[*at * channels + c] = finite(x[c] + wet * p[3]);
                    x[c] = x[c] * (1.0 - p[5]) + wet * p[5];
                }
                *at = (*at + 1) % (ring.len() / channels);
                advance(phase, p[0] / rate as f64);
            }
            Self::Phaser {
                memory,
                feedback,
                phase,
            } => {
                for c in 0..channels {
                    let hz = (p[1] * exp2(p[2] * sin_turns(*phase + c as f64 * p[4])))
                        .clamp(1.0, rate as f64 * 0.45);
                    let turns = hz / (2.0 * rate as f64);
                    let g = sin_turns(turns) / cos_turns(turns);
                    let a = (g - 1.0) / (g + 1.0);
                    let mut wet = finite(x[c] + feedback[c] * p[3]);
                    for state in &mut memory[c] {
                        let output = a * wet + *state;
                        *state = finite(wet - a * output);
                        wet = finite(output);
                    }
                    feedback[c] = wet;
                    x[c] = x[c] * (1.0 - p[5]) + wet * p[5];
                }
                advance(phase, p[0] / rate as f64);
            }
            Self::Crusher { held, phase } => {
                if *phase >= 1.0 {
                    *held = *x;
                    *phase -= phase.floor();
                }
                *phase += p[1];
                let bits = p[0].floor() as u32;
                let fraction = p[0] - bits as f64;
                for c in 0..channels {
                    let low = quantize(held[c], bits);
                    let high = quantize(held[c], (bits + 1).min(24));
                    let wet = low + (high - low) * fraction;
                    x[c] = x[c] * (1.0 - p[2]) + wet * p[2];
                }
            }
            Self::Ensemble {
                ring,
                at,
                slow,
                fast,
            } => {
                // Endpoint-valid settings can cross a bound during ramps.
                let max = rate as f64 * ENSEMBLE_MAX_SECONDS;
                for c in 0..channels {
                    let offset = c as f64 / 6.0;
                    let mut wet = 0.0;
                    for tap in 0..3 {
                        let turn = offset + tap as f64 / 3.0;
                        let delay = (p[2]
                            + p[3] * sin_turns(*slow + turn)
                            + p[4] * sin_turns(*fast + turn))
                        .clamp(1.0, max);
                        wet += read(ring, *at, delay, c, channels);
                    }
                    let wet = wet / 3.0;
                    ring[*at * channels + c] = x[c];
                    x[c] = x[c] * (1.0 - p[5]) + wet * p[5];
                }
                *at = (*at + 1) % (ring.len() / channels);
                advance(slow, p[0] / rate as f64);
                advance(fast, p[1] / rate as f64);
            }
            Self::Saturation => {
                let drive = db_to_gain(p[0]);
                let gain = db_to_gain(p[1]);
                for sample in &mut x[..channels] {
                    let wet = curve(*sample * drive) * gain;
                    *sample = *sample * (1.0 - p[2]) + wet * p[2];
                }
            }
            Self::Oversampled(o) => o.process(x, p, channels),
        }
    }
}
fn curve(v: f64) -> f64 {
    if v.abs() >= 1.0 {
        v.signum() * (2.0 / 3.0)
    } else {
        v - v * v * v / 3.0
    }
}

/// Saturation at 2 or 4 times the rate. Both filters are the same linear-phase
/// low-pass, `factor * LATENCY + 1` taps cut at the bus Nyquist with a
/// Blackman–Harris window, so the round trip delays by exactly `LATENCY` frames.
/// The dry path is delayed to match.
pub(super) struct Oversampler {
    factor: usize,
    /// The low-pass, symmetric, `factor * LATENCY + 1` taps.
    taps: Vec<f64>,
    /// Its polyphase branches, `LATENCY + 1` taps each, oldest input first.
    branches: Vec<f64>,
    /// Per channel, each ring stored twice in a row so that every filter window is
    /// one contiguous slice: recent input frames, the oversampled curve output, and
    /// the dry path.
    input: Vec<f64>,
    high: Vec<f64>,
    dry: Vec<f64>,
    /// Ring positions: input and dry advance one per frame, high `factor` per frame.
    at: usize,
    high_at: usize,
}
impl Oversampler {
    const LATENCY: usize = SATURATION_OVERSAMPLE_LATENCY;
    const FRAMES: usize = Self::LATENCY + 1;
    fn new(factor: usize, channels: usize) -> Self {
        let n = factor * Self::LATENCY + 1;
        let middle = (n - 1) as f64 / 2.0;
        let cutoff = 0.5 / factor as f64;
        let mut taps: Vec<f64> = (0..n)
            .map(|i| {
                let t = i as f64 - middle;
                let x = 2.0 * cutoff * t;
                // sin(pi x) / (pi x), with sin(pi x) as half a turn of x.
                let sinc = if t == 0.0 {
                    1.0
                } else {
                    sin_turns(x / 2.0) / (std::f64::consts::PI * x)
                };
                let w = i as f64 / (n - 1) as f64;
                let window = 0.35875 - 0.48829 * cos_turns(w) + 0.14128 * cos_turns(2.0 * w)
                    - 0.01168 * cos_turns(3.0 * w);
                sinc * window
            })
            .collect();
        let sum: f64 = taps.iter().sum();
        for tap in &mut taps {
            *tap /= sum;
        }
        // Branch j holds taps j, j + factor, ...; zero-stuffed interpolation needs only
        // these, and the factor restores the level the stuffed zeros would lose.
        let mut branches = vec![0.0; factor * Self::FRAMES];
        for j in 0..factor {
            for i in 0..Self::FRAMES {
                let k = Self::LATENCY - i;
                if let Some(tap) = taps.get(j + k * factor) {
                    branches[j * Self::FRAMES + i] = tap * factor as f64;
                }
            }
        }
        Self {
            factor,
            taps,
            branches,
            input: vec![0.0; channels * 2 * Self::FRAMES],
            high: vec![0.0; channels * 2 * (n + factor)],
            dry: vec![0.0; channels * 2 * Self::FRAMES],
            at: 0,
            high_at: 0,
        }
    }
    fn process(&mut self, x: &mut [f64; 8], p: [f64; 8], channels: usize) {
        let drive = db_to_gain(p[0]);
        let gain = db_to_gain(p[1]);
        let l = self.factor;
        let n = self.taps.len();
        let f = Self::FRAMES;
        let r = n + l;
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        for (c, sample) in x.iter_mut().enumerate().take(channels) {
            let input = &mut self.input[c * 2 * f..(c + 1) * 2 * f];
            input[self.at] = *sample;
            input[self.at + f] = *sample;
            // The last FRAMES inputs, oldest first, end at the second copy.
            let window = &input[self.at + 1..self.at + f + 1];
            let high = &mut self.high[c * 2 * r..(c + 1) * 2 * r];
            for j in 0..l {
                let u = dot(&self.branches[j * f..(j + 1) * f], window);
                let v = finite(curve(u * drive) * gain);
                let at = (self.high_at + j) % r;
                high[at] = v;
                high[at + r] = v;
            }
            // Decimation keeps the high-rate sample aligned with this frame's first
            // branch, so the two filters delay by whole frames. The taps are
            // symmetric, so their order does not matter.
            let wet = dot(
                &self.taps,
                &high[self.high_at + r + 1 - n..self.high_at + r + 1],
            );
            let dry = &mut self.dry[c * 2 * f..(c + 1) * 2 * f];
            dry[self.at] = *sample;
            dry[self.at + f] = *sample;
            // The oldest of FRAMES entries is LATENCY frames old.
            let delayed = dry[self.at + 1];
            *sample = delayed * (1.0 - p[2]) + wet * p[2];
        }
        self.at = (self.at + 1) % f;
        self.high_at = (self.high_at + l) % r;
    }
}

fn read(ring: &[f64], at: usize, delay: f64, channel: usize, channels: usize) -> f64 {
    let frames = ring.len() / channels;
    let mut pos = at as f64 - delay;
    if pos < 0.0 {
        pos += frames as f64;
    }
    let a = pos.floor() as usize;
    let fraction = pos - a as f64;
    ring[a * channels + channel] * (1.0 - fraction)
        + ring[((a + 1) % frames) * channels + channel] * fraction
}
fn advance(phase: &mut f64, step: f64) {
    *phase += step;
    *phase -= phase.floor();
}
fn quantize(value: f64, bits: u32) -> f64 {
    let scale = (1u64 << (bits - 1)) as f64;
    (value.clamp(-1.0, 1.0) * scale)
        .round()
        .clamp(-scale, scale - 1.0)
        / scale
}

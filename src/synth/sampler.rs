//! Multisample instruments (#130): decoded recordings mapped across keys and
//! velocities, pitched by windowed-sinc interpolation, with seeded round robin,
//! crossfaded sustain loops and choke groups.
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use super::score::Pitch;
use crate::interp::{HALF, SincBank, TAPS};
use crate::math::{exp2, sin_turns};
use crate::{Audio, Error, Result};

/// Frames one sample may hold: about 5.8 minutes at 48 kHz.
pub const MAX_SAMPLE_FRAMES: usize = 1 << 24;
/// Frames a [`SampleBank`] may hold in all, counted once per inserted sample.
pub const MAX_SAMPLE_BANK_FRAMES: usize = 1 << 26;
/// Samples a [`SampleBank`] may name.
pub const MAX_BANK_SAMPLES: usize = 4096;
/// Zones one [`Sampler`] may map.
pub const MAX_SAMPLER_ZONES: usize = 256;
/// Voices one [`Sampler`] may sound at once on a track.
pub const MAX_SAMPLER_VOICES: u8 = 32;
/// Frames of a sustain loop's crossfade.
pub const MAX_LOOP_CROSSFADE: u32 = 1 << 16;
/// Longest sample name, in bytes.
pub const MAX_SAMPLE_NAME_BYTES: usize = 64;
/// Milliseconds over which a choke group silences a voice.
pub const CHOKE_MS: u32 = 5;

/// Fixed-point position: 32 integer and 32 fractional bits of a source frame.
const ONE: u64 = 1 << 32;
/// The fastest playback, in source frames per output frame; faster notes play at it.
const MAX_STEP: f64 = 64.0;

struct SampleInner {
    data: Vec<Vec<f32>>,
    rate: u32,
    frames: usize,
    hash: u64,
}

/// One recording a sampler zone plays: one or two channels of `f32` at the
/// recording's own rate, shared cheaply between zones, instruments and copies.
///
/// Two samples are equal when their rate, channels and every sample's bits are
/// equal. A content hash computed once at construction makes hashing and most
/// comparisons cheap.
#[derive(Clone)]
pub struct SampleData(Arc<SampleInner>);
impl SampleData {
    /// Takes the audio's channels and rate. Mono and stereo audio of 1 to
    /// [`MAX_SAMPLE_FRAMES`] frames are accepted.
    pub fn new(audio: &Audio) -> Result<Self> {
        let channels = audio.channels();
        if !(1..=2).contains(&channels) {
            return Err(Error::invalid("A sampler sample must be mono or stereo"));
        }
        let frames = audio.frames();
        if frames == 0 {
            return Err(Error::invalid("A sampler sample needs at least one frame"));
        }
        if frames > MAX_SAMPLE_FRAMES {
            return Err(Error::limit(format!(
                "A sampler sample holds at most {MAX_SAMPLE_FRAMES} frames"
            )));
        }
        let data = audio.all_channels().to_vec();
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        let mut mix = |word: u64| hash = (hash ^ word).wrapping_mul(0x0100_0000_01b3);
        mix(audio.sample_rate() as u64);
        mix(channels as u64);
        mix(frames as u64);
        for channel in &data {
            for sample in channel {
                mix(sample.to_bits() as u64);
            }
        }
        Ok(Self(Arc::new(SampleInner {
            data,
            rate: audio.sample_rate(),
            frames,
            hash,
        })))
    }
    pub fn frames(&self) -> usize {
        self.0.frames
    }
    pub fn channels(&self) -> usize {
        self.0.data.len()
    }
    pub fn sample_rate(&self) -> u32 {
        self.0.rate
    }
    /// The audio again, as decoded.
    pub fn to_audio(&self) -> Result<Audio> {
        Audio::new(self.0.data.clone(), self.0.rate)
    }
    fn value(&self, channel: usize, index: usize) -> f32 {
        let data = &self.0.data;
        data[channel.min(data.len() - 1)][index]
    }
}
impl PartialEq for SampleData {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (&self.0, &other.0);
        Arc::ptr_eq(&self.0, &other.0)
            || (a.hash == b.hash
                && a.rate == b.rate
                && a.frames == b.frames
                && a.data.len() == b.data.len()
                && a.data
                    .iter()
                    .zip(&b.data)
                    .all(|(x, y)| x.iter().zip(y).all(|(p, q)| p.to_bits() == q.to_bits())))
    }
}
impl Eq for SampleData {}
impl Hash for SampleData {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.0.hash);
    }
}
impl fmt::Debug for SampleData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SampleData")
            .field("frames", &self.0.frames)
            .field("channels", &self.0.data.len())
            .field("sample_rate", &self.0.rate)
            .field("hash", &format_args!("{:016x}", self.0.hash))
            .finish()
    }
}

/// Named samples that the `sampler` blocks of a score refer to, given to
/// [`super::Score::parse_with`]. Names take ASCII letters, digits, `_`, `-` and
/// `.`, up to [`MAX_SAMPLE_NAME_BYTES`] bytes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SampleBank {
    entries: Vec<(String, SampleData)>,
    frames: usize,
}
impl SampleBank {
    pub fn new() -> Self {
        Self::default()
    }
    /// Adds a sample under a new name. Fails for an invalid or repeated name, and
    /// past [`MAX_BANK_SAMPLES`] samples or [`MAX_SAMPLE_BANK_FRAMES`] frames.
    pub fn insert(&mut self, name: &str, sample: SampleData) -> Result<()> {
        if !valid_name(name) {
            return Err(Error::invalid(format!(
                "Sample name {name:?} must be 1 to {MAX_SAMPLE_NAME_BYTES} ASCII letters, digits, _, - or ."
            )));
        }
        if self.get(name).is_some() {
            return Err(Error::invalid(format!(
                "Sample {name} is already in the bank"
            )));
        }
        if self.entries.len() >= MAX_BANK_SAMPLES {
            return Err(Error::limit(format!(
                "A sample bank holds at most {MAX_BANK_SAMPLES} samples"
            )));
        }
        let frames = self.frames + sample.frames();
        if frames > MAX_SAMPLE_BANK_FRAMES {
            return Err(Error::limit(format!(
                "A sample bank holds at most {MAX_SAMPLE_BANK_FRAMES} frames"
            )));
        }
        self.frames = frames;
        self.entries.push((name.to_owned(), sample));
        Ok(())
    }
    pub fn get(&self, name: &str) -> Option<&SampleData> {
        self.entries
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, sample)| sample)
    }
    /// The names in insertion order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(name, _)| name.as_str())
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_SAMPLE_NAME_BYTES
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// How a sampler picks among the zones that match a note's key and velocity.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum RoundRobin {
    /// The first matching zone in the sampler's order. The default.
    #[default]
    Off,
    /// The matching zones in turn, counted per track from the track's first note.
    Cycle,
    /// A matching zone drawn from the sampler's seed, the track and the note's
    /// index in it, so every render picks the same.
    Random,
}
impl RoundRobin {
    pub(super) const NAMES: [(&'static str, RoundRobin); 3] = [
        ("off", RoundRobin::Off),
        ("cycle", RoundRobin::Cycle),
        ("random", RoundRobin::Random),
    ];
}

/// A sustain loop in a zone's sample: frames `start..end`, repeated while the
/// note is held and through its release. `crossfade` frames before `end` blend
/// into the frames before `start` with equal-power curves, so the jump back is
/// smooth.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SampleLoop {
    pub start: u32,
    /// Exclusive.
    pub end: u32,
    /// At most the loop's length, its start and [`MAX_LOOP_CROSSFADE`].
    pub crossfade: u32,
}

/// One recording mapped to a range of keys and velocities.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SamplerZone {
    pub sample: SampleData,
    /// The key the recording plays at its own pitch. Other keys transpose it.
    pub root: Pitch,
    /// The lowest and highest keys the zone plays, inclusive.
    pub low: Pitch,
    pub high: Pitch,
    /// The lowest and highest velocities the zone plays, inclusive, 0..=127.
    pub velocity: (u8, u8),
    /// Fine tuning, -1200..=1200 cents.
    pub tune_cents: i16,
    /// Level, in tenths of a decibel, -600..=240.
    pub gain_tenths_db: i16,
    /// Added to the instrument's pan, -100..=100 percent; the sum is clamped.
    pub pan: i8,
    /// First frame played.
    pub start: u32,
    /// Exclusive last frame; `None` plays to the end of the sample.
    pub end: Option<u32>,
    pub sample_loop: Option<SampleLoop>,
    /// Choke group, 1..=255, or 0 for none. A note whose zone has a group
    /// silences, within [`CHOKE_MS`], the other voices of the same track whose
    /// zones share it, as a closed hi-hat cuts an open one.
    pub cut: u8,
}
impl SamplerZone {
    /// The whole sample on every key and velocity, at its pitch on `root`.
    pub fn new(sample: SampleData, root: Pitch) -> Self {
        Self {
            sample,
            root,
            low: Pitch::new(0).expect("MIDI 0"),
            high: Pitch::new(127).expect("MIDI 127"),
            velocity: (0, 127),
            tune_cents: 0,
            gain_tenths_db: 0,
            pan: 0,
            start: 0,
            end: None,
            sample_loop: None,
            cut: 0,
        }
    }
    fn end_frame(&self) -> u32 {
        self.end.unwrap_or(self.sample.frames() as u32)
    }
    pub fn validate(&self) -> Result<()> {
        if self.low > self.high {
            return Err(Error::invalid("A zone's lowest key is above its highest"));
        }
        let (low, high) = self.velocity;
        if low > high || high > 127 {
            return Err(Error::invalid(
                "A zone's velocities must be ordered within 0..=127",
            ));
        }
        if !(-1200..=1200).contains(&self.tune_cents) {
            return Err(Error::invalid("A zone's tune must be -1200..=1200 cents"));
        }
        if !(-600..=240).contains(&self.gain_tenths_db) {
            return Err(Error::invalid("A zone's gain must be -60..=24 dB"));
        }
        if !(-100..=100).contains(&self.pan) {
            return Err(Error::invalid("A zone's pan must be -100..=100"));
        }
        let frames = self.sample.frames() as u64;
        if self.end.is_some_and(|end| end as u64 > frames) {
            return Err(Error::invalid(format!(
                "A zone's end is past its sample's {frames} frames"
            )));
        }
        let end = self.end_frame();
        if self.start >= end {
            return Err(Error::invalid("A zone's start must be before its end"));
        }
        if let Some(l) = self.sample_loop {
            if l.start < self.start || l.start >= l.end || l.end > end {
                return Err(Error::invalid(
                    "A loop must lie within the zone's frames, its start before its end",
                ));
            }
            if l.crossfade > MAX_LOOP_CROSSFADE
                || l.crossfade > l.end - l.start
                || l.crossfade > l.start
            {
                return Err(Error::invalid(format!(
                    "A loop's crossfade is at most its length, its start and {MAX_LOOP_CROSSFADE} frames"
                )));
            }
        }
        Ok(())
    }
}

/// A multisample instrument: zones of recordings across keys and velocities.
/// See the module documentation's sampler section for the text form.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Sampler {
    pub zones: Vec<SamplerZone>,
    /// Voices that sound at once on a track, 1..=[`MAX_SAMPLER_VOICES`]. The
    /// default is 8.
    pub voices: u8,
    /// -100..=100 percent.
    pub pan: i8,
    /// Ignores note-offs: each note plays its zone to the end, as drum hits do.
    /// Loops are not allowed then.
    pub one_shot: bool,
    pub round_robin: RoundRobin,
    /// Seed of [`RoundRobin::Random`].
    pub seed: u32,
}
impl Sampler {
    pub fn new(zones: Vec<SamplerZone>) -> Self {
        Self {
            zones,
            voices: 8,
            pan: 0,
            one_shot: false,
            round_robin: RoundRobin::Off,
            seed: 1,
        }
    }
    pub fn validate(&self) -> Result<()> {
        if self.zones.is_empty() {
            return Err(Error::invalid("A sampler needs at least one zone"));
        }
        if self.zones.len() > MAX_SAMPLER_ZONES {
            return Err(Error::limit(format!(
                "A sampler holds at most {MAX_SAMPLER_ZONES} zones"
            )));
        }
        if !(1..=MAX_SAMPLER_VOICES).contains(&self.voices) {
            return Err(Error::invalid(format!(
                "A sampler's voices must be 1..={MAX_SAMPLER_VOICES}"
            )));
        }
        if !(-100..=100).contains(&self.pan) {
            return Err(Error::invalid("A sampler's pan must be -100..=100"));
        }
        for zone in &self.zones {
            zone.validate()?;
            if self.one_shot && zone.sample_loop.is_some() {
                return Err(Error::invalid(
                    "A one-shot sampler plays each zone to its end, so its zones take no loops",
                ));
            }
        }
        Ok(())
    }
}

/// A loop prepared for playback, with the crossfaded frames before its end.
#[derive(Clone, Debug)]
struct LoopPlan {
    start: u64,
    end: u64,
    /// First frame read from `tail`.
    fade_from: u64,
    tail: Vec<Vec<f32>>,
}

#[derive(Clone, Debug)]
pub(super) struct ZonePlan {
    low: u8,
    high: u8,
    velocity: (u8, u8),
    sample: SampleData,
    start: u64,
    end: u64,
    looping: Option<LoopPlan>,
    /// Cents of the note `root` minus the tuning, as `Event::cents` counts them.
    root_cents: f64,
    /// Source frames per output frame at the root.
    base: f64,
    pub(super) gain: f64,
    /// The zone's own pan, -1..=1, added to the instrument's.
    pub(super) pan: f64,
    pub(super) cut: u8,
}
impl ZonePlan {
    fn new(zone: &SamplerZone, rate: u32) -> Self {
        let looping = zone.sample_loop.map(|l| {
            let (start, end, fade) = (l.start as usize, l.end as usize, l.crossfade as usize);
            let tail = (0..zone.sample.channels())
                .map(|c| {
                    (0..fade)
                        .map(|i| {
                            // Equal power: the loop's end fades out as the frames
                            // before its start fade in, reaching them at the jump.
                            let t = (i as f64 + 0.5) / fade as f64;
                            let out = sin_turns(0.25 - t / 4.0);
                            let into = sin_turns(t / 4.0);
                            (zone.sample.value(c, end - fade + i) as f64 * out
                                + zone.sample.value(c, start - fade + i) as f64 * into)
                                as f32
                        })
                        .collect()
                })
                .collect();
            LoopPlan {
                start: start as u64,
                end: end as u64,
                fade_from: (end - fade) as u64,
                tail,
            }
        });
        Self {
            low: zone.low.midi(),
            high: zone.high.midi(),
            velocity: zone.velocity,
            sample: zone.sample.clone(),
            start: zone.start as u64,
            end: zone.end_frame() as u64,
            looping,
            root_cents: (zone.root.midi() as f64 - 69.0) * 100.0 - zone.tune_cents as f64,
            base: zone.sample.sample_rate() as f64 / rate as f64,
            gain: crate::math::db_to_gain(zone.gain_tenths_db as f64 / 10.0),
            pan: zone.pan as f64 / 100.0,
            cut: zone.cut,
        }
    }
    fn matches(&self, midi: u8, velocity: u8) -> bool {
        (self.low..=self.high).contains(&midi)
            && (self.velocity.0..=self.velocity.1).contains(&velocity)
    }
    /// Source frames per output frame for a note `cents` above A4.
    fn step(&self, cents: f64) -> f64 {
        (self.base * exp2((cents - self.root_cents) / 1200.0)).min(MAX_STEP)
    }
    /// [`Self::step`] in the voice's fixed point, at least its smallest unit.
    fn fixed_step(&self, cents: f64) -> u64 {
        ((self.step(cents) * ONE as f64).round() as u64).max(1)
    }
    /// The sample at virtual frame `i`: silence before the start, the loop's frames
    /// again past its end, and silence past the end of a zone without a loop.
    fn tap(&self, i: i64, channel: usize) -> f64 {
        if i < self.start as i64 {
            return 0.0;
        }
        let mut i = i as u64;
        match &self.looping {
            Some(l) => {
                if i >= l.end {
                    i = l.start + (i - l.start) % (l.end - l.start);
                }
                if i >= l.fade_from {
                    let tail = &l.tail[channel.min(l.tail.len() - 1)];
                    return tail[(i - l.fade_from) as usize] as f64;
                }
            }
            None if i >= self.end => return 0.0,
            None => {}
        }
        self.sample.value(channel, i as usize) as f64
    }
}

/// A sampler prepared for one output rate.
#[derive(Clone, Debug)]
pub(super) struct SamplerPlan {
    pub(super) zones: Vec<ZonePlan>,
    pub(super) one_shot: bool,
    pub(super) round_robin: RoundRobin,
    pub(super) seed: u32,
    pub(super) pan: f64,
    bank: Arc<SincBank>,
    choke: u64,
}
impl SamplerPlan {
    pub(super) fn new(sampler: &Sampler, rate: u32, bank: Arc<SincBank>) -> Self {
        Self {
            zones: sampler
                .zones
                .iter()
                .map(|z| ZonePlan::new(z, rate))
                .collect(),
            one_shot: sampler.one_shot,
            round_robin: sampler.round_robin,
            seed: sampler.seed,
            pan: sampler.pan as f64 / 100.0,
            bank,
            choke: (CHOKE_MS as u64 * rate as u64).div_ceil(1000).max(1),
        }
    }
    /// Output frames a note of `zone` at `cents` can sound: the zone's frames at
    /// the note's playback speed, plus one.
    pub(super) fn sound_frames(&self, zone: u16, cents: f64) -> u64 {
        let z = &self.zones[zone as usize];
        ((z.end - z.start) << 32).div_ceil(z.fixed_step(cents)) + 1
    }
    /// The zone a note plays: among the zones matching its key and velocity, the
    /// first, the next in turn (`counters`, one per zone) or a seeded draw.
    pub(super) fn select(
        &self,
        midi: u8,
        velocity: u8,
        track: usize,
        note: usize,
        counters: &mut [u32],
    ) -> Option<u16> {
        let first = self.zones.iter().position(|z| z.matches(midi, velocity))?;
        let count = self.zones[first..]
            .iter()
            .filter(|z| z.matches(midi, velocity))
            .count();
        let pick = match self.round_robin {
            RoundRobin::Off => 0,
            RoundRobin::Cycle => {
                let n = counters[first];
                counters[first] = n.wrapping_add(1);
                n as usize % count
            }
            RoundRobin::Random => {
                let key = (self.seed as u64) << 32 ^ (track as u64) << 24 ^ note as u64;
                (splitmix64(key) % count as u64) as usize
            }
        };
        let index = self.zones[first..]
            .iter()
            .enumerate()
            .filter(|(_, z)| z.matches(midi, velocity))
            .nth(pick)
            .map(|(i, _)| first + i)?;
        Some(index as u16)
    }
}

fn splitmix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The playback state of one voice: no allocation, copied as it is.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SamplerVoice {
    zone: u16,
    /// Fixed-point virtual source frame.
    position: u64,
    step: u64,
    table: usize,
    /// Frames left of a choke fade, out of the plan's choke length.
    choke: Option<u64>,
}
impl SamplerVoice {
    pub(super) fn trigger(&mut self, plan: &SamplerPlan, zone: u16, cents: f64) {
        let z = &plan.zones[zone as usize];
        *self = Self {
            zone,
            position: z.start << 32,
            step: z.fixed_step(cents),
            table: SincBank::index(z.step(cents)),
            choke: None,
        };
    }
    pub(super) fn zone(&self) -> usize {
        self.zone as usize
    }
    /// Starts fading the voice out over the plan's choke length, unless it already is.
    pub(super) fn choke(&mut self, plan: &SamplerPlan) {
        self.choke.get_or_insert(plan.choke);
    }
    /// The next frame, left and right, or `None` once the zone has ended.
    pub(super) fn next(&mut self, plan: &SamplerPlan) -> Option<[f64; 2]> {
        let zone = &plan.zones[self.zone as usize];
        let index = (self.position >> 32) as i64;
        if zone.looping.is_none() && index as u64 >= zone.end {
            return None;
        }
        let fade = match &mut self.choke {
            Some(0) => return None,
            Some(left) => {
                let gain = *left as f64 / plan.choke as f64;
                *left -= 1;
                gain
            }
            None => 1.0,
        };
        let frac = self.position & (ONE - 1);
        let stereo = zone.sample.channels() == 2;
        let mut out = [0.0; 2];
        if self.step == ONE && frac == 0 {
            out[0] = zone.tap(index, 0);
            out[1] = if stereo { zone.tap(index, 1) } else { out[0] };
        } else {
            let table = &plan.bank.tables[self.table];
            let coefficients = table.coefficients(frac as f64 / ONE as f64);
            debug_assert_eq!(coefficients.len(), TAPS);
            for (k, &h) in coefficients.iter().enumerate() {
                let i = index + k as i64 - HALF + 1;
                let left = zone.tap(i, 0);
                out[0] += h * left;
                out[1] += h * if stereo { zone.tap(i, 1) } else { left };
            }
        }
        self.position += self.step;
        if let Some(l) = &zone.looping {
            let length = (l.end - l.start) << 32;
            while self.position >> 32 >= l.end {
                self.position -= length;
            }
        }
        Some(out.map(|v| v * fade))
    }
}

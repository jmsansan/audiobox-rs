//! The `sampler NAME` … `end` block: one `zone` line per recording.
use super::fm::{Pair, int, named, pairs, unknown};
use super::{Cursor, Parsed, Pos};
use crate::ErrorCode;
use crate::synth::sampler::{
    MAX_LOOP_CROSSFADE, MAX_SAMPLER_VOICES, MAX_SAMPLER_ZONES, RoundRobin, SampleBank, SampleLoop,
    Sampler, SamplerZone,
};
use crate::synth::score::{Envelope, Instrument, Pitch};

/// A key: a MIDI number, or a letter `a`..`g` with an optional `#`, `+` or `b` and an
/// octave digit 0..=9, where `c4` is middle C (60).
fn note(key: &str, value: &str, pos: Pos) -> Parsed<Pitch> {
    if let Ok(n) = value.parse::<u32>() {
        return u8::try_from(n)
            .ok()
            .and_then(|n| Pitch::new(n).ok())
            .ok_or_else(|| pos.invalid(format!("{key} must be a MIDI note 0..=127, not {n}")));
    }
    let bad = || {
        pos.syntax(format!(
            "{key} takes a note such as c4, f#2, f+2 or eb3 in octaves 0..=9, or a MIDI number 0..=127 for lower notes, not {value}"
        ))
    };
    let mut chars = value.chars();
    let letter = chars
        .next()
        .filter(|c| ('a'..='g').contains(c))
        .ok_or_else(bad)?;
    let rest = chars.as_str();
    // `#` or `+` (as in the score's notes) raises a semitone, `b` lowers one. The
    // octave is a single digit, so `f+2` cannot read as F with octave +2.
    let (accidental, octave) = if let Some(rest) = rest.strip_prefix(['#', '+']) {
        (1, rest)
    } else if let Some(rest) = rest.strip_prefix('b').filter(|r| !r.is_empty()) {
        (-1, rest)
    } else {
        (0, rest)
    };
    let octave = match octave.as_bytes() {
        [digit @ b'0'..=b'9'] => (digit - b'0') as i8,
        _ => return Err(bad()),
    };
    Pitch::from_name(letter, accidental, octave).map_err(|e| pos.wrap(e))
}

/// `LOW..HIGH`, each read by `part`.
fn range<T>(pair: &Pair, part: impl Fn(&str, Pos) -> Parsed<T>) -> Parsed<(T, T)> {
    let (low, high) = pair.value.split_once("..").ok_or_else(|| {
        pair.value_pos
            .syntax(format!("{} takes LOW..HIGH, not {}", pair.key, pair.value))
    })?;
    let high_pos = Pos {
        column: pair.value_pos.column + low.chars().count() + 2,
        ..pair.value_pos
    };
    Ok((part(low, pair.value_pos)?, part(high, high_pos)?))
}

/// Decibels with at most one decimal, as tenths: `-6`, `-6.5`, `+3`.
fn tenths_db(pair: &Pair) -> Parsed<i16> {
    let bad = || {
        pair.value_pos.syntax(format!(
            "gain takes decibels with at most one decimal, such as -6 or -4.5, not {}",
            pair.value
        ))
    };
    let (sign, digits) = match pair.value.as_bytes().first() {
        Some(b'-') => (-1, &pair.value[1..]),
        Some(b'+') => (1, &pair.value[1..]),
        _ => (1, pair.value),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    if whole.is_empty()
        || fraction.len() != 1
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(bad());
    }
    let whole: i64 = whole.parse().map_err(|_| bad())?;
    let tenths = sign * (whole * 10 + fraction.parse::<i64>().map_err(|_| bad())?);
    if !(-600..=240).contains(&tenths) {
        return Err(pair
            .value_pos
            .invalid(format!("gain must be -60..=24 dB, not {}", pair.value)));
    }
    Ok(tenths as i16)
}

/// Builds one sampler from its lines.
pub(in crate::synth) struct Block {
    name: String,
    start: Pos,
    sampler: Sampler,
    volume: u8,
    envelope: Envelope,
    /// Where `one-shot=on` was set, for the loop check.
    one_shot: Option<Pos>,
}
impl Block {
    pub(in crate::synth) fn header(start: Pos, cursor: &mut Cursor) -> Parsed<Self> {
        cursor.skip_space();
        let name = cursor.name("a sampler")?;
        if cursor.peek().is_some_and(|c| !c.is_whitespace()) {
            return Err(cursor
                .pos()
                .syntax("A name takes ASCII letters, digits, _ and -"));
        }
        let defaults = Instrument::sampler(Sampler::new(Vec::new()));
        let mut block = Self {
            name,
            start,
            sampler: Sampler::new(Vec::new()),
            volume: 15,
            envelope: defaults.envelope,
            one_shot: None,
        };
        for pair in pairs(cursor)? {
            match pair.key {
                "voices" => {
                    block.sampler.voices = pair.int(1, MAX_SAMPLER_VOICES as i64)? as u8;
                }
                "volume" => block.volume = pair.int(0, 15)? as u8,
                "pan" => block.sampler.pan = pair.int(-100, 100)? as i8,
                "adsr" => {
                    let [a, d, s, r] = pair.list::<4>(0, 60000)?;
                    if s > 100 {
                        return Err(pair
                            .value_pos
                            .invalid("adsr's sustain must be 0..=100 percent"));
                    }
                    block.envelope = Envelope {
                        attack_ms: a as u32,
                        decay_ms: d as u32,
                        sustain: s as u8,
                        release_ms: r as u32,
                    };
                }
                "release" => block.envelope.release_ms = pair.int(0, 60000)? as u32,
                "one-shot" => {
                    block.sampler.one_shot = pair.switch()?;
                    block.one_shot = block.sampler.one_shot.then_some(pair.pos);
                }
                "round-robin" => {
                    block.sampler.round_robin =
                        named(&RoundRobin::NAMES, pair.key, pair.value, pair.value_pos)?;
                }
                "seed" => block.sampler.seed = pair.int(0, u32::MAX as i64)? as u32,
                _ => return Err(unknown(&pair, "sampler")),
            }
        }
        Ok(block)
    }

    /// Reads a line inside the block; true at its `end`.
    pub(in crate::synth) fn line(
        &mut self,
        keyword: &str,
        pos: Pos,
        cursor: &mut Cursor,
        samples: &SampleBank,
    ) -> Parsed<bool> {
        match keyword {
            "zone" => self.zone(pos, cursor, samples)?,
            "end" => {
                cursor.skip_space();
                if cursor.peek().is_some() {
                    return Err(cursor.pos().syntax("Unexpected text after end"));
                }
                return Ok(true);
            }
            other => {
                return Err(pos.syntax(format!(
                    "Expected zone or end inside a sampler block, found {other}"
                )));
            }
        }
        Ok(false)
    }

    fn zone(&mut self, pos: Pos, cursor: &mut Cursor, samples: &SampleBank) -> Parsed<()> {
        if self.sampler.zones.len() >= MAX_SAMPLER_ZONES {
            return Err(pos.error(
                ErrorCode::LimitExceeded,
                format!("A sampler holds at most {MAX_SAMPLER_ZONES} zones"),
            ));
        }
        let pairs = pairs(cursor)?;
        let sample = pairs
            .iter()
            .find(|p| p.key == "sample")
            .ok_or_else(|| pos.syntax("A zone needs sample=NAME"))?;
        let data = samples.get(sample.value).ok_or_else(|| {
            sample.value_pos.invalid(format!(
                "Unknown sample {}; give its audio in the SampleBank passed to Score::parse_with",
                sample.value
            ))
        })?;
        let mut zone = SamplerZone::new(data.clone(), Pitch::C4);
        let mut root = None;
        let mut single = None;
        let mut keys = None;
        let mut loop_pos = None;
        let mut crossfade = None;
        // Where the start, end, loop and crossfade values are written, for conflicts.
        let (mut start_at, mut end_at, mut loop_at) = (None, None, None);
        for pair in &pairs {
            match pair.key {
                "sample" => {}
                "root" => root = Some(note("root", pair.value, pair.value_pos)?),
                "key" => single = Some((note("key", pair.value, pair.value_pos)?, pair.pos)),
                "keys" => {
                    keys = Some((range(pair, |v, p| note("keys", v, p))?, pair.pos));
                }
                "velocity" => {
                    let (low, high) = range(pair, |v, p| int("velocity", v, p, 0, 127))?;
                    if low > high {
                        return Err(pair
                            .value_pos
                            .invalid("velocity's low value is above its high value"));
                    }
                    zone.velocity = (low as u8, high as u8);
                }
                "tune" => zone.tune_cents = pair.int(-1200, 1200)? as i16,
                "gain" => zone.gain_tenths_db = tenths_db(pair)?,
                "pan" => zone.pan = pair.int(-100, 100)? as i8,
                "start" => {
                    zone.start = pair.int(0, u32::MAX as i64)? as u32;
                    start_at = Some(pair.value_pos);
                }
                "end" => {
                    zone.end = Some(pair.int(1, u32::MAX as i64)? as u32);
                    end_at = Some(pair.value_pos);
                }
                "loop" => {
                    let (start, end) = range(pair, |v, p| int("loop", v, p, 0, u32::MAX as i64))?;
                    zone.sample_loop = Some(SampleLoop {
                        start: start as u32,
                        end: end as u32,
                        crossfade: 0,
                    });
                    loop_pos = Some(pair.pos);
                    loop_at = Some(pair.value_pos);
                }
                "crossfade" => {
                    crossfade = Some((
                        pair.int(0, MAX_LOOP_CROSSFADE as i64)? as u32,
                        pair.pos,
                        pair.value_pos,
                    ));
                }
                "cut" => zone.cut = pair.int(0, 255)? as u8,
                _ => return Err(unknown(pair, "zone")),
            }
        }
        match (single, keys) {
            (Some(_), Some((_, keys_pos))) => {
                return Err(keys_pos.syntax("A zone takes key= or keys=, not both"));
            }
            (Some((key, _)), None) => {
                // A single-key zone plays at its recorded pitch unless a root moves it.
                zone.low = key;
                zone.high = key;
                zone.root = root.unwrap_or(key);
            }
            (None, Some(((low, high), keys_pos))) => {
                if low > high {
                    return Err(keys_pos.invalid("keys' low note is above its high note"));
                }
                zone.low = low;
                zone.high = high;
                zone.root = root.unwrap_or(Pitch::C4);
            }
            (None, None) => zone.root = root.unwrap_or(Pitch::C4),
        }
        if let Some((frames, at, _)) = crossfade {
            match &mut zone.sample_loop {
                Some(l) => l.crossfade = frames,
                None => return Err(at.syntax("crossfade needs a loop")),
            }
        }
        if let (Some(at), Some(_)) = (self.one_shot, zone.sample_loop) {
            return Err(loop_pos.unwrap_or(at).invalid(
                "A one-shot sampler plays each zone to its end, so its zones take no loops",
            ));
        }
        // Values that conflict with the sample or with each other point at the value.
        let frames = zone.sample.frames() as u64;
        if let (Some(end), Some(at)) = (zone.end, end_at) {
            if u64::from(end) > frames {
                return Err(at.invalid(format!("end is past the sample's {frames} frames")));
            }
        }
        let end = zone.end.map_or(frames, u64::from);
        if u64::from(zone.start) >= end {
            return Err(start_at
                .or(end_at)
                .unwrap_or(pos)
                .invalid("A zone's start must be before its end"));
        }
        if let Some(l) = zone.sample_loop {
            if l.start < zone.start || l.start >= l.end || u64::from(l.end) > end {
                return Err(loop_at.unwrap_or(pos).invalid(
                    "A loop must lie within the zone's frames, its start before its end",
                ));
            }
            if l.crossfade > l.end - l.start || l.crossfade > l.start - zone.start {
                let at = crossfade.map_or(pos, |(_, _, at)| at);
                return Err(at.invalid(
                    "A loop's crossfade is at most its length and the frames from the zone's start to the loop's",
                ));
            }
        }
        zone.validate().map_err(|e| pos.wrap(e))?;
        self.sampler.zones.push(zone);
        Ok(())
    }

    /// The finished instrument, with its name and the position of its header.
    pub(in crate::synth) fn finish(self) -> Parsed<(String, Instrument)> {
        if self.sampler.zones.is_empty() {
            return Err(self
                .start
                .invalid(format!("sampler {} needs at least one zone", self.name)));
        }
        let instrument = Instrument {
            volume: self.volume,
            envelope: self.envelope,
            ..Instrument::sampler(self.sampler)
        };
        instrument.validate().map_err(|e| self.start.wrap(e))?;
        Ok((self.name, instrument))
    }

    pub(in crate::synth) fn unclosed(&self) -> super::ParseError {
        self.start.syntax(format!(
            "sampler block {} is not closed with end",
            self.name
        ))
    }
}

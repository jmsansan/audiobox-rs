use super::{Parsed, Pos};
use crate::synth::{
    Duty, Envelope, FilterMode, Instrument, Lfo, LfoRate, MAX_FRAME_SAMPLES, MAX_TABLE_FRAMES,
    MorphTable, SecondOscillator, StringMachine, SubOscillator, Synthwave, TableFrames,
    VoiceFilter, Waveform,
};
use std::collections::BTreeSet;

pub(super) fn is_key(key: &str) -> bool {
    matches!(
        key,
        "synthwave"
            | "unison"
            | "detune"
            | "spread"
            | "pan"
            | "voices"
            | "glide"
            | "legato"
            | "filter"
            | "cutoff"
            | "resonance"
            | "keytrack"
            | "drive"
            | "filter-adsr"
            | "filter-env"
            | "pw"
            | "osc2"
            | "osc2-pitch"
            | "osc2-detune"
            | "osc2-level"
            | "osc2-sync"
            | "osc2-env"
            | "osc2-adsr"
            | "sub"
            | "sub-level"
            | "table"
            | "table-pos"
            | "table-env"
            | "table-adsr"
            | "strings"
            | "ensemble"
    ) || key.starts_with("lfo-")
}
fn number(s: &str, pos: Pos) -> Parsed<i64> {
    use std::num::IntErrorKind;
    s.parse::<i64>().map_err(|e| match e.kind() {
        IntErrorKind::PosOverflow | IntErrorKind::NegOverflow => {
            pos.invalid("Integer out of range")
        }
        _ => pos.syntax("Expected integer"),
    })
}
fn bounded(s: &str, min: i64, max: i64, pos: Pos) -> Parsed<i64> {
    let n = number(s, pos)?;
    if n < min || n > max {
        return Err(pos.invalid(format!("Value must be {min}..={max}")));
    }
    Ok(n)
}
fn switch(s: &str, pos: Pos) -> Parsed<bool> {
    match s {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(pos.syntax("Expected on or off")),
    }
}
fn lfo(s: &str, pos: Pos, max: i64) -> Parsed<Lfo> {
    let parts: Vec<_> = s.split(',').collect();
    let (rate, depth) = match parts.as_slice() {
        [hz, depth] => (
            LfoRate::MilliHertz(bounded(hz, 1, 20000, pos)? as u32),
            *depth,
        ),
        ["beats", num, den, depth] => (
            LfoRate::Beats {
                numerator: bounded(num, 1, 64, pos)? as u16,
                denominator: bounded(den, 1, 64, pos)? as u16,
            },
            *depth,
        ),
        _ => {
            return Err(
                pos.syntax("LFO needs millihertz,depth or beats,numerator,denominator,depth")
            );
        }
    };
    Ok(Lfo {
        rate,
        depth: bounded(depth, 0, max, pos)? as u16,
    })
}
pub(super) fn apply(
    options: Vec<(String, String, Pos)>,
    instrument: &mut Instrument,
) -> Parsed<()> {
    let first = options[0].2;
    let mut wide = Synthwave::default();
    let mut filter = VoiceFilter::default();
    let mut filter_mode = None;
    let mut filter_option = None;
    let mut osc2 = SecondOscillator::default();
    let (mut osc2_wave, mut osc2_option) = (None, None);
    let mut sub = SubOscillator::default();
    let (mut sub_octaves, mut sub_option) = (None, None);
    let mut table = MorphTable::default();
    let (mut table_frames, mut table_option) = (None, None);
    let mut strings = None;
    let mut ensemble = None;
    let mut seen = BTreeSet::new();
    for (key, value, pos) in options {
        if !seen.insert(key.clone()) {
            return Err(pos.syntax("Duplicate synthwave key"));
        }
        let range = |min, max| bounded(&value, min, max, pos);
        match key.as_str() {
            "synthwave" => {
                if value != "on" {
                    return Err(pos.syntax("Expected synthwave=on"));
                }
            }
            "unison" => wide.unison = range(1, 8)? as u8,
            "detune" => wide.detune = range(0, 100)? as u16,
            "spread" => wide.spread = range(0, 100)? as u8,
            "pan" => wide.pan = range(-100, 100)? as i8,
            "voices" => wide.voices = range(1, 16)? as u8,
            "glide" => wide.glide_ms = range(0, 60000)? as u32,
            "legato" => wide.legato = switch(&value, pos)?,
            "filter" => {
                filter_mode = Some(match value.as_str() {
                    "lowpass" => FilterMode::LowPass,
                    "highpass" => FilterMode::HighPass,
                    "bandpass" => FilterMode::BandPass,
                    "ladder" => FilterMode::Ladder,
                    _ => {
                        return Err(pos.syntax("Expected lowpass, highpass, bandpass or ladder"));
                    }
                })
            }
            "cutoff" => {
                filter.cutoff_hz = range(1, 96000)? as u32;
                filter_option = Some(pos);
            }
            "resonance" => {
                filter.resonance = range(50, 1000)? as u16;
                filter_option = Some(pos);
            }
            "drive" => {
                filter.drive = range(0, 100)? as u8;
                filter_option = Some(pos);
            }
            "keytrack" => {
                filter.keytrack = range(0, 200)? as u16;
                filter_option = Some(pos);
            }
            "filter-env" => {
                filter.envelope_cents = range(-9600, 9600)? as i16;
                filter_option = Some(pos);
            }
            "filter-adsr" => {
                let parts: Vec<_> = value.split(',').collect();
                let [a, d, s, r] = parts.as_slice() else {
                    return Err(pos.syntax("filter-adsr needs attack,decay,sustain,release"));
                };
                filter.envelope = Envelope {
                    attack_ms: bounded(a, 0, 60000, pos)? as u32,
                    decay_ms: bounded(d, 0, 60000, pos)? as u32,
                    sustain: bounded(s, 0, 100, pos)? as u8,
                    release_ms: bounded(r, 0, 60000, pos)? as u32,
                };
                filter_option = Some(pos);
            }
            "lfo-pitch" => wide.pitch_lfo = Some(lfo(&value, pos, 2400)?),
            "lfo-cutoff" => {
                wide.cutoff_lfo = Some(lfo(&value, pos, 9600)?);
                filter_option = Some(pos);
            }
            "lfo-amplitude" => wide.amplitude_lfo = Some(lfo(&value, pos, 100)?),
            "lfo-pan" => wide.pan_lfo = Some(lfo(&value, pos, 100)?),
            "pw" => wide.pulse_width = Some(range(5, 95)? as u8),
            "lfo-pw" => wide.pulse_width_lfo = Some(lfo(&value, pos, 45)?),
            "osc2" => {
                osc2_wave = Some(match value.as_str() {
                    "pulse" => Waveform::Pulse(Duty::Half),
                    "saw" => Waveform::Sawtooth,
                    "triangle" => Waveform::Triangle,
                    _ => return Err(pos.syntax("Expected pulse, saw or triangle")),
                })
            }
            "osc2-pitch" => {
                osc2.semitones = range(-24, 24)? as i8;
                osc2_option = Some(pos);
            }
            "osc2-detune" => {
                osc2.cents = range(-100, 100)? as i8;
                osc2_option = Some(pos);
            }
            "osc2-level" => {
                osc2.level = range(0, 100)? as u8;
                osc2_option = Some(pos);
            }
            "osc2-sync" => {
                osc2.sync = switch(&value, pos)?;
                osc2_option = Some(pos);
            }
            "osc2-env" => {
                osc2.envelope_cents = range(-4800, 4800)? as i16;
                osc2_option = Some(pos);
            }
            "osc2-adsr" => {
                let parts: Vec<_> = value.split(',').collect();
                let [a, d, s, r] = parts.as_slice() else {
                    return Err(pos.syntax("osc2-adsr needs attack,decay,sustain,release"));
                };
                osc2.envelope = Envelope {
                    attack_ms: bounded(a, 0, 60000, pos)? as u32,
                    decay_ms: bounded(d, 0, 60000, pos)? as u32,
                    sustain: bounded(s, 0, 100, pos)? as u8,
                    release_ms: bounded(r, 0, 60000, pos)? as u32,
                };
                osc2_option = Some(pos);
            }
            "lfo-osc2" => {
                osc2.lfo = Some(lfo(&value, pos, 2400)?);
                osc2_option = Some(pos);
            }
            "table" => {
                table_frames = Some(match value.as_str() {
                    "basic" => TableFrames::Basic,
                    "pulse" => TableFrames::Pulse,
                    _ => {
                        let frames: Vec<_> = value.split('/').collect();
                        if frames.len() > MAX_TABLE_FRAMES {
                            return Err(pos.invalid("A morph table has at most 64 frames"));
                        }
                        TableFrames::Custom(
                            frames
                                .iter()
                                .map(|f| super::chip::hex(f, true, MAX_FRAME_SAMPLES, pos))
                                .collect::<Parsed<_>>()?,
                        )
                    }
                })
            }
            "table-pos" => {
                table.position = range(0, 100)? as u8;
                table_option = Some(pos);
            }
            "table-env" => {
                table.envelope_amount = range(-100, 100)? as i8;
                table_option = Some(pos);
            }
            "table-adsr" => {
                let parts: Vec<_> = value.split(',').collect();
                let [a, d, s, r] = parts.as_slice() else {
                    return Err(pos.syntax("table-adsr needs attack,decay,sustain,release"));
                };
                table.envelope = Envelope {
                    attack_ms: bounded(a, 0, 60000, pos)? as u32,
                    decay_ms: bounded(d, 0, 60000, pos)? as u32,
                    sustain: bounded(s, 0, 100, pos)? as u8,
                    release_ms: bounded(r, 0, 60000, pos)? as u32,
                };
                table_option = Some(pos);
            }
            "lfo-table" => {
                table.lfo = Some(lfo(&value, pos, 100)?);
                table_option = Some(pos);
            }
            "strings" => {
                let parts: Vec<_> = value.split(',').collect();
                let [cello, viola, violin] = parts.as_slice() else {
                    return Err(pos.syntax("strings needs cello,viola,violin levels"));
                };
                strings = Some(StringMachine {
                    cello: bounded(cello, 0, 100, pos)? as u8,
                    viola: bounded(viola, 0, 100, pos)? as u8,
                    violin: bounded(violin, 0, 100, pos)? as u8,
                    ..Default::default()
                });
            }
            "ensemble" => ensemble = Some((range(0, 100)? as u8, pos)),
            "sub" => sub_octaves = Some(range(1, 2)? as u8),
            "sub-level" => {
                sub.level = range(0, 100)? as u8;
                sub_option = Some(pos);
            }
            _ => return Err(pos.syntax("Unknown synthwave key")),
        }
    }
    if let Some(mode) = filter_mode {
        filter.mode = mode;
        wide.filter = Some(filter);
    } else if let Some(pos) = filter_option {
        return Err(pos.invalid("Filter parameters need filter=MODE"));
    }
    if let Some(wave) = osc2_wave {
        osc2.waveform = wave;
        wide.osc2 = Some(osc2);
    } else if let Some(pos) = osc2_option {
        return Err(pos.invalid("Second-oscillator parameters need osc2=WAVE"));
    }
    if let Some(octaves) = sub_octaves {
        sub.octaves = octaves;
        wide.sub = Some(sub);
    } else if let Some(pos) = sub_option {
        return Err(pos.invalid("sub-level needs sub=OCTAVES"));
    }
    match (strings.as_mut(), ensemble) {
        (Some(s), Some((mix, _))) => s.ensemble = mix,
        (None, Some((_, pos))) => return Err(pos.invalid("ensemble needs strings=LEVELS")),
        _ => {}
    }
    instrument.strings = strings;
    if let Some(frames) = table_frames {
        table.frames = frames;
        instrument.morph = Some(table);
    } else if let Some(pos) = table_option {
        return Err(pos.invalid("Morph-table parameters need table=FRAMES"));
    }
    wide.validate().map_err(|e| first.wrap(e))?;
    instrument.synthwave = Some(wide);
    Ok(())
}

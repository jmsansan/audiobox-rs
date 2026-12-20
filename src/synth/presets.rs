//! Starting instruments written for this crate. `docs/instrument-presets.md` explains
//! each one.
use super::Instrument;

/// Names of the built-in instrument presets, for `preset=NAME` on an `instrument`
/// line and [`Instrument::preset`].
pub const INSTRUMENT_PRESETS: [&str; 12] = [
    "chip-lead",
    "chip-bass",
    "chip-arp",
    "lead",
    "bass",
    "sub",
    "acid",
    "pluck",
    "pad",
    "strings",
    "brass",
    "supersaw",
];

/// The keys of each preset, in the order of [`INSTRUMENT_PRESETS`].
const KEYS: [&str; 12] = [
    // The width opens from a thin 12.5 % to a square, then a late vibrato.
    "wave=pulse duty=12.5,25,50 duty-step=45 adsr=2,90,70,60 vibrato=16,170,260 volume=5",
    // One frame an octave up gives the triangle an attack it lacks.
    "wave=triangle macro-arpeggio=12,0 adsr=1,0,100,25 volume=8",
    // A chord through one channel, one note every two 60 Hz frames.
    "wave=pulse duty=25 arpeggio=0,4,7,12 arpeggio-step=33 adsr=1,260,35,60 volume=8",
    // Two saws against a square, mono, sliding between held notes.
    "wave=saw osc2=pulse osc2-detune=7 osc2-level=60 unison=2 detune=8 spread=20 voices=1 glide=45 legato=on adsr=5,250,75,180 filter=lowpass cutoff=1800 resonance=110 keytrack=50 filter-env=1800 filter-adsr=5,400,40,200 vibrato=10,185,350 volume=10",
    // A saw over a square sub, closed by a fast filter envelope.
    "wave=saw sub=1 sub-level=45 voices=1 adsr=2,180,70,70 filter=lowpass cutoff=480 resonance=130 keytrack=40 filter-env=2900 filter-adsr=0,210,20,70 volume=8",
    // A triangle filtered to the same few harmonics on every key.
    "wave=triangle voices=1 glide=35 legato=on adsr=4,0,100,50 filter=lowpass cutoff=900 resonance=70 keytrack=100 volume=8",
    // A saw through a resonant, driven ladder that snaps shut.
    "wave=saw voices=1 glide=55 legato=on adsr=1,0,100,20 filter=ladder cutoff=320 resonance=700 drive=35 keytrack=30 filter-env=3600 filter-adsr=0,280,0,60 volume=11",
    // A filter that closes faster than the note fades, with an octave on top.
    "wave=saw osc2=pulse osc2-pitch=12 osc2-level=30 unison=2 detune=6 spread=40 adsr=1,420,0,260 filter=lowpass cutoff=500 resonance=120 keytrack=60 filter-env=3700 filter-adsr=0,240,0,220 volume=12",
    // Five slow saws whose filter keeps moving.
    "wave=saw unison=5 detune=14 spread=85 adsr=450,700,80,1300 filter=lowpass cutoff=1300 resonance=80 keytrack=40 filter-env=900 filter-adsr=900,1600,40,1300 lfo-cutoff=120,400 volume=12",
    // Phase-locked octaves through the built-in ensemble.
    "strings=35,80,60 ensemble=75 adsr=160,0,100,650 filter=lowpass cutoff=4500 resonance=70 volume=9",
    // The filter opens a moment after the note, as a lip does.
    "wave=saw unison=3 detune=9 spread=45 adsr=30,250,85,200 filter=lowpass cutoff=450 resonance=85 keytrack=50 filter-env=3100 filter-adsr=75,380,50,200 vibrato=6,190,400 volume=9",
    // Seven saws and their octave, under a filter that is nearly open.
    "wave=saw osc2=saw osc2-pitch=12 osc2-level=25 unison=7 detune=22 spread=90 adsr=3,300,85,320 filter=lowpass cutoff=9000 resonance=70 volume=13",
];

/// The `key=value` text of preset `name`.
pub(super) fn keys(name: &str) -> Option<&'static str> {
    let index = INSTRUMENT_PRESETS.iter().position(|n| *n == name)?;
    Some(KEYS[index])
}

impl Instrument {
    /// A built-in starting instrument by one of the [`INSTRUMENT_PRESETS`] names.
    ///
    /// ```
    /// use audiobox::synth::{Envelope, Instrument};
    /// let mut pad = Instrument::preset("pad").unwrap();
    /// pad.envelope.attack_ms = 80;
    /// assert!(Instrument::preset("piano").is_none());
    /// ```
    pub fn preset(name: &str) -> Option<Instrument> {
        let text = keys(name)?;
        let parsed = super::parse::parse_instrument_keys(text);
        Some(parsed.expect("built-in presets parse"))
    }
}

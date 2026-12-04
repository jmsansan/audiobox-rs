//! Hard sync, second-oscillator pitch modulation and the ladder filter (#127).
#![cfg(feature = "synth")]
use audiobox::synth::*;
use audiobox::{Audio, ErrorCode};
use std::f64::consts::TAU;

const RATE: u32 = 48_000;

fn render_at(text: &str, rate: u32) -> Audio {
    Score::parse(text).unwrap().render_stereo(rate).unwrap()
}
fn render(text: &str) -> Audio {
    render_at(text, RATE)
}
/// A held A4 (440 Hz) for one second on `instrument` (its key list).
fn held(instrument: &str) -> String {
    format!("tempo 60\ninstrument p {instrument} adsr=0,0,100,0\nchannel a=@p o4 a1")
}
fn left(audio: &Audio) -> Vec<f32> {
    audio.channel_data(0).unwrap().to_vec()
}
/// Amplitude of `hz` over the middle half of `s`, a whole number of 40 Hz
/// periods long, so the harmonics of 440 Hz integrate cleanly.
fn magnitude(s: &[f32], hz: f64) -> f64 {
    let (start, len) = (s.len() / 4, (s.len() / 2) / 1200 * 1200);
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &x) in s.iter().enumerate().skip(start).take(len) {
        let p = TAU * hz * i as f64 / RATE as f64;
        re += x as f64 * p.cos();
        im += x as f64 * p.sin();
    }
    2.0 * (re * re + im * im).sqrt() / len as f64
}
fn peak(audio: &Audio) -> f32 {
    (0..audio.channels())
        .flat_map(|c| audio.channel_data(c).unwrap().iter())
        .fold(0.0f32, |m, x| m.max(x.abs()))
}
fn finite(audio: &Audio) -> bool {
    (0..audio.channels()).all(|c| audio.channel_data(c).unwrap().iter().all(|x| x.is_finite()))
}
fn hash(audio: &Audio) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for c in 0..audio.channels() {
        for sample in audio.channel_data(c).unwrap() {
            for b in sample.to_bits().to_le_bytes() {
                hash = (hash ^ b as u64).wrapping_mul(0x100000001b3);
            }
        }
    }
    hash
}
/// A fifth above A4.
const FIFTH: f64 = 659.255_113_825_739_8;

#[test]
fn a_synced_oscillator_follows_the_first_ones_period() {
    for wave in ["saw", "pulse", "triangle"] {
        let free = left(&render(&held(&format!(
            "wave=triangle osc2={wave} osc2-pitch=7"
        ))));
        let synced = left(&render(&held(&format!(
            "wave=triangle osc2={wave} osc2-pitch=7 osc2-sync=on"
        ))));
        // Free, the second oscillator sounds at its own pitch; synced, the
        // voice repeats at 440 Hz, so that pitch is gone and its energy moves
        // into harmonics of the note.
        let (free_fifth, synced_fifth) = (magnitude(&free, FIFTH), magnitude(&synced, FIFTH));
        assert!(free_fifth > 0.1, "{wave}: {free_fifth}");
        assert!(synced_fifth < free_fifth / 30.0, "{wave}: {synced_fifth}");
        let harmonics: f64 = (2..=4).map(|n| magnitude(&synced, 440.0 * n as f64)).sum();
        let plain: f64 = (2..=4).map(|n| magnitude(&free, 440.0 * n as f64)).sum();
        assert!(harmonics > plain * 2.0, "{wave}: {harmonics} vs {plain}");
        assert!(synced.iter().all(|x| x.is_finite() && x.abs() <= 1.5));
    }
}

#[test]
fn the_second_oscillator_pitch_envelope_moves_its_pitch() {
    // Sustain at 100% holds the full offset: 700 cents sounds as a fifth.
    let fifth = left(&render(&held("wave=triangle osc2=triangle osc2-pitch=7")));
    let enveloped = left(&render(&held(
        "wave=triangle osc2=triangle osc2-pitch=0 osc2-env=700 osc2-adsr=0,0,100,0",
    )));
    let (want, got) = (magnitude(&fifth, FIFTH), magnitude(&enveloped, FIFTH));
    assert!((got - want).abs() < want * 0.03, "{got} vs {want}");
    // A decay to 0% returns it to the unison within 100 ms.
    let decayed = left(&render(&held(
        "wave=triangle osc2=triangle osc2-pitch=0 osc2-env=700 osc2-adsr=0,100,0,0",
    )));
    assert!(magnitude(&decayed, FIFTH) < want / 100.0);
    // Negative offsets go down.
    let down = left(&render(&held(
        "wave=triangle osc2=triangle osc2-pitch=7 osc2-env=-700 osc2-adsr=0,0,100,0",
    )));
    assert!(magnitude(&down, FIFTH) < want / 100.0);
    assert!(magnitude(&down, 440.0) > magnitude(&fifth, 440.0) * 1.3);
    // An LFO on the second oscillator alone spreads its pitch.
    let vibrato = left(&render(&held(
        "wave=triangle osc2=triangle osc2-pitch=7 lfo-osc2=6000,200",
    )));
    assert!(magnitude(&vibrato, FIFTH) < want * 0.8);
    assert!((magnitude(&vibrato, 440.0) - magnitude(&fifth, 440.0)).abs() < 0.01);
}

fn synth(instrument: Instrument, frames: u64) -> Synth {
    let map = TempoMap::new(
        RATE,
        48,
        &[TempoChange {
            tick: 0,
            bpm: 120.0,
        }],
    )
    .unwrap();
    let score = FrameScore {
        instruments: vec![instrument],
        tracks: vec![vec![FrameNote::new(0, frames, Pitch::new(57).unwrap(), 0)]],
        end_frame: frames,
    };
    Synth::from_frames_stereo(&score, &map, &RenderOptions::default()).unwrap()
}
fn instrument(synthwave: Synthwave) -> Instrument {
    Instrument {
        synthwave: Some(synthwave),
        waveform: Waveform::Sawtooth,
        envelope: Envelope {
            attack_ms: 0,
            decay_ms: 0,
            sustain: 100,
            release_ms: 0,
        },
        ..Default::default()
    }
}
fn fill(mut synth: Synth, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * 2];
    for chunk in out.chunks_mut(256) {
        synth.fill(chunk);
    }
    out
}

#[test]
fn controls_move_the_second_oscillator_pitch() {
    let target = ControlTarget::Instrument {
        track: 0,
        instrument: 0,
    };
    let osc2 = SecondOscillator {
        waveform: Waveform::Pulse(Duty::Quarter),
        semitones: 7,
        sync: true,
        ..Default::default()
    };
    let full = Synthwave {
        osc2: Some(SecondOscillator {
            lfo: Some(Lfo {
                rate: LfoRate::MilliHertz(5000),
                depth: 50,
            }),
            ..osc2
        }),
        ..Default::default()
    };
    // Zero offset and depth render the patch without the LFO exactly.
    let mut controlled = synth(instrument(full), 9600);
    controlled
        .prepare_controls(
            &[
                ControlEvent::new(0, target, ControlParameter::Osc2PitchCents, 0.0),
                ControlEvent::new(0, target, ControlParameter::Osc2LfoDepth, 0.0),
            ],
            8,
        )
        .unwrap();
    let plain = Synthwave {
        osc2: Some(osc2),
        ..Default::default()
    };
    let expected = fill(synth(instrument(plain), 9600), 9600);
    assert_eq!(fill(controlled, 9600), expected);
    // An offset changes the sound.
    let mut moved = synth(instrument(plain), 9600);
    moved
        .prepare_controls(
            &[ControlEvent::new(
                0,
                target,
                ControlParameter::Osc2PitchCents,
                -350.0,
            )],
            8,
        )
        .unwrap();
    assert_ne!(fill(moved, 9600), expected);
    // Base values.
    let mut source = synth(instrument(full), 100);
    source.prepare_controls(&[], 8).unwrap();
    assert_eq!(
        source
            .control_value(target, ControlParameter::Osc2PitchCents)
            .unwrap(),
        0.0
    );
    assert_eq!(
        source
            .control_value(target, ControlParameter::Osc2LfoDepth)
            .unwrap(),
        50.0
    );
    // Refused without the part, or out of range.
    let mut bare = synth(instrument(Synthwave::default()), 100);
    bare.prepare_controls(&[], 8).unwrap();
    let mut no_lfo = synth(instrument(plain), 100);
    no_lfo.prepare_controls(&[], 8).unwrap();
    for (lacks_lfo, parameter, value) in [
        (false, ControlParameter::Osc2PitchCents, 100.0),
        (false, ControlParameter::Osc2LfoDepth, 10.0),
        (true, ControlParameter::Osc2LfoDepth, 10.0),
    ] {
        let source = if lacks_lfo { &mut no_lfo } else { &mut bare };
        assert!(
            source
                .schedule_control(ControlEvent::new(0, target, parameter, value))
                .is_err(),
            "{parameter:?}"
        );
    }
    for (parameter, value) in [
        (ControlParameter::Osc2PitchCents, 4801.0),
        (ControlParameter::Osc2PitchCents, -4801.0),
        (ControlParameter::Osc2LfoDepth, 2401.0),
        (ControlParameter::Osc2LfoDepth, -1.0),
    ] {
        let error = source
            .schedule_control(ControlEvent::new(0, target, parameter, value))
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{parameter:?}");
    }
    for name in ["osc2-pitch-cents", "osc2-lfo-depth"] {
        assert!(name.parse::<ControlParameter>().is_ok(), "{name}");
    }
}

#[test]
fn the_ladder_filters_at_24_db_per_octave_with_resonance() {
    let dry = left(&render(&held("wave=saw")));
    let ladder = left(&render(&held(
        "wave=saw filter=ladder cutoff=440 resonance=50",
    )));
    let svf = left(&render(&held(
        "wave=saw filter=lowpass cutoff=440 resonance=50",
    )));
    let gain = |s: &[f32], n: f64| magnitude(s, 440.0 * n) / magnitude(&dry, 440.0 * n);
    // Four one-pole stages without feedback: -12 dB at the cutoff (a little
    // saturation at full level).
    let at_cutoff = gain(&ladder, 1.0);
    assert!((0.2..0.3).contains(&at_cutoff), "{at_cutoff}");
    // Three octaves up, the ladder is far below the two-pole filter.
    let (ladder8, svf8) = (gain(&ladder, 8.0), gain(&svf, 8.0));
    assert!(ladder8 < 1e-3, "{ladder8}");
    assert!(ladder8 < svf8 / 10.0, "{ladder8} vs {svf8}");
    // Resonance raises the cutoff; the compensated passband keeps the bass.
    let flat = left(&render(&held(
        "wave=saw filter=ladder cutoff=1320 resonance=50",
    )));
    let peaked = left(&render(&held(
        "wave=saw filter=ladder cutoff=1320 resonance=850",
    )));
    assert!(magnitude(&peaked, 1320.0) > magnitude(&flat, 1320.0) * 2.0);
    let bass = magnitude(&peaked, 440.0) / magnitude(&flat, 440.0);
    assert!((0.7..1.3).contains(&bass), "{bass}");
    // Drive saturates: the same patch with drive is compressed, not louder
    // than its input gain.
    let plain = render(&held("wave=saw filter=ladder cutoff=2000 resonance=300"));
    let driven = render(&held(
        "wave=saw filter=ladder cutoff=2000 resonance=300 drive=100",
    ));
    assert!(
        peak(&driven) < peak(&plain),
        "{} vs {}",
        peak(&driven),
        peak(&plain)
    );
    assert_ne!(hash(&driven), hash(&plain));
}

#[test]
fn extreme_settings_stay_finite_and_bounded() {
    let text = "tempo 150
instrument x wave=saw unison=3 detune=30 osc2=pulse osc2-pitch=24 osc2-sync=on osc2-env=4800 osc2-adsr=0,400,0,200 lfo-osc2=20000,2400 filter=ladder cutoff=20 resonance=1000 drive=100 filter-env=9600 filter-adsr=0,250,0,100 adsr=0,0,100,50
instrument y wave=pulse osc2=saw osc2-pitch=-24 osc2-sync=on osc2-env=-4800 osc2-adsr=200,0,100,0 filter=ladder cutoff=20000 resonance=1000 drive=100
channel a=@x l8 o1 c > c > c > c > c > c > c
channel b=@y l4 o7 c o1 c o5 c o3 c";
    for rate in [8_000, 48_000, 96_000] {
        let audio = render_at(text, rate);
        assert!(finite(&audio), "{rate}");
        assert!(peak(&audio) < 4.0, "{rate}: {}", peak(&audio));
    }
}

#[test]
fn invalid_keys_have_stable_errors() {
    for (keys, code) in [
        ("wave=saw filter=moog", ErrorCode::Syntax),
        (
            "wave=saw filter=ladder drive=101",
            ErrorCode::InvalidArgument,
        ),
        (
            "wave=saw filter=lowpass drive=10",
            ErrorCode::InvalidArgument,
        ),
        ("wave=saw drive=10", ErrorCode::InvalidArgument),
        ("wave=saw osc2=saw osc2-sync=maybe", ErrorCode::Syntax),
        ("wave=saw osc2-sync=on", ErrorCode::InvalidArgument),
        (
            "wave=saw osc2=saw osc2-env=4801",
            ErrorCode::InvalidArgument,
        ),
        ("wave=saw osc2=saw osc2-adsr=1,2,3", ErrorCode::Syntax),
        (
            "wave=saw osc2=saw osc2-adsr=0,0,101,0",
            ErrorCode::InvalidArgument,
        ),
        (
            "wave=saw osc2=saw lfo-osc2=1000,2401",
            ErrorCode::InvalidArgument,
        ),
        ("wave=saw lfo-osc2=1000,100", ErrorCode::InvalidArgument),
    ] {
        let error = Score::parse(&held(keys)).unwrap_err();
        assert_eq!(error.code, code, "{keys}: {error:?}");
    }
    let typed = Synthwave {
        osc2: Some(SecondOscillator {
            envelope_cents: 4801,
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(
        typed.validate().unwrap_err().code,
        ErrorCode::InvalidArgument
    );
}

#[test]
fn a_full_patch_has_a_cross_platform_pinned_hash() {
    let text = "tempo 120
instrument lead wave=saw unison=2 detune=8 spread=50 voices=3 osc2=saw osc2-pitch=12 osc2-sync=on osc2-env=1900 osc2-adsr=0,300,10,200 lfo-osc2=4000,30 filter=ladder cutoff=1800 resonance=650 drive=40 filter-env=2400 filter-adsr=0,200,30,150 adsr=5,120,70,150
instrument bass wave=pulse voices=1 osc2=pulse osc2-pitch=7 osc2-sync=on pw=30 filter=ladder cutoff=500 resonance=850 drive=80
channel lead=@lead l8 o4 {a >c e} {g b >d} r e d c
channel bass=@bass l4 o2 a g f e";
    let audio = render(text);
    assert_eq!(hash(&audio), hash(&render(text)));
    assert!(finite(&audio));
    assert_eq!(hash(&audio), PINNED);
}
const PINNED: u64 = 12126186032464584714;

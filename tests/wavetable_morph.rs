//! Morphing wavetables (#133).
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
    held_at(instrument, "o4 a1")
}
fn held_at(instrument: &str, notes: &str) -> String {
    format!("tempo 60\ninstrument p {instrument} adsr=0,0,100,0\nchannel a=@p {notes}")
}
fn left(audio: &Audio) -> Vec<f32> {
    audio.channel_data(0).unwrap().to_vec()
}
/// Amplitude of `hz` over `len` samples of `s` from `start`.
fn magnitude_in(s: &[f32], hz: f64, rate: u32, start: usize, len: usize) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &x) in s.iter().enumerate().skip(start).take(len) {
        let p = TAU * hz * i as f64 / rate as f64;
        re += x as f64 * p.cos();
        im += x as f64 * p.sin();
    }
    2.0 * (re * re + im * im).sqrt() / len as f64
}
/// Amplitude of `hz` over the middle half of `s`, a whole number of 40 Hz
/// periods long, so the harmonics of 440 Hz integrate cleanly.
fn magnitude(s: &[f32], hz: f64) -> f64 {
    magnitude_in(s, hz, RATE, s.len() / 4, (s.len() / 2) / 1200 * 1200)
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
/// The largest step between neighbouring samples.
fn largest_step(s: &[f32]) -> f32 {
    s.windows(2).fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()))
}
/// Harmonics 2..=5 of 440 Hz relative to the fundamental.
fn overtones(s: &[f32]) -> [f64; 4] {
    let fundamental = magnitude(s, 440.0);
    std::array::from_fn(|i| magnitude(s, 440.0 * (i + 2) as f64) / fundamental)
}

#[test]
fn positions_sound_their_frames() {
    let pi = std::f64::consts::PI;
    // Basic: sine, triangle, saw, square at 0, 1/3, 2/3 and 1 of the way.
    let sine = overtones(&left(&render(&held("table=basic table-pos=0"))));
    assert!(sine.iter().all(|h| *h < 1e-3), "{sine:?}");
    let square = overtones(&left(&render(&held("table=basic table-pos=100"))));
    for (got, want) in square.iter().zip([0.0, 1.0 / 3.0, 0.0, 1.0 / 5.0]) {
        assert!((got - want).abs() < 5e-3, "{square:?}");
    }
    // Two thirds is the saw: every harmonic at 1/m.
    let saw = left(&render(&held("table=basic table-pos=67")));
    let saw = overtones(&saw);
    assert!((saw[0] - 0.5).abs() < 0.05, "{saw:?}");
    // The pulse set narrows: the last frame has strong even harmonics.
    let wide = overtones(&left(&render(&held("table=pulse table-pos=0"))));
    let narrow = overtones(&left(&render(&held("table=pulse table-pos=100"))));
    assert!(wide[0] < 5e-3 && narrow[0] > 0.9, "{wide:?} {narrow:?}");
    // A 5% pulse: harmonic m over the fundamental is sin(m pi w) / (m sin(pi w)).
    let w = 0.05;
    let want = (2.0 * pi * w).sin() / (2.0 * (pi * w).sin());
    assert!((narrow[0] - want).abs() < 0.01, "{} vs {want}", narrow[0]);
}

#[test]
fn custom_frames_crossfade() {
    // A 16-sample sine and a 16-sample square.
    let sine: String = (0..16)
        .map(|i| {
            let v = 128.0 + 127.0 * (TAU * i as f64 / 16.0).sin();
            format!("{:02X}", v.round() as u8)
        })
        .collect();
    let square = "FFFFFFFFFFFFFFFF0101010101010101";
    let table = format!("table={sine}/{square}");
    let first = overtones(&left(&render(&held(&format!("{table} table-pos=0")))));
    let last = overtones(&left(&render(&held(&format!("{table} table-pos=100")))));
    let middle = left(&render(&held(&format!("{table} table-pos=50"))));
    assert!(first[1] < 0.01, "{first:?}");
    assert!(last[1] > 0.25, "{last:?}");
    // Halfway, the third harmonic is half the square's, against a fundamental
    // that is the average of both.
    let full = left(&render(&held(&format!("{table} table-pos=100"))));
    let third = magnitude(&middle, 1320.0) / magnitude(&full, 1320.0);
    assert!((third - 0.5).abs() < 0.02, "{third}");
}

#[test]
fn the_envelope_and_lfo_sweep_smoothly() {
    // A decay from the square to the sine over the note.
    let swept = left(&render(&held(
        "table=basic table-pos=0 table-env=100 table-adsr=0,600,0,0",
    )));
    let window = 4800;
    let third = |at: usize| {
        magnitude_in(&swept, 1320.0, RATE, at, window)
            / magnitude_in(&swept, 440.0, RATE, at, window)
    };
    let (early, late) = (third(0), third(40_000));
    assert!(early > 0.2 && late < 0.01, "{early} {late}");
    // The sweep never steps further between samples than the static square.
    let square = left(&render(&held("table=basic table-pos=100")));
    assert!(largest_step(&swept) <= largest_step(&square) * 1.01);
    // A fast LFO across the whole table stays within the same bound.
    let wobble = left(&render(&held(
        "table=basic table-pos=50 lfo-table=20000,100",
    )));
    assert!(largest_step(&wobble) <= largest_step(&square) * 1.01);
    assert!(magnitude(&wobble, 1320.0) > 0.0);
    // A negative amount sweeps down from the base.
    let down = left(&render(&held(
        "table=basic table-pos=100 table-env=-100 table-adsr=0,0,100,0",
    )));
    let sine = left(&render(&held("table=basic table-pos=0")));
    assert_eq!(hash_samples(&down), hash_samples(&sine));
}
fn hash_samples(s: &[f32]) -> u64 {
    s.iter().fold(0xcbf29ce484222325u64, |h, x| {
        (h ^ x.to_bits() as u64).wrapping_mul(0x100000001b3)
    })
}

#[test]
fn the_envelope_releases_with_the_note() {
    // Held at the square, then released: the position falls to the sine over
    // the table release while the amplitude release keeps the note sounding.
    let text = "tempo 120
instrument p table=basic table-env=100 table-adsr=0,0,100,500 adsr=0,0,100,2000
channel a=@p o4 a2 r2 r1";
    let s = left(&render(text));
    let third = |at: usize| {
        magnitude_in(&s, 1320.0, RATE, at, 2400) / magnitude_in(&s, 440.0, RATE, at, 2400)
    };
    let (held, released) = (third(12_000), third(48_000 + 30_000));
    assert!(held > 0.3 && released < 0.01, "{held} {released}");
    // A legato note keeps the envelope where it is instead of restarting it.
    let legato = "tempo 120
instrument p table=basic voices=1 legato=on glide=1 table-env=100 table-adsr=0,500,0,0 adsr=0,0,100,0
channel a=@p q8 o4 a2 b2";
    let s = left(&render(legato));
    let late =
        magnitude_in(&s, 1481.7, RATE, 50_400, 4800) / magnitude_in(&s, 493.9, RATE, 50_400, 4800);
    assert!(late < 0.01, "{late}");
}

#[test]
fn high_notes_do_not_alias() {
    // A narrow pulse holds harmonics to the top; at A7 and three rates, the
    // energy away from the note's harmonics is the interpolation's images
    // only.
    for rate in [8_000, 48_000, 96_000] {
        for notes in ["o4 a1", "o6 a1", "o7 a1"] {
            let s = left(&render_at(
                &held_at("table=pulse table-pos=100", notes),
                rate,
            ));
            let hz = match notes {
                "o4 a1" => 440.0,
                "o6 a1" => 1760.0,
                _ => 3520.0,
            };
            // Whole 40 Hz periods at every rate.
            let period = rate as usize / 40;
            let (start, len) = (s.len() / 4, (s.len() / 2) / period * period);
            let total: f64 = s[start..start + len]
                .iter()
                .map(|&x| (x as f64).powi(2))
                .sum::<f64>()
                / len as f64;
            let mut harmonic = 0.0;
            let mut m = 1.0;
            while m * hz < rate as f64 / 2.0 {
                harmonic += magnitude_in(&s, m * hz, rate, start, len).powi(2) / 2.0;
                m += 1.0;
            }
            let residual = (total - harmonic).max(0.0) / total;
            assert!(residual < 1e-5, "{rate} {notes}: {residual}");
        }
    }
}

#[test]
fn a_table_can_be_the_sync_master() {
    let fifth = 659.255_113_825_739_8;
    let free = left(&render(&held(
        "table=basic table-pos=33 osc2=saw osc2-pitch=7",
    )));
    let synced = left(&render(&held(
        "table=basic table-pos=33 osc2=saw osc2-pitch=7 osc2-sync=on",
    )));
    assert!(magnitude(&free, fifth) > 0.05);
    assert!(magnitude(&synced, fifth) < magnitude(&free, fifth) / 30.0);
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
fn instrument(morph: Option<MorphTable>) -> Instrument {
    Instrument {
        synthwave: Some(Synthwave::default()),
        morph,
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
fn controls_move_the_position() {
    let target = ControlTarget::Instrument {
        track: 0,
        instrument: 0,
    };
    let at = |position| MorphTable {
        position,
        ..MorphTable::new(TableFrames::Basic)
    };
    let lfo = MorphTable {
        lfo: Some(Lfo {
            rate: LfoRate::MilliHertz(5000),
            depth: 40,
        }),
        ..at(0)
    };
    // The position control replaces the base, and a zero LFO depth removes
    // the LFO.
    let mut controlled = synth(instrument(Some(lfo.clone())), 9600);
    controlled
        .prepare_controls(
            &[
                ControlEvent::new(0, target, ControlParameter::TablePosition, 100.0),
                ControlEvent::new(0, target, ControlParameter::TableLfoDepth, 0.0),
            ],
            8,
        )
        .unwrap();
    let expected = fill(synth(instrument(Some(at(100))), 9600), 9600);
    assert_eq!(fill(controlled, 9600), expected);
    // Base values.
    let mut source = synth(
        instrument(Some(MorphTable {
            position: 30,
            ..lfo
        })),
        100,
    );
    source.prepare_controls(&[], 8).unwrap();
    for (parameter, want) in [
        (ControlParameter::TablePosition, 30.0),
        (ControlParameter::TableLfoDepth, 40.0),
    ] {
        assert_eq!(source.control_value(target, parameter).unwrap(), want);
    }
    // Refused without a table or its LFO, or out of range.
    let mut bare = synth(instrument(None), 100);
    bare.prepare_controls(&[], 8).unwrap();
    let mut no_lfo = synth(instrument(Some(at(0))), 100);
    no_lfo.prepare_controls(&[], 8).unwrap();
    for (lacks_lfo, parameter) in [
        (false, ControlParameter::TablePosition),
        (false, ControlParameter::TableLfoDepth),
        (true, ControlParameter::TableLfoDepth),
    ] {
        let source = if lacks_lfo { &mut no_lfo } else { &mut bare };
        assert!(
            source
                .schedule_control(ControlEvent::new(0, target, parameter, 10.0))
                .is_err(),
            "{parameter:?}"
        );
    }
    for (parameter, value) in [
        (ControlParameter::TablePosition, 100.5),
        (ControlParameter::TablePosition, -1.0),
        (ControlParameter::TableLfoDepth, 101.0),
    ] {
        let error = source
            .schedule_control(ControlEvent::new(0, target, parameter, value))
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{parameter:?}");
    }
    for name in ["table-position", "table-lfo-depth"] {
        assert!(name.parse::<ControlParameter>().is_ok(), "{name}");
    }
}

#[test]
fn extreme_settings_stay_finite_and_bounded() {
    let text = "tempo 150
instrument x table=pulse unison=4 detune=40 table-env=-100 table-pos=100 table-adsr=0,300,0,200 lfo-table=20000,100 osc2=saw osc2-sync=on osc2-pitch=24 filter=ladder cutoff=200 resonance=1000 adsr=0,0,100,50
instrument y table=basic glide=200 voices=1 table-pos=50 lfo-table=beats,1,16,100 pw=10 osc2=pulse
channel a=@x l8 o1 c > c > c > c > c > c > c
channel b=@y l4 o7 c o1 c o8 b o3 c";
    for rate in [8_000, 48_000, 96_000] {
        let audio = render_at(text, rate);
        assert!(finite(&audio), "{rate}");
        assert!(peak(&audio) < 4.0, "{rate}: {}", peak(&audio));
    }
}

#[test]
fn invalid_tables_have_stable_errors() {
    let frames = vec!["8080"; 65].join("/");
    let too_many = format!("table={frames}");
    for (keys, code) in [
        ("table=saws", ErrorCode::Syntax),
        ("table=80F", ErrorCode::Syntax),
        ("table=8080", ErrorCode::InvalidArgument),
        ("table=80808080/808080808080", ErrorCode::InvalidArgument),
        (too_many.as_str(), ErrorCode::InvalidArgument),
        ("table=basic table-pos=101", ErrorCode::InvalidArgument),
        ("table=basic table-env=-101", ErrorCode::InvalidArgument),
        ("table=basic table-adsr=1,2,3", ErrorCode::Syntax),
        (
            "table=basic table-adsr=0,0,101,0",
            ErrorCode::InvalidArgument,
        ),
        ("table=basic lfo-table=1000,101", ErrorCode::InvalidArgument),
        ("table-pos=10", ErrorCode::InvalidArgument),
        ("lfo-table=1000,10", ErrorCode::InvalidArgument),
        ("table=basic wave=saw", ErrorCode::InvalidArgument),
        ("table=basic pw=30", ErrorCode::InvalidArgument),
        ("table=basic wavetable=0F", ErrorCode::InvalidArgument),
        ("table=basic duty=50,25", ErrorCode::InvalidArgument),
        (
            "table=basic osc2=pulse osc2-sync=on lfo-pw=1000,20",
            ErrorCode::InvalidArgument,
        ),
    ] {
        let error = Score::parse(&held(keys)).unwrap_err();
        assert_eq!(error.code, code, "{keys}: {error:?}");
    }
    // A pulse second oscillator takes the width.
    Score::parse(&held("table=basic pw=30 osc2=pulse")).unwrap();
    Score::parse(&held("table=basic osc2=pulse lfo-pw=1000,20")).unwrap();
    Score::parse(&held("table=basic pw=30 osc2=pulse osc2-sync=on")).unwrap();
    // Typed: a table needs synthwave.
    let lone = Instrument {
        morph: Some(MorphTable::default()),
        ..Default::default()
    };
    assert_eq!(
        lone.validate().unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    let odd = MorphTable::new(TableFrames::Custom(vec![vec![0; 5]]));
    assert_eq!(odd.validate().unwrap_err().code, ErrorCode::InvalidArgument);
}

#[test]
fn a_full_patch_has_a_cross_platform_pinned_hash() {
    let text = "tempo 120
instrument pad table=basic unison=3 detune=12 spread=60 voices=3 table-pos=10 table-env=80 table-adsr=300,900,20,400 lfo-table=beats,1,2,15 filter=lowpass cutoff=2400 adsr=40,200,70,300
instrument bass table=pulse voices=1 table-pos=0 table-env=100 table-adsr=0,250,0,100 osc2=saw osc2-pitch=-12 osc2-level=40 filter=ladder cutoff=600 resonance=500
channel pad=@pad l4 o4 {a >c e} {g b >d} {f a >c} {e g# b}
channel bass=@bass l8 o2 a a > a < a g g > g < g";
    let audio = render(text);
    assert_eq!(hash(&audio), hash(&render(text)));
    assert!(finite(&audio));
    assert_eq!(hash(&audio), PINNED);
}
const PINNED: u64 = 13530729701224588477;

#[test]
fn the_documented_examples_parse() {
    let doc = include_str!("../docs/wavetable-morph.md");
    let block = doc
        .split("```text")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .unwrap();
    let mut text = String::from("tempo 120\n");
    for (i, line) in block.lines().filter(|l| !l.trim().is_empty()).enumerate() {
        text.push_str(line.trim());
        text.push('\n');
        let name = line.split_whitespace().nth(1).unwrap();
        text.push_str(&format!("channel c{i}=@{name} o4 c\n"));
    }
    assert!(finite(&render(&text)));
}

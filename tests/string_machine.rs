//! The string-machine voice (#132).
#![cfg(feature = "synth")]
use audiobox::synth::*;
use audiobox::{Audio, ErrorCode};
use std::f64::consts::{PI, TAU};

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
fn channel(audio: &Audio, c: usize) -> Vec<f32> {
    audio.channel_data(c).unwrap().to_vec()
}
/// Amplitude of `hz` over the middle half of `s`, a whole number of 40 Hz
/// periods long.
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

#[test]
fn registers_sound_their_footages_phase_locked() {
    // The 8-foot register alone is a saw at the note: harmonic m at 1/m.
    let viola = channel(&render(&held("strings=0,100,0 ensemble=0")), 0);
    let fundamental = magnitude(&viola, 440.0);
    for m in 2..=6 {
        let ratio = magnitude(&viola, 440.0 * m as f64) / fundamental;
        assert!((ratio - 1.0 / m as f64).abs() < 0.01, "h{m}: {ratio}");
    }
    assert!(magnitude(&viola, 220.0) < fundamental * 1e-3);
    // 16 feet sounds an octave down, 4 feet an octave up.
    let cello = channel(&render(&held("strings=100,0,0 ensemble=0")), 0);
    assert!(magnitude(&cello, 220.0) > 0.5 * fundamental);
    let violin = channel(&render(&held("strings=0,0,100 ensemble=0")), 0);
    assert!(magnitude(&violin, 440.0) < fundamental * 1e-3);
    assert!(magnitude(&violin, 880.0) > 0.5 * fundamental);
    // Divided down from one phase, the 16-foot register's second harmonic
    // adds in phase to the 8-foot fundamental: 1/pi + 2/pi against 2/pi at
    // 220 Hz, each register at half level.
    let both = channel(&render(&held("strings=100,100,0 ensemble=0")), 0);
    let ratio = magnitude(&both, 440.0) / magnitude(&both, 220.0);
    assert!((ratio - 1.5).abs() < 0.01, "{ratio}");
    // Levels mix in proportion, normalized to a total of one.
    let half = channel(&render(&held("strings=0,50,0 ensemble=0")), 0);
    assert!((magnitude(&half, 440.0) / fundamental - 0.5).abs() < 0.005);
    let _ = PI;
}

#[test]
fn the_divider_holds_its_phase_sample_by_sample() {
    // The 16-foot register on A4 is the 8-foot one on A3, from the first
    // sample and across every wrap, also through a legato glide; a divider
    // starting in the other half cycle would differ by half a period.
    for (cello, viola) in [("o4 a1", "o3 a1"), ("q8 l2 o4 a b", "q8 l2 o3 a b")] {
        let render = |keys: &str, notes: &str| {
            let text = format!(
                "tempo 60\ninstrument p {keys} voices=1 legato=on glide=80 ensemble=0 adsr=0,0,100,0\nchannel a=@p {notes}"
            );
            channel(&render(&text), 0)
        };
        let low = render("strings=100,0,0", cello);
        let high = render("strings=0,100,0", viola);
        let largest = low
            .iter()
            .zip(&high)
            .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(largest < 2e-3, "{cello}: {largest}");
    }
}

#[test]
fn registers_at_nyquist_are_silent() {
    // At 8 kHz, A7 is 3520 Hz: its 4-foot register would fold from 7040 Hz.
    let fold = render_at(&held_at("strings=0,0,100 ensemble=0", "o7 a1"), 8_000);
    assert!(peak(&fold) == 0.0, "{}", peak(&fold));
    // A8 at 8 kHz is above Nyquist: nothing sounds, not a wrong pitch.
    let above = render_at(&held_at("strings=100,100,100", "o8 a1"), 8_000);
    assert!(peak(&above) == 0.0, "{}", peak(&above));
    // The 8-foot A7 itself still sounds.
    let viola = render_at(&held_at("strings=0,100,0 ensemble=0", "o7 a1"), 8_000);
    assert!(peak(&viola) > 0.1);
}

#[test]
fn the_filter_shapes_the_registers() {
    let open = channel(&render(&held("strings=0,100,0 ensemble=0")), 0);
    let closed = channel(
        &render(&held(
            "strings=0,100,0 ensemble=0 filter=lowpass cutoff=1000",
        )),
        0,
    );
    let gain = |hz: f64| magnitude(&closed, hz) / magnitude(&open, hz);
    assert!((gain(440.0) - 1.0).abs() < 0.1, "{}", gain(440.0));
    // A 12 dB/octave low-pass: (cutoff / f)^2 well above the cutoff.
    let want = (1000.0f64 / 3520.0).powi(2);
    assert!((gain(3520.0) / want - 1.0).abs() < 0.2, "{}", gain(3520.0));
}

#[test]
fn the_ensemble_animates_without_detuning() {
    let dry = render(&held("strings=0,100,0 ensemble=0"));
    let wet = render(&held("strings=0,100,0 ensemble=100"));
    // Dry is mono; the ensemble spreads the channels apart.
    assert_eq!(channel(&dry, 0), channel(&dry, 1));
    let (l, r) = (channel(&wet, 0), channel(&wet, 1));
    let difference: f64 = l.iter().zip(&r).map(|(a, b)| (a - b).abs() as f64).sum();
    assert!(difference > 100.0, "{difference}");
    // The pitch stays: around the fundamental, the wet energy sits within
    // a few hertz, in sidebands at multiples of three times the rates.
    // Whole-second bins at every hertz are orthogonal.
    let bin = |s: &[f32], hz: f64| {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, &x) in s.iter().enumerate().take(RATE as usize) {
            let p = TAU * hz * i as f64 / RATE as f64;
            re += x as f64 * p.cos();
            im += x as f64 * p.sin();
        }
        re * re + im * im
    };
    let band =
        |s: &[f32], width: i32| -> f64 { (-width..=width).map(|k| bin(s, 440.0 + k as f64)).sum() };
    let (near, wide) = (band(&l, 20), band(&l, 150));
    assert!(near / wide > 0.95, "{near} / {wide}");
    // The carrier itself gives way to the shimmer.
    let dry_left = channel(&dry, 0);
    assert!(bin(&l, 440.0) < 0.5 * bin(&dry_left, 440.0));
    assert!(band(&dry_left, 0) / band(&dry_left, 150) > 0.99);
}

#[cfg(feature = "mixer")]
#[test]
fn the_built_in_ensemble_matches_the_bus_effect() {
    use audiobox::mixer::effects::{Effect, Ensemble};
    use audiobox::mixer::*;
    // For a steady pitch, reading each tap's phase earlier is a delay line's
    // output: the voice's ensemble equals the bus ensemble on the dry voice.
    let keys = "strings=0,100,0 filter=lowpass cutoff=1500";
    let dry = render(&held(&format!("{keys} ensemble=0")));
    let voice = render(&held(&format!("{keys} ensemble=60")));
    let (mut m, mut h) = Mixer::new(MixerConfig {
        sample_rate: RATE,
        channels: 2,
        ..Default::default()
    })
    .unwrap();
    h.set_effects(
        BusId::MASTER,
        &[Effect::Ensemble(Ensemble {
            mix: 0.6,
            ..Default::default()
        })],
    )
    .unwrap();
    h.play(dry, &Play::default()).unwrap();
    let mut bus = vec![0.0f32; 48_000 * 2];
    m.render(&mut bus);
    let (mut error, mut power) = (0.0, 0.0);
    for n in 4800..44_000 {
        for c in 0..2 {
            let want = bus[2 * n + c] as f64;
            let got = voice.channel_data(c).unwrap()[n] as f64;
            error += (got - want).powi(2);
            power += want * want;
        }
    }
    let relative = (error / power).sqrt();
    assert!(relative < 0.03, "{relative}");
}

#[test]
fn extreme_settings_stay_finite_and_bounded() {
    let text = "tempo 150
instrument x strings=100,100,100 ensemble=100 unison=8 detune=50 spread=100 voices=16 osc2=saw osc2-sync=on osc2-pitch=24 adsr=0,0,100,30
instrument y strings=100,0,0 glide=300 voices=1 filter=ladder cutoff=200 resonance=1000
channel a=@x l8 o1 {c e g} o8 {c e g} o4 {c e g b > d}
channel b=@y l4 o8 b o0 c o5 c";
    for rate in [8_000, 48_000, 96_000] {
        let audio = render_at(text, rate);
        assert!(finite(&audio), "{rate}");
        assert!(peak(&audio) < 4.0, "{rate}: {}", peak(&audio));
    }
}

#[test]
fn invalid_strings_have_stable_errors() {
    for (keys, code) in [
        ("strings=101,0,0", ErrorCode::InvalidArgument),
        ("strings=0,0,0", ErrorCode::InvalidArgument),
        ("strings=1,2", ErrorCode::Syntax),
        ("strings=a,b,c", ErrorCode::Syntax),
        ("strings=0,100,0 ensemble=101", ErrorCode::InvalidArgument),
        ("ensemble=50", ErrorCode::InvalidArgument),
        ("strings=0,100,0 wave=saw", ErrorCode::InvalidArgument),
        ("strings=0,100,0 table=basic", ErrorCode::InvalidArgument),
        ("strings=0,100,0 pw=30", ErrorCode::InvalidArgument),
        ("strings=0,100,0 duty=50,25", ErrorCode::InvalidArgument),
        (
            "strings=0,100,0 osc2=pulse osc2-sync=on lfo-pw=1000,20",
            ErrorCode::InvalidArgument,
        ),
        ("strings=0,100,0 wavetable=0F", ErrorCode::InvalidArgument),
    ] {
        let error = Score::parse(&held(keys)).unwrap_err();
        assert_eq!(error.code, code, "{keys}: {error:?}");
    }
    Score::parse(&held("strings=0,100,0 osc2=pulse lfo-pw=1000,20")).unwrap();
    let lone = Instrument {
        strings: Some(StringMachine::default()),
        ..Default::default()
    };
    assert_eq!(
        lone.validate().unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    let silent = StringMachine {
        cello: 0,
        viola: 0,
        violin: 0,
        ensemble: 0,
    };
    assert_eq!(
        silent.validate().unwrap_err().code,
        ErrorCode::InvalidArgument
    );
}

#[test]
fn the_typed_pad_is_slow_and_valid() {
    let pad = Instrument::strings(StringMachine::default());
    pad.validate().unwrap();
    assert_eq!(pad.envelope.attack_ms, 250);
    assert_eq!(pad.envelope.release_ms, 700);
}

#[test]
fn a_full_patch_has_a_cross_platform_pinned_hash() {
    let text = "tempo 96
instrument pad strings=40,100,60 ensemble=70 voices=8 filter=lowpass cutoff=4000 adsr=250,0,100,700
instrument high strings=0,60,100 ensemble=100 voices=4 unison=2 detune=6 spread=40 filter=lowpass cutoff=6000 adsr=400,0,100,900
channel pad=@pad l4 o3 {a > c e} {f a > c}
channel high=@high l2 o5 e";
    let audio = render(text);
    assert_eq!(hash(&audio), hash(&render(text)));
    assert!(finite(&audio));
    assert_eq!(hash(&audio), PINNED);
}
const PINNED: u64 = 13381811628301939379;

#[test]
fn the_documented_examples_parse() {
    let doc = include_str!("../docs/string-machine.md");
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
        text.push_str(&format!("channel c{i}=@{name} l16 o4 c\n"));
    }
    assert!(finite(&render(&text)));
}

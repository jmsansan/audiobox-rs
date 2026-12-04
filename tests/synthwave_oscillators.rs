//! Pulse width, a second oscillator and a sub-oscillator on synthwave voices (#121).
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
    format!("tempo 60\ninstrument p {instrument} adsr=0,0,100,0\nchannel a=@p o4 a1")
}
fn left(audio: &Audio) -> Vec<f32> {
    audio.channel_data(0).unwrap().to_vec()
}
/// Amplitude of `hz` over the middle half of `s`, a whole number of 40 Hz
/// periods long so every partial used here integrates cleanly.
fn magnitude(s: &[f32], hz: f64, rate: u32) -> f64 {
    let (start, len) = (
        s.len() / 4,
        (s.len() / 2) / (rate as usize / 40) * (rate as usize / 40),
    );
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &x) in s.iter().enumerate().skip(start).take(len) {
        let p = TAU * hz * i as f64 / rate as f64;
        re += x as f64 * p.cos();
        im += x as f64 * p.sin();
    }
    2.0 * (re * re + im * im).sqrt() / len as f64
}
fn ratio(s: &[f32], a: f64, b: f64) -> f64 {
    magnitude(s, a, RATE) / magnitude(s, b, RATE)
}
fn close(got: f64, want: f64, tolerance: f64, what: &str) {
    assert!(
        (got - want).abs() <= tolerance * want.abs().max(1e-3),
        "{what}: {got} vs {want}"
    );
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
fn pulse_width_shapes_the_harmonics() {
    // A pulse of width w has harmonic n in proportion to |sin(pi n w)| / n.
    for width in [10u32, 25, 33, 40, 50] {
        let s = left(&render(&held(&format!("wave=pulse pw={width}"))));
        let w = width as f64 / 100.0;
        let law = |n: f64| (PI * n * w).sin().abs() / n;
        for n in [2.0, 3.0, 5.0] {
            let want = law(n) / law(1.0);
            let got = ratio(&s, 440.0 * n, 440.0);
            assert!(
                (got - want).abs() < 0.02,
                "width {width}%, harmonic {n}: {got} vs {want}"
            );
        }
    }
    // The four fixed duties render the same samples as their widths.
    for (duty, width) in [("12.5", 12.5), ("25", 25.0), ("50", 50.0), ("75", 75.0)] {
        if width == 12.5 {
            continue; // pw takes whole percentages
        }
        let fixed = render(&held(&format!("wave=pulse duty={duty} synthwave=on")));
        let set = render(&held(&format!("wave=pulse pw={width}")));
        assert_eq!(hash(&fixed), hash(&set), "duty {duty}");
    }
}

#[test]
fn width_sweeps_stay_finite_bounded_and_free_of_clicks() {
    for rate in [8_000, 48_000, 96_000] {
        for octave in [1, 4, 7] {
            let text = |extra: &str| {
                format!(
                    "tempo 60\ninstrument p wave=pulse {extra} adsr=0,0,100,0\nchannel a=@p o{octave} c1"
                )
            };
            // A slight vibrato makes the plain pulse's edges land at every
            // sub-sample position too, like the moving edges of the sweep.
            let plain = left(&render_at(&text("lfo-pitch=5000,10"), rate));
            let swept = left(&render_at(&text("pw=50 lfo-pw=20000,45"), rate));
            let step = |s: &[f32]| {
                s.windows(2)
                    .map(|w| (w[1] - w[0]).abs())
                    .fold(0.0f32, f32::max)
            };
            assert!(swept.iter().all(|x| x.is_finite()), "{rate} Hz, o{octave}");
            let peak = swept.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            let plain_peak = plain.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!(peak <= plain_peak * 1.25, "{rate} Hz, o{octave}: {peak}");
            // Moving an edge is still one band-limited step per edge.
            assert!(
                step(&swept) <= step(&plain) * 1.25,
                "{rate} Hz, o{octave}: {} vs {}",
                step(&swept),
                step(&plain)
            );
        }
    }
    // Legato glides across four octaves with a fast full-depth sweep: the width
    // state carries across notes and the edges stay smoothed.
    let legato = |extra: &str| {
        left(&render(&format!(
            "tempo 120\ninstrument p wave=pulse voices=1 legato=on glide=150 {extra} adsr=0,0,100,0\nchannel a=@p l4 o1 c > > > c < < < c > > > c"
        )))
    };
    let step = |s: &[f32]| {
        s.windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max)
    };
    let (plain, swept) = (legato("lfo-pitch=5000,10"), legato("pw=30 lfo-pw=20000,45"));
    assert!(swept.iter().all(|x| x.is_finite()));
    assert!(
        step(&swept) <= step(&plain) * 1.1,
        "legato: {} vs {}",
        step(&swept),
        step(&plain)
    );
    // The width stays within 5..95%: a full-depth sweep from 10% never cancels
    // the wave into silence.
    let s = left(&render(&held("wave=pulse pw=10 lfo-pw=2000,45")));
    let quietest = s
        .chunks(RATE as usize / 100)
        .map(|c| c.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / c.len() as f64)
        .fold(f64::MAX, f64::min);
    assert!(quietest > 1e-4, "{quietest}");
}

#[test]
fn the_second_oscillator_sits_at_its_offset_and_level() {
    // Triangle fundamental 8/pi^2, saw fundamental 2/pi; the triangle is
    // measured alone, as the saw's harmonics can fall on it.
    let (triangle, saw) = (8.0 / (PI * PI), 2.0 / PI);
    let alone = magnitude(
        &left(&render(&held("wave=triangle synthwave=on"))),
        440.0,
        RATE,
    );
    for (pitch, detune, level) in [
        (7i32, 0i32, 50u32),
        (-12, 0, 100),
        (5, 30, 25),
        (12, -50, 80),
    ] {
        let s = left(&render(&held(&format!(
            "wave=triangle osc2=saw osc2-pitch={pitch} osc2-detune={detune} osc2-level={level}"
        ))));
        let hz = 440.0 * 2f64.powf((pitch * 100 + detune) as f64 / 1200.0);
        let want = level as f64 / 100.0 * saw / triangle;
        close(
            magnitude(&s, hz, RATE) / alone,
            want,
            0.03,
            &format!("osc2 {pitch} st {detune} ct {level}%"),
        );
    }
    // Level 0 renders exactly the single oscillator.
    let plain = render(&held("wave=saw unison=3 detune=20 spread=50"));
    let silent = render(&held(
        "wave=saw unison=3 detune=20 spread=50 osc2=pulse osc2-level=0",
    ));
    assert_eq!(hash(&plain), hash(&silent));
}

#[test]
fn the_sub_oscillator_sits_one_or_two_octaves_down() {
    let (triangle, square) = (8.0 / (PI * PI), 4.0 / PI);
    for (octaves, level) in [(1u32, 50u32), (2, 100), (1, 20)] {
        let s = left(&render(&held(&format!(
            "wave=triangle sub={octaves} sub-level={level}"
        ))));
        let hz = 440.0 / 2f64.powi(octaves as i32);
        let want = level as f64 / 100.0 * square / triangle;
        close(
            ratio(&s, hz, 440.0),
            want,
            0.03,
            &format!("sub {octaves} {level}%"),
        );
        // A square: no even harmonics of the sub (checked where the triangle,
        // with odd multiples of 440 Hz, has none either).
        let even = if octaves == 1 { 4.0 * hz } else { 2.0 * hz };
        assert!(ratio(&s, even, hz) < 0.02, "sub {octaves}");
    }
    let plain = render(&held("wave=saw"));
    let silent = render(&held("wave=saw sub=1 sub-level=0"));
    assert_eq!(hash(&plain), hash(&silent));
}

#[test]
fn pulse_width_applies_to_a_pulse_second_oscillator() {
    // A triangle first oscillator (odd multiples of 440 Hz only) and a pulse
    // osc2 one octave up at 25% (multiples of 880 Hz): the osc2's second
    // harmonic (1760 Hz) is 0.707 of its fundamental and its fourth (3520 Hz)
    // vanishes.
    let s = left(&render(&held(
        "wave=triangle osc2=pulse osc2-pitch=12 osc2-level=100 pw=25",
    )));
    close(
        ratio(&s, 1760.0, 880.0),
        0.5f64.sqrt(),
        0.03,
        "osc2 second harmonic",
    );
    assert!(ratio(&s, 3520.0, 880.0) < 0.02);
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
fn instrument(synthwave: Synthwave, waveform: Waveform) -> Instrument {
    Instrument {
        synthwave: Some(synthwave),
        waveform,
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
fn controls_move_width_and_levels() {
    let target = ControlTarget::Instrument {
        track: 0,
        instrument: 0,
    };
    let full = Synthwave {
        pulse_width: Some(50),
        pulse_width_lfo: Some(Lfo {
            rate: LfoRate::MilliHertz(3000),
            depth: 30,
        }),
        osc2: Some(SecondOscillator {
            waveform: Waveform::Sawtooth,
            semitones: 7,
            cents: 0,
            level: 60,
            ..Default::default()
        }),
        sub: Some(SubOscillator {
            octaves: 1,
            level: 70,
        }),
        ..Default::default()
    };
    let wave = Waveform::Pulse(Duty::Half);
    // Controls to the values of a plainer patch render that patch exactly.
    let mut controlled = synth(instrument(full, wave), 9600);
    controlled
        .prepare_controls(
            &[
                ControlEvent::new(0, target, ControlParameter::PulseWidth, 25.0),
                ControlEvent::new(0, target, ControlParameter::PulseWidthLfoDepth, 0.0),
                ControlEvent::new(0, target, ControlParameter::Osc2Level, 0.0),
                ControlEvent::new(0, target, ControlParameter::SubLevel, 0.0),
            ],
            8,
        )
        .unwrap();
    let plain = Synthwave {
        pulse_width: Some(25),
        ..Default::default()
    };
    let expected = fill(synth(instrument(plain, wave), 9600), 9600);
    assert_eq!(fill(controlled, 9600), expected);
    // The base values are the configured ones.
    let mut source = synth(instrument(full, wave), 100);
    source.prepare_controls(&[], 8).unwrap();
    for (parameter, value) in [
        (ControlParameter::PulseWidth, 50.0),
        (ControlParameter::PulseWidthLfoDepth, 30.0),
        (ControlParameter::Osc2Level, 60.0),
        (ControlParameter::SubLevel, 70.0),
    ] {
        assert_eq!(source.control_value(target, parameter).unwrap(), value);
    }
    // Controls for parts the patch lacks, or beyond their range, are refused.
    let mut bare = synth(instrument(Synthwave::default(), wave), 100);
    bare.prepare_controls(&[], 8).unwrap();
    for (parameter, value) in [
        (ControlParameter::PulseWidth, 30.0),
        (ControlParameter::PulseWidthLfoDepth, 10.0),
        (ControlParameter::Osc2Level, 10.0),
        (ControlParameter::SubLevel, 10.0),
    ] {
        assert!(
            bare.schedule_control(ControlEvent::new(0, target, parameter, value))
                .is_err(),
            "{parameter:?}"
        );
    }
    let mut full_source = synth(instrument(full, wave), 100);
    full_source.prepare_controls(&[], 8).unwrap();
    for (parameter, value) in [
        (ControlParameter::PulseWidth, 4.0),
        (ControlParameter::PulseWidth, 96.0),
        (ControlParameter::PulseWidthLfoDepth, 46.0),
        (ControlParameter::Osc2Level, 101.0),
        (ControlParameter::SubLevel, -1.0),
    ] {
        let error = full_source
            .schedule_control(ControlEvent::new(0, target, parameter, value))
            .unwrap_err();
        assert_eq!(
            error.code,
            ErrorCode::InvalidArgument,
            "{parameter:?} {value}"
        );
    }
    for name in [
        "pulse-width",
        "pulse-width-lfo-depth",
        "osc2-level",
        "sub-level",
    ] {
        assert!(name.parse::<ControlParameter>().is_ok(), "{name}");
    }
}

#[test]
fn invalid_keys_have_stable_errors() {
    for (keys, code) in [
        ("wave=pulse pw=4", ErrorCode::InvalidArgument),
        ("wave=pulse pw=96", ErrorCode::InvalidArgument),
        ("wave=pulse lfo-pw=1000,46", ErrorCode::InvalidArgument),
        ("wave=saw pw=30", ErrorCode::InvalidArgument),
        ("wave=saw lfo-pw=1000,10", ErrorCode::InvalidArgument),
        ("wave=saw osc2=noise", ErrorCode::Syntax),
        (
            "wave=saw osc2=saw osc2-pitch=25",
            ErrorCode::InvalidArgument,
        ),
        (
            "wave=saw osc2=saw osc2-detune=101",
            ErrorCode::InvalidArgument,
        ),
        (
            "wave=saw osc2=saw osc2-level=101",
            ErrorCode::InvalidArgument,
        ),
        ("wave=saw osc2-level=50", ErrorCode::InvalidArgument),
        ("wave=saw sub=3", ErrorCode::InvalidArgument),
        ("wave=saw sub=1 sub-level=101", ErrorCode::InvalidArgument),
        ("wave=saw sub-level=50", ErrorCode::InvalidArgument),
    ] {
        let error = Score::parse(&held(keys)).unwrap_err();
        assert_eq!(error.code, code, "{keys}: {error:?}");
    }
    // A pulse second oscillator takes the width on a saw voice.
    Score::parse(&held("wave=saw osc2=pulse pw=30 lfo-pw=500,20")).unwrap();
    // Typed settings are validated the same way.
    let typed = Synthwave {
        osc2: Some(SecondOscillator {
            waveform: Waveform::Noise(NoiseMode::Long),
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
instrument lead wave=pulse unison=3 detune=12 spread=60 voices=4 pw=35 lfo-pw=beats,1,1,25 osc2=saw osc2-pitch=-12 osc2-detune=6 osc2-level=70 sub=1 sub-level=40 filter=lowpass cutoff=2400 resonance=140 adsr=5,120,70,150
instrument bass wave=saw voices=1 osc2=pulse osc2-pitch=12 osc2-level=35 pw=20 lfo-pw=700,15 sub=2 sub-level=80
channel lead=@lead l8 o4 {a >c e} {g b >d} r e d c
channel bass=@bass l4 o2 a g f e";
    let audio = render(text);
    // Deterministic: the same bytes on a second render and on every host.
    assert_eq!(hash(&audio), hash(&render(text)));
    assert!(audio.channel_data(0).unwrap().iter().all(|x| x.is_finite()));
    assert_eq!(hash(&audio), PINNED);
}
const PINNED: u64 = 2656586684037728598;

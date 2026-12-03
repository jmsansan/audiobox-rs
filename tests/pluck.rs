//! The plucked-string voice (#134): tuning, decay and brightness controls,
//! determinism and diagnostics.
#![cfg(feature = "synth")]
use audiobox::synth::{Instrument, Length, Pitch, Pluck, RenderOptions, Score, Synth};
use audiobox::{Audio, ErrorCode};

const RATE: u32 = 48_000;
const NAMES: [&str; 12] = [
    "c", "c+", "d", "d+", "e", "f", "f+", "g", "g+", "a", "a+", "b",
];

fn note(midi: u8) -> String {
    format!("o{} {}", midi / 12 - 1, NAMES[midi as usize % 12])
}

fn render(text: &str) -> Audio {
    Score::parse(text).unwrap().render(RATE).unwrap()
}

fn samples(audio: &Audio) -> &[f32] {
    audio.channel_data(0).unwrap()
}

fn rms(s: &[f32]) -> f64 {
    (s.iter().map(|&v| v as f64 * v as f64).sum::<f64>() / s.len() as f64).sqrt()
}

/// Frequency by normalized autocorrelation near the expected period, with
/// parabolic refinement.
fn frequency(s: &[f32], expected: f64) -> f64 {
    let period = RATE as f64 / expected;
    let low = (period * 0.9).floor() as usize;
    let high = (period * 1.1).ceil() as usize + 1;
    let n = s.len() - high - 1;
    let r = |lag: usize| -> f64 {
        let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
        for i in 0..n {
            let (x, y) = (s[i] as f64, s[i + lag] as f64);
            xy += x * y;
            xx += x * x;
            yy += y * y;
        }
        xy / (xx * yy).sqrt()
    };
    let values: Vec<f64> = (low - 1..=high + 1).map(r).collect();
    let best = (1..values.len() - 1)
        .max_by(|&a, &b| values[a].total_cmp(&values[b]))
        .unwrap();
    let (a, b, c) = (values[best - 1], values[best], values[best + 1]);
    let lag = (low - 1 + best) as f64 + 0.5 * (a - c) / (a - 2.0 * b + c);
    RATE as f64 / lag
}

fn cents(hz: f64, midi: u8) -> f64 {
    let target = 440.0 * 2f64.powf((midi as f64 - 69.0) / 12.0);
    1200.0 * (hz / target).log2()
}

#[test]
fn pitch_is_within_a_cent_across_the_range() {
    for midi in (28..=96).step_by(4) {
        let audio = render(&format!(
            "instrument s pluck=on pluck-decay=20000 pluck-tracking=0\nchannel a=@s {}1",
            note(midi)
        ));
        let s = samples(&audio);
        let window = &s[RATE as usize / 10..RATE as usize / 2];
        let hz = 440.0 * 2f64.powf((midi as f64 - 69.0) / 12.0);
        let error = cents(frequency(window, hz), midi);
        assert!(error.abs() < 1.0, "MIDI {midi}: {error:.3} cents");
    }
}

#[test]
fn decay_and_tracking_shape_the_envelope() {
    let ratio = |keys: &str, midi: u8| {
        let audio = render(&format!(
            "instrument s pluck=on {keys}\nchannel a=@s {}1",
            note(midi)
        ));
        let s = samples(&audio);
        let r = RATE as usize;
        rms(&s[r * 9 / 10..r]) / rms(&s[..r / 10])
    };
    let long = ratio("pluck-decay=8000", 45);
    let short = ratio("pluck-decay=500", 45);
    assert!(long > 0.15 && short < 0.01, "{long} {short}");
    // At A2 the requested decay is the fundamental's T60: 2 s gives −30 dB in 1 s,
    // with the faster partials making the broadband fall somewhat steeper.
    let at_reference = ratio("pluck-decay=2000 pluck-tone=100", 45);
    let db = 20.0 * at_reference.log10();
    assert!((-40.0..-24.0).contains(&db), "{db}");
    // Tracking shortens high notes; without it they ring like the reference.
    let tracked = ratio("pluck-decay=4000 pluck-tracking=100", 81);
    let flat = ratio("pluck-decay=4000 pluck-tracking=0", 81);
    assert!(tracked < flat * 0.5, "{tracked} {flat}");
}

/// Mean square of the first difference over the mean square: rises with the
/// share of high frequencies.
fn brightness(s: &[f32]) -> f64 {
    let diff: f64 = s
        .windows(2)
        .map(|w| (w[1] - w[0]) as f64)
        .map(|d| d * d)
        .sum();
    diff / s.iter().map(|&v| v as f64 * v as f64).sum::<f64>()
}

#[test]
fn brightness_tone_and_velocity_change_the_spectrum() {
    let measure = |keys: &str, velocity: &str| {
        let audio = render(&format!(
            "instrument s pluck=on {keys}\nchannel a=@s o3 a2{velocity}"
        ));
        let r = RATE as usize;
        brightness(&samples(&audio)[..r / 20])
    };
    let bright = measure("pluck-brightness=100", "");
    let dark = measure("pluck-brightness=5", "");
    assert!(bright > dark * 4.0, "{bright} {dark}");
    let soft = measure("pluck-brightness=100", "!38");
    assert!(soft < bright * 0.7, "{soft} {bright}");
    let later = |tone: u8| {
        let audio = render(&format!(
            "instrument s pluck=on pluck-tone={tone}\nchannel a=@s o3 a2"
        ));
        let r = RATE as usize;
        brightness(&samples(&audio)[r / 2..r * 6 / 10])
    };
    assert!(later(100) > later(0) * 2.0, "{} {}", later(100), later(0));
}

#[test]
fn pick_position_removes_its_harmonics() {
    // Picking at a quarter of the string suppresses every fourth harmonic.
    let level = |position: u8, harmonic: f64| {
        let audio = render(&format!(
            "instrument s pluck=on pluck-position={position} pluck-brightness=100 pluck-seed=3\nchannel a=@s o2 a2"
        ));
        let s = &samples(&audio)[..RATE as usize / 4];
        let w = 2.0 * std::f64::consts::PI * 110.0 * harmonic / RATE as f64;
        let (re, im) = s.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, &v)| {
            (
                re + v as f64 * (w * i as f64).cos(),
                im + v as f64 * (w * i as f64).sin(),
            )
        });
        (re * re + im * im).sqrt()
    };
    let quarter = level(25, 4.0) / level(25, 3.0);
    let unshaped = level(0, 4.0) / level(0, 3.0);
    assert!(quarter < unshaped * 0.2, "{quarter} {unshaped}");
}

#[test]
fn legato_slides_in_tune_without_a_new_pluck() {
    let audio = render(
        "tempo 60\ninstrument s pluck=on pluck-voices=1 pluck-legato=on pluck-glide=100 pluck-decay=20000\nchannel a=@s o4 d4 e4",
    );
    let s = samples(&audio);
    let r = RATE as usize;
    let end = frequency(&s[r + r / 4..r * 2 - r / 10], 329.63);
    assert!(cents(end, 64).abs() < 1.0, "{end}");
    // No second pluck: the level keeps falling across the note change.
    let before = rms(&s[r - r / 10..r]);
    let after = rms(&s[r + r / 10..r + r / 5]);
    assert!(after < before * 1.05, "{before} {after}");
}

#[test]
fn release_ends_the_note_within_its_tail() {
    let score =
        Score::parse("tempo 120\ninstrument s pluck=on pluck-release=100\nchannel a=@s o3 a4")
            .unwrap();
    let audio = score.render(RATE).unwrap();
    // A quarter note at 120 BPM is 0.5 s; the tail is 1.5 T60s.
    assert_eq!(samples(&audio).len(), RATE as usize / 2 + 7_200);
    let s = samples(&audio);
    let tail = &s[s.len() - 2_400..];
    assert!(rms(tail) < rms(&s[..2_400]) * 1e-3);
}

#[test]
fn renders_are_deterministic_and_chunk_independent() {
    let text = "tempo 140\ninstrument g pluck=on pluck-voices=4 pluck-seed=9\nchannel a=@g l8 o2 {e b >e} {g >d g} r {a >e a}";
    let score = Score::parse(text).unwrap();
    let whole = score.render_stereo(RATE).unwrap();
    let mut synth = Synth::new_stereo(&score, RATE, &RenderOptions::default()).unwrap();
    let mut chunked = Vec::new();
    let mut buffer = [0.0f32; 734];
    loop {
        let n = synth.fill(&mut buffer);
        chunked.extend_from_slice(&buffer[..n * 2]);
        if n == 0 {
            break;
        }
    }
    let interleaved: Vec<f32> = (0..whole.frames())
        .flat_map(|i| {
            [
                whole.channel_data(0).unwrap()[i],
                whole.channel_data(1).unwrap()[i],
            ]
        })
        .collect();
    assert_eq!(chunked, interleaved);
    synth.reset();
    let mut again = vec![0.0f32; interleaved.len()];
    assert_eq!(synth.fill(&mut again) * 2, again.len());
    assert_eq!(again, interleaved);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for v in &interleaved {
        for byte in v.to_bits().to_le_bytes() {
            hash = (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    assert_eq!(hash, 0x2286_164d_d17b_5a49, "{hash:#018x}");
    // Each note mixes its index into the seed: repeated notes are not identical.
    let audio = render("tempo 120\ninstrument s pluck=on\nchannel a=@s l4 o3 a a");
    let s = samples(&audio);
    let half = RATE as usize / 2;
    assert_ne!(&s[..1000], &s[half..half + 1000]);
}

#[test]
fn diagnostics() {
    let code = |text: &str| Score::parse(text).unwrap_err().code;
    assert_eq!(
        code("instrument s pluck-decay=100\nchannel a=@s c"),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code("instrument s pluck=on wave=saw\nchannel a=@s c"),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code("instrument s pluck=on pluck-legato=on\nchannel a=@s c"),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code("instrument s pluck=on pluck-glide=50 pluck-voices=1\nchannel a=@s c"),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code("instrument s pluck=on pluck-decay=5\nchannel a=@s c"),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code("instrument s pluck=on pluck-voices=2\nchannel a=@s {c e g}"),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        code("instrument s pluck=maybe\nchannel a=@s c"),
        ErrorCode::Syntax
    );
    assert_eq!(
        code("instrument s pluck=on pluck-colour=3\nchannel a=@s c"),
        ErrorCode::Syntax
    );
    let typed = Instrument::pluck(Pluck {
        position: 51,
        ..Pluck::default()
    });
    assert_eq!(
        typed.validate().unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    assert!(Instrument::pluck(Pluck::default()).validate().is_ok());
}

#[test]
fn review_regressions() {
    let r = RATE as usize;
    // Lowering the voice limit retires the chord's other voices: they do not keep
    // ringing through the rest that follows.
    let audio = render(
        "instrument a pluck=on pluck-voices=3 pluck-decay=20000\ninstrument b pluck=on pluck-voices=1\nchannel x=@a o3 {c e g}4 @b c4 r1",
    );
    let s = samples(&audio);
    assert!(rms(&s[r * 2..]) < 1e-5, "{}", rms(&s[r * 2..]));
    // A note whose period is below three samples still sounds alone on a track.
    let score = Score::parse("instrument s pluck=on\nchannel a=@s o8 c4").unwrap();
    let high = score.render(8_000).unwrap();
    assert!(rms(high.channel_data(0).unwrap()) > 1e-3);
    // A fast downward slide past the string's history keeps sounding.
    let audio = render(
        "tempo 120\ninstrument s pluck=on pluck-voices=1 pluck-legato=on pluck-glide=10\nchannel a=@s o4 a32 o0 c4",
    );
    let s = samples(&audio);
    let change = r / 16;
    for block in s[change..change + r / 10].chunks(r / 100) {
        assert!(rms(block) > 1e-3, "{}", rms(block));
    }
    // A held, lossless high note does not settle on a DC offset.
    let audio = render(
        "tempo 60\ninstrument s pluck=on pluck-decay=60000 pluck-tone=0\nchannel a=@s o7 c1^1",
    );
    let s = samples(&audio);
    let tail = &s[r * 7 / 4..r * 2];
    let mean = tail.iter().map(|&v| v as f64).sum::<f64>() / tail.len() as f64;
    assert!(mean.abs() < 1e-4, "{mean}");
    // A release shorter than the period fades rather than cuts.
    let audio = render("tempo 120\ninstrument s pluck=on pluck-release=1\nchannel a=@s o0 c4");
    let s = samples(&audio);
    let peak = s.iter().fold(0.0f32, |p, v| p.max(v.abs()));
    let end = s[s.len() - 4..].iter().fold(0.0f32, |p, v| p.max(v.abs()));
    assert!(end < peak * 1e-3, "{end} {peak}");
    // Keys that do not apply to a plucked string are refused even at defaults.
    for key in ["wave=pulse", "adsr=0,0,100,0", "slide=0", "voices=2"] {
        let text = format!("instrument s pluck=on {key}\nchannel a=@s c");
        assert_eq!(
            Score::parse(&text).unwrap_err().code,
            ErrorCode::InvalidArgument,
            "{key}"
        );
    }
}

#[test]
fn second_review_regressions() {
    let r = RATE as usize;
    // A note on a voice whose previous note was released keeps sounding while held.
    let audio = render(
        "tempo 120\ninstrument s pluck=on pluck-voices=1 pluck-decay=20000\nchannel a=@s o3 a8 r8 a1",
    );
    let s = samples(&audio);
    // The second note starts at 0.25 s and is held for 2 s.
    assert!(rms(&s[r * 2..r * 2 + r / 10]) > 1e-3);
    // A fast slide far down keeps moving: no stretch of the output is frozen.
    let audio = render(
        "tempo 240\ninstrument s pluck=on pluck-voices=1 pluck-legato=on pluck-glide=10 pluck-decay=20000\nchannel a=@s o6 a64 o0 c4",
    );
    let s = samples(&audio);
    // The slide starts after 750 frames of a 109-frame string, far short of the
    // 2,935 frames the target period needs.
    let change = 750;
    for block in s[change..change + r / 5].chunks(r / 100) {
        let range = block.iter().fold(f32::MIN, |m, &v| m.max(v))
            - block.iter().fold(f32::MAX, |m, &v| m.min(v));
        assert!(range > 1e-3, "{range}");
    }
    // A release far shorter than the period still fades over its own length, even
    // when the loop gain for it underflows to zero (MIDI 0, a 5,870-frame period).
    let mut score = Score::new(120, 48).unwrap();
    let i = score
        .add_instrument(
            "s",
            Instrument::pluck(Pluck {
                release_ms: 1,
                ..Pluck::default()
            }),
        )
        .unwrap();
    score
        .channel("a")
        .unwrap()
        .instrument(i)
        .unwrap()
        .note(Pitch::new(0).unwrap(), Length::QUARTER)
        .unwrap();
    let audio = score.render(RATE).unwrap();
    let s = samples(&audio);
    let off = r / 2;
    assert!(rms(&s[off..off + 20]) > 1e-4, "{}", rms(&s[off..off + 20]));
    assert!(rms(&s[off + 60..]) < rms(&s[off..off + 20]) * 1e-3);
    // A legato note keeps the string's level whatever its velocity.
    let audio = render(
        "tempo 60\ninstrument s pluck=on pluck-voices=1 pluck-legato=on pluck-decay=20000\nchannel a=@s o3 a4 b4!5",
    );
    let s = samples(&audio);
    let before = rms(&s[r - r / 10..r]);
    let after = rms(&s[r + r / 10..r + r / 5]);
    assert!(after > before * 0.5, "{before} {after}");
}

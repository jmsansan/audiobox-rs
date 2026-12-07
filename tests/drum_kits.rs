//! Drum-machine kits and pieces (#131).
#![cfg(feature = "synth")]
use audiobox::ErrorCode;
use audiobox::synth::*;
use std::f64::consts::TAU;

const RATE: u32 = 48_000;
const KITS: [DrumKit; 4] = [
    DrumKit::Chiptune,
    DrumKit::Electronic,
    DrumKit::Analog,
    DrumKit::Digital,
];
const KINDS: [DrumKind; 14] = [
    DrumKind::Kick,
    DrumKind::Snare,
    DrumKind::ClosedHat,
    DrumKind::OpenHat,
    DrumKind::LowTom,
    DrumKind::Tom,
    DrumKind::HighTom,
    DrumKind::Clap,
    DrumKind::Crash,
    DrumKind::Ride,
    DrumKind::Rimshot,
    DrumKind::Cowbell,
    DrumKind::Clave,
    DrumKind::Shaker,
];

fn hit(drum: Drum) -> Vec<f32> {
    drum.render(RATE, 127)
        .unwrap()
        .channel_data(0)
        .unwrap()
        .to_vec()
}
fn fnv(samples: &[f32]) -> u64 {
    samples
        .iter()
        .flat_map(|s| s.to_bits().to_le_bytes())
        .fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ byte as u64).wrapping_mul(0x100000001b3)
        })
}
/// Amplitude of `hz` over the first `len` samples.
fn magnitude(s: &[f32], hz: f64, len: usize) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &x) in s.iter().enumerate().take(len) {
        let p = TAU * hz * i as f64 / RATE as f64;
        re += x as f64 * p.cos();
        im += x as f64 * p.sin();
    }
    2.0 * (re * re + im * im).sqrt() / len as f64
}
/// The strongest frequency between `low` and `high`, in 5 Hz steps.
fn strongest(s: &[f32], low: f64, high: f64) -> f64 {
    let len = s.len().min(4800);
    let mut best = (0.0, low);
    let mut hz = low;
    while hz <= high {
        let m = magnitude(s, hz, len);
        if m > best.0 {
            best = (m, hz);
        }
        hz += 5.0;
    }
    best.1
}
/// The amplitude-weighted mean frequency of the first `len` samples, from
/// zero crossings of the first difference (a brightness measure).
fn brightness(s: &[f32]) -> f64 {
    let d: Vec<f32> = s.windows(2).map(|w| w[1] - w[0]).collect();
    let crossings = d
        .windows(2)
        .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
        .count();
    crossings as f64 * RATE as f64 / (2.0 * d.len() as f64)
}

#[test]
fn every_kit_and_piece_is_finite_bounded_and_pinned() {
    let mut hashes = Vec::new();
    for kit in KITS {
        let mut kit_hash = 0xcbf29ce484222325u64;
        for kind in KINDS {
            let drum = Drum::new(kind, kit);
            drum.validate().unwrap();
            let s = hit(drum);
            // The invariants of the original presets: the declared length,
            // silence at the start, headroom, a decay and a silent tail.
            let frames = (drum.duration_ms() as usize * RATE as usize + 500) / 1000;
            assert_eq!(s.len(), frames, "{kit:?} {kind:?}");
            assert_eq!(s[0], 0.0, "{kit:?} {kind:?}");
            assert!(
                s.iter().all(|x| x.is_finite() && x.abs() < 1.5),
                "{kit:?} {kind:?}"
            );
            let rms = |s: &[f32]| s.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
            let n = s.len();
            assert!(
                rms(&s[..n / 3]) > 4.0 * rms(&s[n * 2 / 3..]),
                "{kit:?} {kind:?}"
            );
            assert!(s[n - 1].abs() < 0.001, "{kit:?} {kind:?}");
            let peak = s.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!(peak > 0.05, "{kit:?} {kind:?}: {peak}");
            // Deterministic: a second render is identical.
            assert_eq!(s, hit(drum), "{kit:?} {kind:?}");
            kit_hash = (kit_hash ^ fnv(&s)).wrapping_mul(0x100000001b3);
        }
        hashes.push(kit_hash);
    }
    assert_eq!(hashes, PINNED);
}
const PINNED: [u64; 4] = [
    11957701848111540680,
    8850895220539354810,
    17281776902949533532,
    16017449516868673924,
];

#[test]
fn pieces_have_their_designed_pitches() {
    let electronic = |kind| hit(Drum::new(kind, DrumKit::Electronic));
    // Toms step low, middle, high.
    let toms: Vec<f64> = [DrumKind::LowTom, DrumKind::Tom, DrumKind::HighTom]
        .into_iter()
        .map(|kind| {
            let s = electronic(kind);
            strongest(&s[2400..], 40.0, 400.0)
        })
        .collect();
    assert!(toms[0] < toms[1] && toms[1] < toms[2], "{toms:?}");
    // The cowbell's two partials, a fifth apart.
    let cowbell = electronic(DrumKind::Cowbell);
    let a = magnitude(&cowbell, 540.0, 4800);
    let b = magnitude(&cowbell, 540.0 * 1.48, 4800);
    let between = magnitude(&cowbell, 670.0, 4800);
    assert!(a > 5.0 * between && b > 5.0 * between, "{a} {b} {between}");
    // The clave is a high, nearly pure sine.
    let clave = electronic(DrumKind::Clave);
    assert!((strongest(&clave, 1000.0, 5000.0) - 2500.0).abs() <= 10.0);
    // The rimshot is short and higher than the snare.
    let rim = electronic(DrumKind::Rimshot);
    let snare = electronic(DrumKind::Snare);
    assert!(rim.len() < snare.len() / 3);
    assert!(strongest(&rim, 100.0, 2000.0) > strongest(&snare, 100.0, 2000.0));
}

#[test]
fn envelopes_have_their_designed_shapes() {
    let len = |kind, kit| hit(Drum::new(kind, kit)).len();
    // The ride rings longer than the open hat; the analog kick is longer.
    assert!(
        len(DrumKind::Ride, DrumKit::Electronic) > 2 * len(DrumKind::OpenHat, DrumKit::Electronic)
    );
    assert!(len(DrumKind::Kick, DrumKit::Analog) > len(DrumKind::Kick, DrumKit::Electronic));
    // The shaker swells over 12 ms instead of starting at full level.
    let shaker = hit(Drum::new(DrumKind::Shaker, DrumKit::Electronic));
    let rms =
        |s: &[f32]| (s.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / s.len() as f64).sqrt();
    assert!(rms(&shaker[..96]) < 0.5 * rms(&shaker[480..576]));
}

#[test]
fn colour_moves_the_noise_band() {
    let at = |colour| {
        hit(Drum {
            colour,
            ..Drum::new(DrumKind::Shaker, DrumKit::Electronic)
        })
    };
    let (dark, neutral, bright) = (
        brightness(&at(0)),
        brightness(&at(50)),
        brightness(&at(100)),
    );
    assert!(
        dark < neutral && neutral < bright,
        "{dark} {neutral} {bright}"
    );
    // The default colour leaves every existing piece unchanged.
    assert_eq!(
        at(50),
        hit(Drum::new(DrumKind::Shaker, DrumKit::Electronic))
    );
}

#[test]
fn kits_have_their_characters() {
    // The digital kit holds 8-bit values: every sample is a multiple of 1/128,
    // and it holds for runs at 48 kHz.
    let digital = hit(Drum::new(DrumKind::Snare, DrumKit::Digital));
    assert!(digital.iter().all(|x| (x * 128.0).fract() == 0.0));
    let held = digital.windows(2).filter(|w| w[0] == w[1]).count();
    assert!(held > digital.len() / 4, "{held}");
    // The analog kit saturates its tones: the clave gains odd harmonics over a
    // clean sine clave at the same settings.
    let analog = Drum::new(DrumKind::Clave, DrumKit::Analog);
    let clean = hit(Drum {
        kit: DrumKit::Electronic,
        ..analog
    });
    let warm = hit(analog);
    let third = |s: &[f32]| magnitude(s, 7500.0, 1200) / magnitude(s, 2500.0, 1200);
    assert!(
        third(&warm) > 5.0 * third(&clean),
        "{} {}",
        third(&warm),
        third(&clean)
    );
}

#[test]
fn text_keys_select_kits_pieces_and_colour() {
    let text = "tempo 120
instrument r drum=rimshot kit=analog
instrument b drum=cowbell kit=digital
instrument v drum=clave
instrument d drum=ride kit=chiptune
instrument s drum=shaker drum-colour=80
instrument l drum=low-tom kit=analog
instrument h drum=high-tom
channel a = @r c8 @b c8 @v c8 @d c8 @s c8 @l c8 @h c8";
    let audio = Score::parse(text).unwrap().render(RATE).unwrap();
    assert!(audio.channel_data(0).unwrap().iter().all(|x| x.is_finite()));
    for (keys, code) in [
        ("drum=bongo", ErrorCode::Syntax),
        ("drum=kick kit=vintage", ErrorCode::Syntax),
        ("drum=shaker drum-colour=101", ErrorCode::InvalidArgument),
        ("drum-colour=40", ErrorCode::InvalidArgument),
    ] {
        let error = Score::parse(&format!(
            "tempo 120\ninstrument x {keys}\nchannel a = @x c4"
        ))
        .unwrap_err();
        assert_eq!(error.code, code, "{keys}: {error:?}");
    }
    let invalid = Drum {
        colour: 101,
        ..Drum::new(DrumKind::Ride, DrumKit::Analog)
    };
    assert_eq!(
        invalid.validate().unwrap_err().code,
        ErrorCode::InvalidArgument
    );
}

#![cfg(all(feature = "synth", feature = "mixer"))]
//! The FM release gate (#148): a prepared stream through the mixer matches the offline
//! render, extreme settings stay finite and within the documented bound, and seeded
//! random patches never panic.
use audiobox::mixer::{Mixer, MixerConfig, Play};
use audiobox::synth::*;

#[path = "common/fm_patches.rs"]
mod fm_patches;
use fm_patches::generated;

const RATE: u32 = 48_000;

fn options() -> RenderOptions {
    RenderOptions {
        gain: 1.0,
        ..RenderOptions::default()
    }
}
fn score(text: &str) -> Score {
    Score::parse(text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}
/// The first `frames` frames of a mono render, streamed so that long tails cost nothing.
fn excerpt(score: &Score, frames: usize) -> Vec<f32> {
    let mut synth = Synth::new(score, RATE, &options()).unwrap();
    let mut out = vec![0.0f32; frames];
    let written = synth.fill(&mut out);
    out.truncate(written);
    out
}
fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |m, &x| m.max(x.abs()))
}
/// Carriers of a patch: the documented bound for one note is `0.92 * carriers`.
fn carriers(fm: &Fm) -> usize {
    let routing = FmRouting::algorithm(fm.algorithm).unwrap();
    (1..=FM_OPERATORS as u8)
        .filter(|&op| routing.is_carrier(op) && fm.operators[op as usize - 1].is_some())
        .count()
}

/// A six-operator patch with feedback, an LFO, a pitch envelope, unison and a mono
/// bass with glide: the pieces a prepared stream has to carry across blocks.
const SONG: &str = "tempo 132
fm keys algorithm=5 feedback=6 voices=4 unison=2 unison-detune=8 spread=60
  pitch rates=80,80,80,80 levels=55,50,50,50
  lfo wave=triangle speed=40 delay=20 pitch=10 amp=30 sync=off
  op 1 rates=96,45,35,60 levels=99,80,0,0 velocity=4 amp-sensitivity=2 scaling=39,20,30 rate-scaling=3
  op 2 ratio=14 level=62
  op 3 detune=3
  op 4 level=80 rates=95,45,30,55
  op 5 ratio=2
  op 6 fixed=100 level=70
end
fm bass algorithm=2 feedback=5 voices=1 glide=30 legato=on key-sync=off oversample=2
  op 1 ratio=0.5
  op 2 level=75 rates=99,50,40,70 levels=99,60,40,0
end
channel k=@keys l8 {c e g} {c f a} {d f a}4 {e g b}4 {c e g}2
channel b=@bass o2 l8 c e g c e g >c4< c2";

#[test]
fn a_prepared_stream_through_the_mixer_matches_the_offline_render() {
    let score = score(SONG);
    let offline = score.render_stereo_with(RATE, &options()).unwrap();
    let frames = offline.frames();
    let expected: Vec<f32> = (0..frames)
        .flat_map(|i| [0, 1].map(|c| offline.channel_data(c).unwrap()[i]))
        .collect();
    assert!(peak(&expected) > 0.1);
    for block in [1usize, 64, 511, 4096] {
        let (mut mixer, mut handle) = Mixer::new(MixerConfig {
            sample_rate: RATE,
            channels: 2,
            max_voices: 4,
            queue: 16,
            ..Default::default()
        })
        .unwrap();
        let synth = Synth::new_stereo(&score, RATE, &options()).unwrap();
        handle.at(0).play(synth, &Play::default()).unwrap();
        let mut out = vec![0.0f32; expected.len() + 2 * 64];
        for chunk in out.chunks_mut(block * 2) {
            mixer.render(chunk);
        }
        for (i, (&got, &want)) in out.iter().zip(&expected).enumerate() {
            assert_eq!(got, want, "block {block}, sample {i}");
        }
        assert!(
            out[expected.len()..].iter().all(|&s| s == 0.0),
            "block {block}"
        );
    }
}

/// Worst-case gain of the half-band filter of `oversample=2`: the sum of its taps'
/// magnitudes, as `docs/fm-voice.md` gives it.
const OVERSAMPLED_GAIN: f32 = 1.61;

/// Every algorithm with every operator at full level and scaled up, the most feedback,
/// the most velocity sensitivity, the fastest and slowest envelopes, the fastest and
/// deepest LFO, on the lowest and highest notes. Algorithms alternate between
/// sixteen voices of two unison copies and four voices of eight (the most of each),
/// and between `oversample=1` and `2`, so every combination is met.
#[test]
fn extreme_settings_stay_finite_and_within_the_documented_bound() {
    let lfo = "lfo wave=square speed=99 delay=0 pitch=99 amp=99 sync=on pitch-sensitivity=7";
    for algorithm in 1..=32u32 {
        let oversample = algorithm % 2 + 1;
        let (voices, unison, wide) = if algorithm / 2 % 2 == 0 {
            (16, 2, true)
        } else {
            (4, 8, false)
        };
        // Low notes with the highest ratio, high notes with ratio 1 so that the
        // operators stay below the limit where they are silenced; then the slowest
        // envelopes, which cannot attack in the excerpt.
        let (low, high) = if wide {
            (
                "o0 {c d e f g a b >c d e f g<}4!127 r8",
                "o8 {c d e f g a b >c d e f g<}4!127 r8",
            )
        } else {
            ("o0 {c e g b}4!127 r8", "o8 {c e g b}4!127 r8")
        };
        let count = if wide { 12.0 } else { 4.0 };
        for (ratio, rates, notes, count, loud) in [
            ("31,99", "99,99,99,99", low, count, true),
            ("1", "99,99,99,99", high, count, true),
            ("1", "0,0,0,0", "o4 {c e g}4!127", 3.0, false),
        ] {
            let ops: String = (1..=6)
                .map(|op| {
                    format!(
                        "  op {op} ratio={ratio} level=99 velocity=7 amp-sensitivity=3 rates={rates} levels=99,99,99,99 rate-scaling=7 scaling=0,99,99 curves=+lin,+lin\n"
                    )
                })
                .collect();
            let patch = format!(
                "fm x algorithm={algorithm} feedback=7 voices={voices} unison={unison} unison-detune=100 spread=100 oversample={oversample}\n  {lfo}\n  pitch rates=99,99,99,99 levels=99,0,99,0\n{ops}end\n"
            );
            let text = format!("tempo 240\n{patch}channel a=@x {notes}");
            let samples = excerpt(&score(&text), RATE as usize / 4);
            assert!(samples.iter().all(|x| x.is_finite()), "{text}");
            let fm = FmPatch::parse(&patch).unwrap().voice;
            let filter = if oversample == 2 {
                OVERSAMPLED_GAIN
            } else {
                1.0
            };
            let bound = 0.92 * carriers(&fm) as f32 * count * filter;
            let peak = peak(&samples);
            assert!(peak <= bound, "{peak} > {bound}\n{text}");
            if loud {
                assert!(peak > 0.3, "only {peak}\n{text}");
            }
        }
    }
}

/// Seeded patches that visit both ends of every field, three overlapping notes each.
#[test]
fn random_patches_never_panic_and_stay_within_the_bound() {
    let mut loud = 0;
    for seed in 0..120 {
        let patch = generated(seed);
        let name = patch.name.clone();
        let text = format!("tempo 200\n{patch}channel a=@{name} o4 l8 c!127 e!100 g!60 r");
        let score = score(&text);
        let samples = excerpt(&score, RATE as usize / 2);
        assert!(samples.iter().all(|x| x.is_finite()), "seed {seed}");
        let filter = if patch.voice.oversample == 2 {
            OVERSAMPLED_GAIN
        } else {
            1.0
        };
        let bound = 0.92 * carriers(&patch.voice) as f32 * 3.0 * filter;
        assert!(
            peak(&samples) <= bound,
            "seed {seed}: {} > {bound}",
            peak(&samples)
        );
        loud += usize::from(peak(&samples) > 0.01);
    }
    // Many draws attack slowly or sit above Nyquist, but enough make sound in the
    // excerpt that the test does not pass on silence (40 of 120 when written).
    assert!(loud >= 30, "{loud} of 120 were audible");
}

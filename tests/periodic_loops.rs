//! Periodic loop laps (#136): with `RenderOptions::periodic_loops`, every repeat of
//! the loop section renders the same samples, so a lap exported as a game loop
//! wraps exactly as the song continues.
#![cfg(feature = "synth")]

use audiobox::synth::{RenderOptions, Score, Synth};

const RATE: u32 = 8000;
/// 120 BPM at 8 kHz: 4000 frames per beat.
const BEAT: usize = 4000;

/// One bar of intro, then a two-bar loop whose length holds a whole number of
/// cycles of none of the free-running sources below.
fn score(instrument: &str, loop_point: bool) -> Score {
    let mark = if loop_point { "L " } else { "" };
    Score::parse(&format!(
        "tempo 120\n{instrument}\nchannel a=@x q6 o3 c4 e4 g4 a4 {mark}c4 d4 e4 f4 g4 a4 b4 >c4"
    ))
    .unwrap()
}

/// A legacy, synthwave or FM source whose phase runs free across notes.
const SOURCES: [&str; 8] = [
    "instrument x wave=pulse adsr=2,1,90,60",
    "instrument x wave=triangle adsr=2,1,90,60",
    "instrument x wave=saw adsr=2,1,90,60",
    "instrument x wave=noise adsr=2,1,90,60",
    // A three-beat LFO does not divide the eight-beat loop.
    "instrument x wave=saw voices=2 adsr=2,1,90,60 lfo-pitch=beats,3,1,80",
    "instrument x wave=saw voices=1 adsr=2,1,90,60 lfo-amplitude=700,60 lfo-pan=1300,80",
    "fm x key-sync=off\nlfo wave=sine speed=30 pitch=40 pitch-sensitivity=5 sync=off\nop 1\nend",
    "fm x key-sync=off\nlfo wave=sample-hold speed=40 pitch=40 pitch-sensitivity=5 sync=off\nop 1\nend",
];

fn options(periodic_loops: bool, loops: Option<u32>) -> RenderOptions {
    RenderOptions {
        loops,
        periodic_loops,
        ..RenderOptions::default()
    }
}

/// Interleaved stereo frames: the first pass, then three repeats.
fn render(score: &Score, periodic: bool) -> Vec<f32> {
    let audio = score
        .render_stereo_with(RATE, &options(periodic, Some(3)))
        .unwrap();
    let (l, r) = (
        audio.channel_data(0).unwrap(),
        audio.channel_data(1).unwrap(),
    );
    l.iter().zip(r).flat_map(|(&l, &r)| [l, r]).collect()
}

/// The frames of repeat `n` (1-based) of a loop of `body` frames after `intro`.
fn lap(frames: &[f32], intro: usize, body: usize, n: usize) -> &[f32] {
    let start = intro + n * body;
    &frames[2 * start..2 * (start + body)]
}

fn largest_difference(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max)
}

#[test]
fn every_repeat_of_the_loop_renders_the_same_samples() {
    let (intro, body) = (4 * BEAT, 8 * BEAT);
    for source in SOURCES {
        let score = score(source, true);
        let free = render(&score, false);
        let periodic = render(&score, true);
        assert_eq!(periodic.len(), free.len(), "{source}");
        let drift = largest_difference(lap(&free, intro, body, 1), lap(&free, intro, body, 2));
        assert!(
            drift > 1e-3,
            "{source}: runs free without the option ({drift})"
        );
        let first = lap(&periodic, intro, body, 1);
        assert!(first.iter().any(|&s| s.abs() > 0.01), "{source}: audible");
        for n in [2, 3] {
            assert_eq!(
                first,
                lap(&periodic, intro, body, n),
                "{source}: repeat {n}"
            );
        }
        assert_eq!(
            periodic[..2 * (intro + body)],
            free[..2 * (intro + body)],
            "{source}: the first pass is unchanged"
        );
    }
}

#[test]
fn a_song_without_a_loop_point_repeats_its_first_pass() {
    let body = 12 * BEAT;
    for source in SOURCES {
        let periodic = render(&score(source, false), true);
        // The first pass starts from silence; every repeat starts after the tail of
        // the one before, so the repeats equal each other.
        let first = lap(&periodic, 0, body, 1);
        for n in [2, 3] {
            assert_eq!(first, lap(&periodic, 0, body, n), "{source}: repeat {n}");
        }
    }
}

#[test]
fn endless_incremental_rendering_is_periodic_in_any_chunking_and_after_reset() {
    let (intro, body) = (4 * BEAT, 8 * BEAT);
    for source in SOURCES {
        let score = score(source, true);
        let offline = render(&score, true);
        let mut synth = Synth::new_stereo(&score, RATE, &options(true, None)).unwrap();
        let mut chunked = vec![0.0; 2 * (intro + 5 * body)];
        for chunk in chunked.chunks_mut(2 * 37) {
            assert_eq!(synth.fill(chunk), chunk.len() / 2);
        }
        // A reset starts the same song again.
        synth.reset();
        let mut again = vec![0.0; chunked.len()];
        for chunk in again.chunks_mut(2 * 480) {
            synth.fill(chunk);
        }
        assert_eq!(again, chunked, "{source}: reset");
        assert_eq!(
            chunked[..2 * (intro + 3 * body)],
            offline[..2 * (intro + 3 * body)],
            "{source}: chunked equals offline"
        );
        for n in 2..5 {
            assert_eq!(
                lap(&chunked, intro, body, 1),
                lap(&chunked, intro, body, n),
                "{source}: endless repeat {n}"
            );
        }
    }
}

#[test]
fn mono_rendering_is_periodic_too() {
    let (intro, body) = (4 * BEAT, 8 * BEAT);
    for source in SOURCES {
        let audio = score(source, true)
            .render_with(RATE, &options(true, Some(2)))
            .unwrap();
        let mono = audio.channel_data(0).unwrap();
        let lap = |n: usize| &mono[intro + n * body..intro + (n + 1) * body];
        assert_eq!(lap(1), lap(2), "{source}");
    }
}

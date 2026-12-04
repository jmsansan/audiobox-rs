//! Periodic loop laps (#136): with `RenderOptions::periodic_loops`, every repeat of
//! the loop section renders the same samples, so a lap exported as a game loop
//! wraps exactly as the song continues.
#![cfg(feature = "synth")]

use audiobox::synth::{RenderOptions, Score, Synth};

const RATE: u32 = 8000;

/// A legacy, synthwave or FM source whose state runs free across notes.
const SOURCES: [&str; 8] = [
    "instrument x wave=pulse adsr=2,1,90,60",
    "instrument x wave=triangle adsr=2,1,90,60",
    "instrument x wave=saw adsr=2,1,90,60",
    "instrument x wave=noise adsr=2,1,90,60",
    // A five-beat LFO divides neither the 8-beat loop nor the 12-beat song.
    "instrument x wave=saw voices=2 adsr=2,1,90,60 lfo-pitch=beats,5,1,80",
    "instrument x wave=saw voices=1 adsr=2,1,90,60 lfo-amplitude=700,60 lfo-pan=1300,80",
    "fm x key-sync=off\nlfo wave=sine speed=30 pitch=40 pitch-sensitivity=5 sync=off\nop 1\nend",
    "fm x key-sync=off\nlfo wave=sample-hold speed=40 pitch=40 pitch-sensitivity=5 sync=off\nop 1\nend",
];

/// State that carries across the loop point rather than running free.
const CARRIES: [&str; 5] = [
    // Each one-sixteenth lap restarts a 1 s attack from the level the last left.
    "tempo 120\ninstrument x wave=pulse adsr=1000,0,100,0\nchannel a=@x q8 c4 L c16",
    // A 1.8 s crash ages through a half-second loop of rests.
    "tempo 120\ninstrument x drum=crash\nchannel a=@x c4 L r4",
    // Plucked, synthwave and FM releases longer than the loop, whose voices are
    // stolen in turn by the note each lap plays.
    "tempo 120\ninstrument x pluck=on pluck-voices=3 pluck-release=5000\nchannel a=@x q4 o2 {c g}4 L e8",
    "tempo 120\ninstrument x wave=saw voices=3 adsr=5,50,70,5000\nchannel a=@x q4 {c e}4 L g8",
    "tempo 120\nfm x voices=3\nop 1 rates=99,50,40,5\nend\nchannel a=@x q4 {c e}4 L g8",
];

/// Every song tested: each source with a one-bar intro and a two-bar loop holding
/// a whole number of none of its cycles, each without a loop point, and the carries.
fn songs() -> Vec<String> {
    let melody = |instrument: &str, mark: &str| {
        format!(
            "tempo 120\n{instrument}\nchannel a=@x q6 o3 c4 e4 g4 a4 {mark}c4 d4 e4 f4 g4 a4 b4 >c4"
        )
    };
    let sources = SOURCES
        .iter()
        .flat_map(|s| [melody(s, "L "), melody(s, "")]);
    sources.chain(CARRIES.map(String::from)).collect()
}

fn options(periodic_loops: bool, loops: Option<u32>) -> RenderOptions {
    RenderOptions {
        loops,
        periodic_loops,
        ..RenderOptions::default()
    }
}

/// The frames before the loop point and the frames of the loop section.
fn bounds(score: &Score) -> (usize, usize) {
    let frames = |ticks: u64| {
        (ticks * RATE as u64 * 60 / (score.tempo() as u64 * score.ticks_per_quarter() as u64))
            as usize
    };
    let intro = frames(score.loop_tick().unwrap_or(0));
    (intro, frames(score.length_ticks()) - intro)
}

/// Interleaved stereo frames: the first pass, three repeats and the final tail.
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

/// The frames of repeat `n` (1-based), for `(intro, body)` from [`bounds`].
fn lap(frames: &[f32], (intro, body): (usize, usize), n: usize) -> &[f32] {
    let start = intro + n * body;
    &frames[2 * start..2 * (start + body)]
}

fn largest_difference(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max)
}

fn hash(samples: &[f32]) -> u64 {
    samples.iter().fold(0xcbf2_9ce4_8422_2325, |h, s| {
        (h ^ s.to_bits() as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// `hash(render(score, false))` for each of [`songs`], computed on `main` before
/// the option existed: the default renders keep their bits, repeats and tails
/// included.
const DEFAULT_HASHES: [u64; 21] = [
    0x06a10be6a6bfc733,
    0x434bc123573f3255,
    0xa566170badcd2d9f,
    0x94815f3ad0cdc447,
    0x9144d8a95b35917b,
    0x3dbc421dbd6a868f,
    0x4bc4ee76acc9996f,
    0x3ba97775a05cdb61,
    0x5fd77044504cf377,
    0x886f69d4ee67b431,
    0xd3a28d55453b6f27,
    0x64ffd44aea0dba99,
    0x652787e37b086235,
    0x62303ba7d2ef81cf,
    0x813bf026e2cc2ba3,
    0xd1c5bd6fe7b26633,
    0x1b27a5137c48c955,
    0x26bed10f000608b3,
    0xbf6bfa0ff39ddb2b,
    0xd7276a732b02a2c5,
    0x760306b4ede47a5f,
];

#[test]
fn every_repeat_of_the_loop_renders_the_same_samples() {
    for song in songs() {
        let score = Score::parse(&song).unwrap();
        let laps = bounds(&score);
        let (free, periodic) = (render(&score, false), render(&score, true));
        let drift = largest_difference(lap(&free, laps, 1), lap(&free, laps, 2));
        assert!(
            drift > 1e-4,
            "{song}: changes from lap to lap without the option ({drift})"
        );
        let first = lap(&periodic, laps, 1);
        assert!(first.iter().any(|&s| s.abs() > 1e-3), "{song}: audible");
        for n in [2, 3] {
            assert_eq!(first, lap(&periodic, laps, n), "{song}: repeat {n}");
        }
        // Up to the second return to the loop point, nothing has been restored.
        let end = 2 * (laps.0 + 2 * laps.1);
        assert_eq!(
            periodic[..end],
            free[..end],
            "{song}: until the second return"
        );
    }
}

#[test]
fn the_default_renders_keep_their_bits() {
    let hashes: Vec<u64> = songs()
        .iter()
        .map(|song| hash(&render(&Score::parse(song).unwrap(), false)))
        .collect();
    assert_eq!(hashes, DEFAULT_HASHES, "{hashes:#x?}");
}

#[test]
fn endless_incremental_rendering_is_periodic_in_any_chunking_and_after_reset() {
    for song in songs() {
        let score = Score::parse(&song).unwrap();
        let laps = bounds(&score);
        let offline = render(&score, true);
        let mut synth = Synth::new_stereo(&score, RATE, &options(true, None)).unwrap();
        let mut chunked = vec![0.0; 2 * (laps.0 + 6 * laps.1)];
        for chunk in chunked.chunks_mut(2 * 37) {
            assert_eq!(synth.fill(chunk), chunk.len() / 2);
        }
        let repeats = 2 * (laps.0 + 4 * laps.1);
        assert_eq!(
            chunked[..repeats],
            offline[..repeats],
            "{song}: chunked equals offline"
        );
        for n in 2..6 {
            assert_eq!(
                lap(&chunked, laps, 1),
                lap(&chunked, laps, n),
                "{song}: endless repeat {n}"
            );
        }
        // A reset starts the same song again.
        synth.reset();
        let mut again = vec![0.0; chunked.len()];
        for chunk in again.chunks_mut(2 * 480) {
            synth.fill(chunk);
        }
        assert_eq!(again, chunked, "{song}: reset");
    }
}

#[test]
fn finite_loops_drain_their_tails_within_the_bound() {
    for song in songs() {
        let score = Score::parse(&song).unwrap();
        for loops in [1, 3] {
            let options = options(true, Some(loops));
            let mut synth = Synth::new_stereo(&score, RATE, &options).unwrap();
            let bound = synth.max_frames().unwrap() as usize;
            let mut out = vec![0.0; 2 * (bound + 100)];
            let mut written = 0;
            for chunk in out.chunks_mut(2 * 37) {
                written += synth.fill(chunk);
                if synth.is_finished() {
                    break;
                }
            }
            assert!(
                synth.is_finished() && written <= bound,
                "{song}: {written} > {bound}"
            );
            let offline = score.render_stereo_with(RATE, &options).unwrap();
            assert_eq!(offline.frames(), written, "{song}");
            let (l, r) = (
                offline.channel_data(0).unwrap(),
                offline.channel_data(1).unwrap(),
            );
            let offline: Vec<f32> = l.iter().zip(r).flat_map(|(&l, &r)| [l, r]).collect();
            assert_eq!(out[..2 * written], offline[..], "{song}: loops {loops}");
            if loops == 1 {
                // A single repeat restores nothing.
                let free = score.render_stereo_with(RATE, &self::options(false, Some(1)));
                assert_eq!(free.unwrap().frames(), written, "{song}");
            }
        }
    }
}

#[test]
fn mono_rendering_is_periodic_too() {
    for song in songs() {
        let score = Score::parse(&song).unwrap();
        let (intro, body) = bounds(&score);
        let audio = score.render_with(RATE, &options(true, Some(3))).unwrap();
        let mono = audio.channel_data(0).unwrap();
        let lap = |n: usize| &mono[intro + n * body..intro + (n + 1) * body];
        assert_eq!(lap(1), lap(2), "{song}");
        assert_eq!(lap(1), lap(3), "{song}");
    }
}

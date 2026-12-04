//! Gate and expander (#123): listening fixtures.
//!
//! `cargo run --release --example gate --features mixer,synth [OUT_DIR]` writes to
//! `target/gate` (or OUT_DIR):
//! - `snare-open.wav`: a drum loop whose snare sends to a long reverb;
//! - `snare-gated.wav`: the same, with the reverb gated by the dry snare: the
//!   1980s gated-reverb snare, a big burst of room cut short;
//! - `pad-open.wav` and `pad-keyed.wav`: a sustained pad, then gated by a
//!   sixteenth-note hi-hat pattern on a detector-only bus, chopping it in rhythm;
//! - `report.csv`: the render cost of 0, 1, 4 and 8 gates on the pad, static and
//!   while every threshold ramps.
use audiobox::mixer::effects::{Effect, Gate, Reverb};
use audiobox::mixer::{
    BusId, BusRouting, BusSend, Fade, Mixer, MixerConfig, MixerHandle, Play, SendPosition,
};
use audiobox::synth::Score;
use audiobox::{Audio, AudioFormat, Result, encode};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

const RATE: u32 = 48_000;
/// About +8 dB, so the quiet electronic kit sits at a comfortable listening level.
const LISTEN_GAIN: f32 = 2.5;

fn score(text: &str) -> Result<Audio> {
    Score::parse(text)?.render(RATE)
}

fn mixer(buses: &[&str]) -> Result<(Mixer, MixerHandle)> {
    Mixer::new(MixerConfig {
        sample_rate: RATE,
        channels: 2,
        limiter: None,
        buses: buses.iter().map(|&b| b.into()).collect(),
        ..Default::default()
    })
}

fn play(handle: &mut MixerHandle, audio: &Audio, bus: &str, gain: f32) -> Result<()> {
    let bus = handle.bus(bus).unwrap();
    handle.play(
        audio.clone(),
        &Play {
            bus,
            gain,
            ..Play::default()
        },
    )?;
    Ok(())
}

fn finish(mut mixer: Mixer, frames: usize, path: PathBuf) -> Result<()> {
    let mut out = vec![0.0f32; frames * 2];
    for block in out.chunks_mut(1024) {
        mixer.render(block);
    }
    let data = (0..2)
        .map(|c| {
            out.iter()
                .skip(c)
                .step_by(2)
                .map(|s| s * LISTEN_GAIN)
                .collect()
        })
        .collect();
    std::fs::write(path, encode(&Audio::new(data, RATE)?, AudioFormat::Wav)?)?;
    Ok(())
}

/// The snare plays dry on its bus and sends to a reverb bus; with `gated`, a gate
/// after the reverb is keyed by the dry snare.
fn drums(snare: &Audio, others: &Audio, gated: bool, path: PathBuf) -> Result<()> {
    let (mixer, mut handle) = mixer(&["snare", "verb", "drums"])?;
    let dry = handle.bus("snare").unwrap();
    let verb = handle.bus("verb").unwrap();
    handle.set_routing(&[BusRouting {
        sends: vec![BusSend {
            destination: verb,
            gain: 1.0,
            position: SendPosition::PostFader,
        }],
        ..BusRouting::new(dry)
    }])?;
    let mut chain = vec![Effect::Reverb(Reverb {
        decay_seconds: 2.5,
        damping: 0.3,
        mix: 1.0,
    })];
    if gated {
        chain.push(Effect::Gate(Gate {
            threshold_db: -30.0,
            hysteresis_db: 6.0,
            range_db: -80.0,
            ratio: 100.0,
            attack_ms: 0.3,
            hold_ms: 180.0,
            release_ms: 25.0,
            sidechain: Some(dry),
        }));
    }
    handle.set_effects(verb, &chain)?;
    play(&mut handle, snare, "snare", 0.9)?;
    play(&mut handle, others, "drums", 0.6)?;
    finish(mixer, snare.frames() + RATE as usize, path)
}

/// The pad, optionally gated by `key` on a bus with no output: the detector hears
/// it, the mix does not.
fn pad(pad: &Audio, key: Option<&Audio>, path: PathBuf) -> Result<()> {
    let (mixer, mut handle) = mixer(&["pad", "key"])?;
    let pad_bus = handle.bus("pad").unwrap();
    let key_bus = handle.bus("key").unwrap();
    if let Some(key) = key {
        handle.set_routing(&[BusRouting {
            output: None,
            ..BusRouting::new(key_bus)
        }])?;
        handle.set_effects(
            pad_bus,
            &[Effect::Gate(Gate {
                threshold_db: -36.0,
                hysteresis_db: 6.0,
                range_db: -30.0,
                ratio: 100.0,
                attack_ms: 1.0,
                hold_ms: 40.0,
                release_ms: 30.0,
                sidechain: Some(key_bus),
            })],
        )?;
        play(&mut handle, key, "key", 1.0)?;
    }
    play(&mut handle, pad, "pad", 0.8)?;
    finish(mixer, pad.frames() + RATE as usize, path)
}

/// Seconds of rendering per second of audio for `gates` self-keyed gates on the
/// master, the best of three runs; with `ramp`, every threshold ramps over 4 s.
fn cost(input: &Audio, gates: usize, ramp: bool) -> Result<f64> {
    let gate = |threshold_db| {
        Effect::Gate(Gate {
            threshold_db,
            ..Gate::default()
        })
    };
    let frames = input.frames().min(4 * RATE as usize);
    let mut best = f64::MAX;
    for _ in 0..3 {
        let (mut mixer, mut handle) = mixer(&[])?;
        handle.set_effects(BusId::MASTER, &vec![gate(-40.0); gates])?;
        if ramp {
            for slot in 0..gates {
                handle.set_effect(BusId::MASTER, slot, gate(-10.0), Fade::linear(4.0))?;
            }
        }
        handle.play(input.clone(), &Play::default())?;
        let mut out = vec![0.0f32; frames * 2];
        let clock = Instant::now();
        for block in out.chunks_mut(1024) {
            mixer.render(block);
        }
        best = best.min(clock.elapsed().as_secs_f64() / (frames as f64 / RATE as f64));
    }
    Ok(best)
}

fn main() -> Result<()> {
    let dir = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("target").join("gate"), PathBuf::from);
    std::fs::create_dir_all(&dir)?;
    let snare = score(
        "tempo 100
instrument snare drum=snare kit=electronic
channel snare=@snare l4 [r c r c]4",
    )?;
    let others = score(
        "tempo 100
instrument kick drum=kick kit=electronic
instrument hat drum=closed-hat kit=electronic
channel kick=@kick l4 [c r c r]4
channel hat=@hat l8 [c c c c c c c c]4",
    )?;
    drums(&snare, &others, false, dir.join("snare-open.wav"))?;
    drums(&snare, &others, true, dir.join("snare-gated.wav"))?;
    let chords = score(
        "tempo 100
instrument pad wave=saw unison=5 detune=18 spread=90 voices=6 adsr=40,100,90,400
channel pad=@pad l1 o3 {a >c e} {f a >c} {g b >d} {e g# b}",
    )?;
    let hats = score(
        "tempo 100
instrument hat drum=closed-hat kit=electronic
channel hat=@hat l16 [c r c c r c r c c r c r c c r c]4",
    )?;
    pad(&chords, None, dir.join("pad-open.wav"))?;
    pad(&chords, Some(&hats), dir.join("pad-keyed.wav"))?;
    let mut report = String::from(
        "gates,static_seconds_per_second,ramping_seconds_per_second
",
    );
    for gates in [0, 1, 4, 8] {
        let (a, b) = (cost(&chords, gates, false)?, cost(&chords, gates, true)?);
        let _ = writeln!(report, "{gates},{a:.5},{b:.5}");
    }
    std::fs::write(dir.join("report.csv"), &report)?;
    print!("{report}");
    println!("wrote {}", dir.display());
    Ok(())
}

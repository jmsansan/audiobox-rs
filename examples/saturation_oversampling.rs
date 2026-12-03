//! Oversampled saturation (#71): listening fixtures and cost measurements.
//!
//! `cargo run --release --example saturation_oversampling --features mixer,synth [OUT_DIR]`
//! writes to `target/saturation-oversampling` (or OUT_DIR): a rising sine sweep and
//! a plucked-guitar phrase, each through the cubic saturation at 18 dB of drive with
//! oversampling 1, 2 and 4, and `report.csv` with the cost of each factor.
use audiobox::mixer::effects::{Effect, SATURATION_OVERSAMPLE_LATENCY, Saturation};
use audiobox::mixer::{BusId, Mixer, MixerConfig, Play};
use audiobox::synth::Score;
use audiobox::{Audio, AudioFormat, Result, encode};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

const DRIVE_DB: f32 = 18.0;

fn saturate(input: &Audio, oversample: u8) -> Result<(Audio, f64)> {
    let rate = input.sample_rate();
    let channels = input.channels();
    let (mut mixer, mut handle) = Mixer::new(MixerConfig {
        sample_rate: rate,
        channels,
        limiter: None,
        ..Default::default()
    })?;
    handle.set_effects(
        BusId::MASTER,
        &[Effect::Saturation(Saturation {
            drive_db: DRIVE_DB,
            output_db: -6.0,
            mix: 1.0,
            oversample,
        })],
    )?;
    handle.play(input.clone(), &Play::default())?;
    // Render through the delayed end and the filters' tail.
    let frames = input.frames() + 2 * SATURATION_OVERSAMPLE_LATENCY + 2;
    let mut out = vec![0.0f32; frames * channels];
    let start = Instant::now();
    for block in out.chunks_mut(512 * channels) {
        mixer.render(block);
    }
    let cost = start.elapsed().as_secs_f64() / (input.frames() as f64 / rate as f64);
    let data = (0..channels)
        .map(|c| out.iter().skip(c).step_by(channels).copied().collect())
        .collect();
    Ok((Audio::new(data, rate)?, cost))
}

fn sweep(rate: u32) -> Result<Audio> {
    let seconds = 6.0;
    let frames = (seconds * rate as f64) as usize;
    let (low, high) = (100.0f64, 12_000.0f64);
    let k = (high / low).ln() / seconds;
    let samples = (0..frames)
        .map(|n| {
            let t = n as f64 / rate as f64;
            let phase = std::f64::consts::TAU * low * ((k * t).exp() - 1.0) / k;
            (phase.sin() * 0.25) as f32
        })
        .collect();
    Audio::new(vec![samples], rate)
}

fn guitar(rate: u32) -> Result<Audio> {
    let score = Score::parse(
        "tempo 120
instrument gtr pluck=on pluck-voices=3 pluck-decay=3000 pluck-brightness=80 pluck-release=120
instrument slide pluck=on pluck-voices=1 pluck-legato=on pluck-glide=250 pluck-decay=3000 pluck-brightness=80 pluck-release=150
channel chords=@gtr l2 o2 {e b >e} o2 {g >d g} o2 {a >e a} o3 {c g >c}
channel lead=@gtr r1 r1 r1 r1 o3 l8 a >c d @slide d2 e4",
    )?;
    score.render(rate)
}

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from("target").join("saturation-oversampling"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir)?;
    let mut report = String::from("material,rate,oversample,seconds_per_second\n");
    for (name, make) in [
        ("sweep", sweep as fn(u32) -> Result<Audio>),
        ("guitar", guitar),
    ] {
        for rate in [44_100, 48_000, 96_000] {
            let input = make(rate)?;
            for oversample in [1, 2, 4] {
                let (audio, cost) = saturate(&input, oversample)?;
                let _ = writeln!(report, "{name},{rate},{oversample},{cost:.5}");
                if rate == 48_000 {
                    std::fs::write(
                        dir.join(format!("{name}-{oversample}x.wav")),
                        encode(&audio, AudioFormat::Wav)?,
                    )?;
                }
            }
        }
    }
    std::fs::write(dir.join("report.csv"), &report)?;
    print!("{report}");
    Ok(())
}

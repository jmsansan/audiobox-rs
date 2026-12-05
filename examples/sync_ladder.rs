//! Hard sync, second-oscillator pitch modulation and the ladder filter (#127):
//! listening fixtures and cost.
//!
//! `cargo run --release --example sync_ladder --features synth [-- OUT_DIR]`
//! writes to `target/sync_ladder` (or OUT_DIR):
//! - `sync-sweep.wav`: a synced saw lead whose second oscillator falls two
//!   octaves onto the note by its pitch envelope, the classic sync sweep;
//! - `sync-lfo.wav`: a synced pulse pad whose second oscillator is swept by a slow
//!   LFO;
//! - `ladder-bass.wav`: a saw bass through the ladder with an envelope and drive;
//! - `lowpass-bass.wav`: the same bass through the two-pole low-pass, to compare;
//! - `ladder-scream.wav`: the ladder at self-oscillation, swept by its envelope;
//! - `report.csv`: the render cost of each patch, as seconds per second.
use audiobox::synth::Score;
use audiobox::{Audio, AudioFormat, Result, encode};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

const RATE: u32 = 48_000;

/// Name, instruments (`instrument` lines) and channels.
const FIXTURES: [(&str, &str, &str); 5] = [
    (
        "sync-sweep",
        "instrument x wave=saw voices=1 glide=30 legato=on osc2=saw osc2-pitch=0 osc2-sync=on osc2-env=2400 osc2-adsr=0,450,0,200 adsr=3,300,80,250 filter=lowpass cutoff=6000",
        "channel a=@x o4 l4 e a > c < b a2 r4 e8 g8 a2.",
    ),
    (
        "sync-lfo",
        "instrument x wave=pulse unison=2 detune=8 spread=60 voices=4 pw=40 osc2=pulse osc2-pitch=7 osc2-sync=on lfo-osc2=300,900 osc2-level=80 adsr=200,300,80,600 filter=lowpass cutoff=4000",
        "channel a=@x o3 l1 {a > c e} {f a > c} {g b > d} {e g# b}",
    ),
    (
        "ladder-bass",
        "instrument x wave=saw voices=1 unison=2 detune=6 filter=ladder cutoff=180 resonance=600 drive=50 filter-env=3600 filter-adsr=0,180,0,80 adsr=2,150,70,60",
        "channel a=@x o2 l8 [a a > a < a g g > g < g f f > f < f e e > e < e]2",
    ),
    (
        "lowpass-bass",
        "instrument x wave=saw voices=1 unison=2 detune=6 filter=lowpass cutoff=180 resonance=600 filter-env=3600 filter-adsr=0,180,0,80 adsr=2,150,70,60",
        "channel a=@x o2 l8 [a a > a < a g g > g < g f f > f < f e e > e < e]2",
    ),
    (
        "ladder-scream",
        "instrument x wave=saw voices=1 filter=ladder cutoff=200 resonance=960 drive=30 filter-env=4800 filter-adsr=400,800,0,300 adsr=5,0,100,400",
        "channel a=@x o2 l1 a r4 e1",
    ),
];

fn score(instruments: &str, channels: &str) -> Result<Score> {
    Ok(Score::parse(&format!(
        "tempo 104\n{instruments}\n{channels}"
    ))?)
}

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from("target").join("sync_ladder"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir)?;
    let mut report = String::from("fixture,seconds,peak,seconds_per_second\n");
    for (name, instruments, channels) in FIXTURES {
        let score = score(instruments, channels)?;
        // Cost: the best of three renders.
        let mut best = f64::MAX;
        let mut audio: Option<Audio> = None;
        for _ in 0..3 {
            let clock = Instant::now();
            let rendered = score.render_stereo(RATE)?;
            best = best.min(clock.elapsed().as_secs_f64());
            audio = Some(rendered);
        }
        let audio = audio.expect("rendered");
        let seconds = audio.frames() as f64 / RATE as f64;
        let peak = (0..2)
            .flat_map(|c| audio.channel_data(c).unwrap().iter())
            .fold(0.0f32, |m, x| m.max(x.abs()));
        let _ = writeln!(
            report,
            "{name},{seconds:.2},{peak:.3},{:.5}",
            best / seconds
        );
        std::fs::write(
            dir.join(format!("{name}.wav")),
            encode(&audio, AudioFormat::Wav)?,
        )?;
    }
    std::fs::write(dir.join("report.csv"), &report)?;
    print!("{report}");
    Ok(())
}

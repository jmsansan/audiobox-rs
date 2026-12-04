//! Pulse width, a second oscillator and a sub-oscillator (#121): listening
//! fixtures and cost.
//!
//! `cargo run --release --example synthwave_oscillators --features synth [-- OUT_DIR]`
//! writes to `target/synthwave_oscillators` (or OUT_DIR):
//! - `pulse-fixed.wav`: a pulse pad at a fixed 50% width, for reference;
//! - `pulse-pwm.wav`: the same chords with the width swept 50% ± 35 by a slow LFO;
//! - `saw-square.wav`: a saw lead layered with a square a fifth up, detuned 6 cents;
//! - `octave-weight.wav`: a pulse bass with a saw one octave down;
//! - `sub-bass.wav`: a saw bass, first alone, then with a square sub one octave
//!   down, then two;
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
        "pulse-fixed",
        "instrument x wave=pulse unison=3 detune=10 spread=70 voices=4 pw=50 adsr=150,200,80,700 filter=lowpass cutoff=3500",
        "channel a=@x o3 l1 {a > c e} {f a > c} {g b > d} {e g# b}",
    ),
    (
        "pulse-pwm",
        "instrument x wave=pulse unison=3 detune=10 spread=70 voices=4 pw=50 lfo-pw=400,35 adsr=150,200,80,700 filter=lowpass cutoff=3500",
        "channel a=@x o3 l1 {a > c e} {f a > c} {g b > d} {e g# b}",
    ),
    (
        "saw-square",
        "instrument x wave=saw voices=1 glide=40 legato=on osc2=pulse osc2-pitch=7 osc2-detune=6 osc2-level=60 adsr=5,200,70,250 filter=lowpass cutoff=2800 resonance=160 lfo-pitch=5500,8",
        "channel a=@x o4 l8 e r a r > c r < b a g r e r d e r r e r a r > c r < b a > e2",
    ),
    (
        "octave-weight",
        "instrument x wave=pulse pw=30 voices=1 osc2=saw osc2-pitch=-12 osc2-level=80 adsr=2,120,60,60 filter=lowpass cutoff=1200 resonance=130 filter-env=2400 filter-adsr=0,180,20,80",
        "channel a=@x o2 l8 [a a > a < a g g > g < g f f > f < f e e > e < e]2",
    ),
    (
        "sub-bass",
        "instrument plain wave=saw voices=1 adsr=2,150,70,80 filter=lowpass cutoff=900
instrument one wave=saw voices=1 sub=1 sub-level=60 adsr=2,150,70,80 filter=lowpass cutoff=900
instrument two wave=saw voices=1 sub=2 sub-level=60 adsr=2,150,70,80 filter=lowpass cutoff=900",
        "channel a=o2 l8 @plain [a r a > a < g r g > g <] @one [a r a > a < g r g > g <] @two [a r a > a < g r g > g <]",
    ),
];

fn score(instruments: &str, channels: &str) -> Result<Score> {
    Ok(Score::parse(&format!(
        "tempo 104\n{instruments}\n{channels}"
    ))?)
}

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from("target").join("synthwave_oscillators"),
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

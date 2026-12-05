//! The string-machine voice (#132): listening fixtures and cost.
//!
//! `cargo run --release --example string_machine --features synth [-- OUT_DIR]`
//! writes to `target/string_machine` (or OUT_DIR):
//! - `classic-pad.wav`: viola and violin registers through the ensemble, a slow
//!   attack and release, the synthwave pad of the 1980s;
//! - `dry-pad.wav`: the same chords with the ensemble off, to hear what it adds;
//! - `cello-swell.wav`: the 16- and 8-foot registers, darker and lower;
//! - `high-strings.wav`: the 4-foot register leading, with two unison layers;
//! - `report.csv`: the render cost of each patch, as seconds per second.
use audiobox::synth::Score;
use audiobox::{Audio, AudioFormat, Result, encode};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

const RATE: u32 = 48_000;
const CHORDS: &str = "l1 o3 {a > c e} {f a > c} {g b > d} {e g# b}";

fn fixtures() -> Vec<(&'static str, String)> {
    vec![
        (
            "classic-pad",
            format!("instrument x strings=0,100,60 ensemble=70 voices=8 filter=lowpass cutoff=4500 adsr=250,0,100,700\nchannel a=@x {CHORDS}"),
        ),
        (
            "dry-pad",
            format!("instrument x strings=0,100,60 ensemble=0 voices=8 filter=lowpass cutoff=4500 adsr=250,0,100,700\nchannel a=@x {CHORDS}"),
        ),
        (
            "cello-swell",
            "instrument x strings=100,70,0 ensemble=60 voices=4 filter=lowpass cutoff=1800 adsr=600,0,100,1200\nchannel a=@x l1 o2 a f g e".into(),
        ),
        (
            "high-strings",
            "instrument x strings=0,50,100 ensemble=100 voices=4 unison=2 detune=5 spread=60 filter=lowpass cutoff=7000 adsr=150,0,100,600\nchannel a=@x l2 o5 e d c < b > c1".into(),
        ),
    ]
}

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from("target").join("string_machine"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir)?;
    let mut report = String::from("fixture,seconds,peak,seconds_per_second\n");
    for (name, body) in fixtures() {
        let score = Score::parse(&format!("tempo 92\n{body}"))?;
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

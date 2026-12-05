//! Morphing wavetables (#133): listening fixtures and cost.
//!
//! `cargo run --release --example wavetable_morph --features synth [-- OUT_DIR]`
//! writes to `target/wavetable_morph` (or OUT_DIR):
//! - `basic-sweep.wav`: a held note whose envelope sweeps the basic frames from
//!   the square back to the sine;
//! - `pulse-pad.wav`: a unison pad scanning the narrowing pulse set with a slow
//!   LFO;
//! - `morph-bass.wav`: a bass plucked from the square by a fast envelope, through
//!   the ladder;
//! - `custom-lead.wav`: a lead on four hand-drawn frames (sine, a folded sine,
//!   a ramp and a stepped square), scanned by a beat-synced LFO;
//! - `high-glide.wav`: a narrow pulse gliding up to the top octave, to hear that
//!   no aliasing follows it;
//! - `report.csv`: the render cost of each patch, as seconds per second, and
//!   the one-off cost of preparing its table.
use audiobox::synth::Score;
use audiobox::{Audio, AudioFormat, Result, encode};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

const RATE: u32 = 48_000;

/// Four 32-sample frames as `table=` hex.
fn custom() -> String {
    let frame = |f: &dyn Fn(f64) -> f64| -> String {
        (0..32)
            .map(|i| {
                let x = f(i as f64 / 32.0).clamp(-1.0, 1.0);
                format!("{:02X}", (128.0 + 127.0 * x).round() as u8)
            })
            .collect()
    };
    let tau = std::f64::consts::TAU;
    [
        frame(&|t| (tau * t).sin()),
        frame(&|t| (2.5 * (tau * t).sin()).sin()),
        frame(&|t| 1.0 - 2.0 * t),
        frame(&|t| ((t * 4.0).floor() / 1.5 - 1.0).signum() * if t < 0.5 { 1.0 } else { 0.5 }),
    ]
    .join("/")
}

fn fixtures() -> Vec<(&'static str, String, &'static str)> {
    vec![
        (
            "basic-sweep",
            "instrument x table=basic voices=1 table-pos=0 table-env=100 table-adsr=0,2500,0,500 adsr=10,0,100,600".into(),
            "channel a=@x o3 l1 a a",
        ),
        (
            "pulse-pad",
            "instrument x table=pulse unison=3 detune=10 spread=70 voices=4 table-pos=20 lfo-table=250,60 adsr=300,400,80,800 filter=lowpass cutoff=5000".into(),
            "channel a=@x o3 l1 {a > c e} {f a > c} {g b > d} {e g# b}",
        ),
        (
            "morph-bass",
            "instrument x table=basic voices=1 unison=2 detune=5 table-pos=0 table-env=100 table-adsr=0,140,0,60 filter=ladder cutoff=900 resonance=400 adsr=2,150,70,60".into(),
            "channel a=@x o2 l8 [a a > a < a g g > g < g f f > f < f e e > e < e]2",
        ),
        (
            "custom-lead",
            format!("instrument x table={} voices=1 glide=40 table-pos=0 lfo-table=beats,1,2,100 adsr=5,200,80,300 filter=lowpass cutoff=7000", custom()),
            "channel a=@x o4 l4 e a > c < b a2 r4 e8 g8 a2.",
        ),
        (
            "high-glide",
            "instrument x table=pulse voices=1 glide=3000 table-pos=100 adsr=5,0,100,300".into(),
            "channel a=@x o2 l1 a o8 a",
        ),
    ]
}

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from("target").join("wavetable_morph"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir)?;
    let mut report = String::from("fixture,seconds,peak,seconds_per_second,prepare_ms\n");
    for (name, instruments, channels) in fixtures() {
        let score = Score::parse(&format!("tempo 104\n{instruments}\n{channels}"))?;
        // Preparation: a one-sample render of a short note on the same table.
        let line = instruments
            .split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join(" ");
        let probe = Score::parse(&format!("tempo 104\n{line}\nchannel a=@x l64 c"))?;
        let clock = Instant::now();
        probe.render_stereo(RATE)?;
        let prepare = clock.elapsed().as_secs_f64() * 1000.0;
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
            "{name},{seconds:.2},{peak:.3},{:.5},{prepare:.1}",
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

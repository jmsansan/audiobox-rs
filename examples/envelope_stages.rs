//! Multi-stage envelopes (#73): listening fixtures and transition metrics.
//!
//! `cargo run --release --example envelope_stages --features synth [-- OUT_DIR]`
//! writes to `target/envelope_stages` (or OUT_DIR):
//! - `pad-adsr.wav`: a saw pad on the ADSR, for reference;
//! - `pad-swell.wav`: the same chords with a delayed swell and two decays;
//! - `pluck-two-stage.wav`: a triangle melody with a fast then a slow decay to
//!   silence, a one-shot;
//! - `stab-early-off.wav`: staccato pulse stabs released mid-stage;
//! - `report.csv`: for each envelope, the largest level change per millisecond
//!   and the note length, measured on a one-second note of a naive square wave
//!   (whose magnitude is the envelope), and the rendered fixture's peak.
use audiobox::synth::{Aliasing, RenderOptions, Score};
use audiobox::{Audio, AudioFormat, Result, encode};
use std::fmt::Write as _;
use std::path::PathBuf;

const RATE: u32 = 48_000;

/// Name, instrument keys and a channel body.
const FIXTURES: [(&str, &str, &str); 4] = [
    (
        "pad-adsr",
        "wave=saw voices=3 unison=3 detune=12 spread=80 adsr=120,150,70,600",
        "l1 {c e g} {a > c e} < {f a > c} < {g b > d}",
    ),
    (
        "pad-swell",
        "wave=saw voices=3 unison=3 detune=12 spread=80 env=250:0,400:100,300:55,1200:35 release=600",
        "l1 {c e g} {a > c e} < {f a > c} < {g b > d}",
    ),
    (
        "pluck-two-stage",
        "wave=triangle voices=2 env=2:100,60:45,700:0 release=80",
        "o5 l8 c e g > c < b g e d c2",
    ),
    (
        "stab-early-off",
        "wave=pulse duty=25 voices=3 env=0:0,40:100,200:70,500:40 release=120",
        "q3 l8 {c e g} r {c e g} r {d f a} {d f a} r {c e g}2",
    ),
];

fn render(keys: &str, body: &str, rate: u32, options: &RenderOptions) -> Result<Audio> {
    let text = format!("tempo 96\ninstrument x {keys}\nchannel a=@x o4 {body}");
    Score::parse(&text)?.render_with(rate, options)
}

/// The envelope of `keys` on one second of a naive square wave at 1 kHz: the
/// largest level change between milliseconds (percent) and the length (ms).
fn transitions(keys: &str) -> Result<(f64, usize)> {
    // Only the envelope matters: keep the source, drop the voice pool and
    // unison, and play a single 1 s note (tempo 60) on a pulse.
    let envelope: Vec<&str> = keys
        .split(' ')
        .filter(|k| k.starts_with("env=") || k.starts_with("adsr=") || k.starts_with("release="))
        .collect();
    let options = RenderOptions {
        aliasing: Aliasing::Naive,
        gain: 1.0,
        ..Default::default()
    };
    let text = format!(
        "tempo 60\ninstrument x wave=pulse {}\nchannel a=@x c4",
        envelope.join(" ")
    );
    let audio = Score::parse(&text)?.render_with(1000, &options)?;
    let levels = audio.channel_data(0).unwrap();
    let step = levels
        .windows(2)
        .map(|w| (w[1].abs() - w[0].abs()).abs() as f64 * 100.0)
        .fold(0.0, f64::max);
    Ok((step, levels.len()))
}

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from("target").join("envelope_stages"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir)?;
    let mut report = String::from("fixture,largest_step_percent_per_ms,note_ms,peak\n");
    for (name, keys, body) in FIXTURES {
        let audio = render(keys, body, RATE, &RenderOptions::default())?;
        std::fs::write(
            dir.join(format!("{name}.wav")),
            encode(&audio, AudioFormat::Wav)?,
        )?;
        let peak = (0..audio.channels())
            .flat_map(|c| audio.channel_data(c).unwrap().iter())
            .fold(0.0f32, |p, s| p.max(s.abs()));
        let (step, length) = transitions(keys)?;
        writeln!(report, "{name},{step:.3},{length},{peak:.3}").unwrap();
    }
    std::fs::write(dir.join("report.csv"), &report)?;
    print!("{report}");
    println!("wrote {}", dir.display());
    Ok(())
}

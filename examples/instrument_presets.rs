//! Renders every built-in instrument preset and prints what can be measured about it.
//! Run with `--features synth -- OUT_DIR`. `docs/instrument-presets.md` describes the
//! presets and holds the table this prints.
//!
//! Each preset plays a short phrase in its own register into `OUT_DIR/NAME.wav`. The
//! files are brought to the same loudness, so they compare tone. The table gives each
//! preset's own level on that phrase at full gain, and the brightness of one note.
use audiobox::analyze::SpectralOptions;
use audiobox::synth::{INSTRUMENT_PRESETS, RenderOptions, Score};
use audiobox::{Audio, EncodeOptions, Result, write_audio_file};
use std::path::PathBuf;

const RATE: u32 = 48_000;
/// Integrated loudness every listening file is brought to.
const LISTENING_LUFS: f64 = -18.0;

/// The phrase each preset plays at tempo 112, and the note it is measured on.
fn phrase(name: &str) -> (&'static str, &'static str) {
    match name {
        "chip-lead" => ("o5 l8 e g b >d< b4 g8 a b2 a8 g e d e1", "o5 c2"),
        "chip-bass" | "bass" => ("o2 l8 [e e >e< e g g >g< g]2 a a >a< a b b >b< b", "o2 c2"),
        "chip-arp" => ("o4 l4 c c f f g g c2", "o4 c2"),
        "lead" => ("o4 l8 e4 g b >d4 c< b a2 g a b1", "o4 c2"),
        "sub" => ("o2 l4 e2 g a2 >c< b e1", "o2 c2"),
        "acid" => ("o2 l16 [q6 e e >e< q8 e g q6 e >d< e]4", "o2 c2"),
        "pluck" => (
            "o4 l8 e b g >e< b g >d< b {c e g}4 {d g b}4 {e g b}2",
            "o4 c2",
        ),
        _ => (
            "o4 l2 {c e g} {< a > c e} {< f a > c} {< g b > d} {c e g >c<}1",
            "o4 c2",
        ),
    }
}

fn render(name: &str, notes: &str) -> Result<Audio> {
    let text = format!("tempo 112\ninstrument p preset={name}\nchannel a=@p {notes}");
    let options = RenderOptions {
        gain: 1.0,
        ..RenderOptions::default()
    };
    Score::parse(&text)?.render_stereo_with(RATE, &options)
}

fn main() -> Result<()> {
    let dir = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "target/instrument-presets".into()),
    );
    std::fs::create_dir_all(&dir)?;
    println!("| Preset | Loudness | Peak | Brightness |");
    println!("| --- | --- | --- | --- |");
    for name in INSTRUMENT_PRESETS {
        let (notes, single) = phrase(name);
        let audio = render(name, notes)?;
        let loudness = audio.loudness().integrated;
        // The mean centre of one note's energy over its first half second.
        let centre = render(name, single)?
            .spectral_timeline(&SpectralOptions::new(4096, 1024))?
            .summary(0..RATE as usize / 2)?
            .centroid_mean_hz
            .unwrap_or(0.0);
        println!(
            "| `{name}` | {loudness:.1} LUFS | {:.1} dBFS | {centre:.0} Hz |",
            audio.peak_db()
        );
        // Bring every file to the same loudness, so the listener compares tone and not
        // level; a file whose peaks would clip is left a little quieter.
        let wanted = 10f64.powf((LISTENING_LUFS - loudness) / 20.0);
        let levelled = audio.gain(wanted.min(0.97 / audio.peak().max(1e-9)))?;
        write_audio_file(
            dir.join(format!("{name}.wav")),
            &levelled,
            &EncodeOptions::default(),
        )?;
    }
    println!(
        "\nWrote {} files to {}",
        INSTRUMENT_PRESETS.len(),
        dir.display()
    );
    Ok(())
}

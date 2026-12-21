//! Renders the FM listening set of the release gate (#148) into one folder: every
//! built-in preset playing a phrase, the four FM sound-effect kinds with three seeds
//! each, and, when a DX7 file is given, every voice it holds.
//! Run with `--release --features sfx -- OUT_DIR [FILE.syx]`.
//!
//! Every file is brought to the same loudness, so the listener compares tone and not
//! level; a file whose peaks would clip is left a little quieter. No patch data ships
//! with audiobox: the rights to a file you import are yours to check.
use std::io::Read as _;
use std::path::{Path, PathBuf};

use audiobox::sfx::{FmEffect, FmPreset};
use audiobox::synth::{FM_PRESETS, FmPatch, RenderOptions, Score, read_dx7};
use audiobox::{Audio, EncodeOptions, write_audio_file};

/// Integrated loudness every file is brought to, as in `examples/fm_presets.rs`.
const LISTENING_LUFS: f64 = -18.0;
/// Larger DX7 files are refused: a megabyte is 255 banks.
const MAX_FILE_BYTES: u64 = 1 << 20;

/// The phrase each preset plays, as in `examples/fm_presets.rs`; `$` marks where a
/// velocity goes.
fn phrase(name: &str) -> &'static str {
    match name {
        "bass-round" | "bass-hard" => "o2 l8 c$ c$ >c$< c$ e-$ e-$ g$ b-$ >c2$<",
        "brass" | "strings" => "o4 l2 {c e g}$ {a >c e<}$ l1 {f a >c<}$",
        "organ" => "o4 l4 {c e g}$ {c f a}$ {d g b}$ {c e g >c<}2.$",
        "bell" | "marimba" => "o5 l8 c$ e$ g$ >c$< g$ e$ c4$ {c g >e<}1$",
        "metal" => "o4 l8 c$ r c$ c$ r c4.$ o6 c2$",
        _ => "o4 l8 c$ e$ g$ >c$< {c e g b}2$ {a >c< e g}2$",
    }
}

/// Brings `audio` to the listening loudness and writes it as `dir/name.wav`.
fn write(dir: &Path, name: &str, audio: &Audio) -> Result<(), Box<dyn std::error::Error>> {
    let loudness = audio.loudness().integrated;
    let wanted = if loudness.is_finite() {
        10f64.powf((LISTENING_LUFS - loudness) / 20.0)
    } else {
        0.5 / audio.peak().max(1e-9)
    };
    let audio = audio.gain(wanted.min(0.97 / audio.peak().max(1e-9)))?;
    write_audio_file(
        dir.join(format!("{name}.wav")),
        &audio,
        &EncodeOptions::default(),
    )?;
    println!("{name}.wav");
    Ok(())
}

/// A patch playing a phrase soft and then loud, in stereo at 48 kHz.
fn play(patch: &str, name: &str, notes: &str) -> Result<Audio, Box<dyn std::error::Error>> {
    let (soft, loud) = (notes.replace('$', "!55"), notes.replace('$', "!120"));
    let text = format!("tempo 104\n{patch}channel a=@{name} {soft} r2 {loud}");
    let options = RenderOptions {
        gain: 0.22,
        ..RenderOptions::default()
    };
    Ok(Score::parse(&text)?.render_stereo_with(48000, &options)?)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().unwrap_or_else(|| "target/fm-listening".into()));
    let syx = args.next();
    std::fs::create_dir_all(&dir)?;

    for name in FM_PRESETS {
        let audio = play(&format!("fm p preset={name}\nend\n"), "p", phrase(name))?;
        write(&dir, &format!("preset-{name}"), &audio)?;
    }

    // Three seeds of each kind, one after another with a pause between them.
    for (kind, label) in FmPreset::ALL
        .into_iter()
        .zip(["laser", "metal-hit", "chime", "alarm"])
    {
        let mut sides = [Vec::new(), Vec::new()];
        for seed in 1..=3 {
            let audio = FmEffect::preset(kind, seed).render_stereo(48000)?;
            for (channel, side) in sides.iter_mut().enumerate() {
                side.extend_from_slice(audio.channel_data(channel)?);
                side.extend(std::iter::repeat_n(0.0, 48000 * 2 / 5));
            }
        }
        let [left, right] = sides;
        write(
            &dir,
            &format!("sfx-{label}"),
            &Audio::new(vec![left, right], 48000)?,
        )?;
    }

    match syx {
        Some(path) => {
            // One byte past the cap is read, so that a file that grew is still refused.
            let mut bytes = Vec::new();
            std::fs::File::open(&path)?
                .take(MAX_FILE_BYTES + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_FILE_BYTES {
                return Err(format!("{path} is larger than {MAX_FILE_BYTES} bytes").into());
            }
            let read = read_dx7(&bytes)?;
            for warning in &read.warnings {
                eprintln!("warning: {}", warning.message);
            }
            for (index, voice) in read.voices.iter().enumerate() {
                let patch: &FmPatch = &voice.patch;
                let notes = if patch.voice.voices > 1 {
                    "o4 l8 c$ e$ g$ >c$< {c e g b}2$ {a >c< e g}2$"
                } else {
                    "o3 l8 c$ e$ g$ >c$< c4$ <g4$ c2$"
                };
                let audio = play(&patch.to_string(), &patch.name, notes)?;
                write(
                    &dir,
                    &format!("imported-{:02}-{}", index + 1, patch.name),
                    &audio,
                )?;
            }
        }
        None => println!("No DX7 file given: the imported-patch part of the set is empty."),
    }
    println!("Wrote the listening set to {}", dir.display());
    Ok(())
}

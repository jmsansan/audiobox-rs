//! Drum-machine kits and pieces (#131): listening fixtures.
//!
//! `cargo run --release --example drum_machines --features synth [-- OUT_DIR]`
//! writes to `target/drum_machines` (or OUT_DIR) one groove per kit, `KIT-groove.wav`,
//! using every piece: kick, snare, hats, rimshot, clap, three toms, cowbell, clave,
//! shaker, ride and crash. It also writes `pieces.wav`, each new piece alone in the
//! analog kit, and `colour.wav`, the shaker at colours 0, 25, 50, 75 and 100.
use audiobox::synth::Score;
use audiobox::{AudioFormat, Result, encode};
use std::path::PathBuf;

fn groove(kit: &str) -> String {
    format!(
        "tempo 112
instrument k drum=kick kit={kit}
instrument s drum=snare kit={kit}
instrument h drum=closed-hat kit={kit}
instrument o drum=open-hat kit={kit}
instrument r drum=rimshot kit={kit}
instrument c drum=clap kit={kit}
instrument lt drum=low-tom kit={kit}
instrument mt drum=tom kit={kit}
instrument ht drum=high-tom kit={kit}
instrument b drum=cowbell kit={kit}
instrument v drum=clave kit={kit}
instrument sh drum=shaker kit={kit}
instrument rd drum=ride kit={kit}
instrument x drum=crash kit={kit}
channel kick = @k [c8!127 r8 r8 c8!90 c8!127 r8 r8 r8]4
channel back = [@s r4 c4!110 @r r4 c8!80 @s c8!110]2 [@c r4 c4!100 r4 c4!100]2
channel hats = [@h c8!90 c8!50 c8!80 c8!50 c8!90 c8!50 @o c8!80 r8]2 [@rd c8!80 c8!60]8
channel perc = [@sh c16!60 c16!40]16 [@b r8 c8!80 r4 @v c8!90 r8 c8!90 r8]2
channel toms = r1 r1 r1 r2 @ht c8!100 @mt c8!100 @lt c8!110 c8!120
channel crash = @x c1!100 r1 r1 r1 c1!100"
    )
}

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from("target").join("drum_machines"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir)?;
    let mut write = |name: &str, text: &str| -> Result<()> {
        let audio = Score::parse(text)?.render_stereo(48_000)?;
        std::fs::write(dir.join(name), encode(&audio, AudioFormat::Wav)?)?;
        println!("{name}");
        Ok(())
    };
    for kit in ["chiptune", "electronic", "analog", "digital"] {
        write(&format!("{kit}-groove.wav"), &groove(kit))?;
    }
    write(
        "pieces.wav",
        "tempo 100
instrument lt drum=low-tom kit=analog
instrument ht drum=high-tom kit=analog
instrument r drum=rimshot kit=analog
instrument b drum=cowbell kit=analog
instrument v drum=clave kit=analog
instrument rd drum=ride kit=analog
instrument sh drum=shaker kit=analog
channel a = @lt c2 @ht c2 @r c2 @b c2 @v c2 @rd c1 @sh c2",
    )?;
    write(
        "colour.wav",
        "tempo 100
instrument a drum=shaker drum-colour=0
instrument b drum=shaker drum-colour=25
instrument c drum=shaker
instrument d drum=shaker drum-colour=75
instrument e drum=shaker drum-colour=100
channel x = [@a c4 r4]1 [@b c4 r4]1 [@c c4 r4]1 [@d c4 r4]1 [@e c4 r4]1",
    )?;
    Ok(())
}

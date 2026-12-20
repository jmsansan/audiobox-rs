//! Sampler instruments played from recordings. The recordings are rendered by the
//! synthesizer itself, so the example needs no files: a plucked string on two roots,
//! a pad note held by a crossfaded loop, and drum hits mapped as a one-shot kit with
//! a hi-hat choke group.
use audiobox::synth::{RenderOptions, SampleBank, SampleData, Score, ScoreLimits};
use audiobox::{Audio, EncodeOptions, Result, write_audio_file};

const RATE: u32 = 48_000;

/// One note of an instrument line named `i`, rendered at tempo 60.
fn record(instrument: &str, note: &str) -> Result<Audio> {
    let score: Score = format!("tempo 60\n{instrument}\nchannel x = @i {note}").parse()?;
    score.render_stereo(RATE)
}

fn main() -> Result<()> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "sampler.wav".into());
    let mut samples = SampleBank::new();
    let mut add = |name: &str, audio: Audio| samples.insert(name, SampleData::new(&audio)?);
    let string = "instrument i pluck=on pluck-voices=1 pluck-decay=2500 pluck-brightness=75";
    add("string-a2", record(string, "o2 a2")?)?;
    add("string-a3", record(string, "o3 a2")?)?;
    let pad = "instrument i wave=saw voices=1 unison=3 detune=12 spread=80 \
               filter=lowpass cutoff=1800 adsr=200,0,100,300";
    add("pad-c4", record(pad, "o4 c1")?)?;
    add(
        "kick",
        record("instrument i drum=kick kit=analog", "o4 c4")?,
    )?;
    add(
        "snare",
        record("instrument i drum=snare kit=analog", "o4 c4")?,
    )?;
    add(
        "hat-closed",
        record("instrument i drum=closed-hat kit=analog", "o4 c4")?,
    )?;
    add(
        "hat-open",
        record("instrument i drum=open-hat kit=analog", "o4 c4")?,
    )?;

    let score = Score::parse_with(
        "tempo 96
sampler string voices=6 release=250
  zone sample=string-a2 root=a2 keys=c1..d#3
  zone sample=string-a3 root=a3 keys=e3..c6
end
sampler pad voices=4 adsr=400,0,100,900
  zone sample=pad-c4 root=c4 loop=24000..72000 crossfade=9600
end
sampler drums one-shot=on voices=8
  zone sample=kick key=c2
  zone sample=snare key=d2
  zone sample=hat-closed key=f#2 cut=1
  zone sample=hat-open key=a#2 cut=1
end
channel string = @string l8 o2 [a >e a >c+< e a<]2 [f+ >c+ f+ a c+ f+<]2
channel pad = @pad l1 o3 {a >c+ e} {f+ a >c+}
channel drums = @drums o2 l16 [c r f+ r d r f+ a+ c c f+ r d r f+ r]4",
        &ScoreLimits::default(),
        &samples,
    )?;
    let audio = score.render_stereo_with(
        RATE,
        &RenderOptions {
            gain: 0.3,
            ..Default::default()
        },
    )?;
    write_audio_file(&path, &audio, &EncodeOptions::default())?;
    println!(
        "{path}: {} frames at {RATE} Hz from {} rendered recordings",
        audio.frames(),
        samples.len()
    );
    Ok(())
}

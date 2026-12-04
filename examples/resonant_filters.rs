//! Resonant bus filters (#129): listening fixtures and cost measurements.
//!
//! `cargo run --release --example resonant_filters --features mixer,synth [OUT_DIR]`
//! writes to `target/resonant-filters` (or OUT_DIR) a synthwave loop through:
//! - `lowpass-24.wav`: a 24 dB low-pass build, 200 Hz to 12 kHz over 8 s with `q` 6;
//! - `lowpass-12.wav`: the same build at 12 dB;
//! - `bandpass.wav`: a band-pass at `q` 4 sweeping down and back up;
//! - `highpass-24.wav`: a 24 dB high-pass rising from 20 Hz to 2 kHz, `q` 2;
//!
//! and `report.csv` with the render cost of each, static and while sweeping.
use audiobox::mixer::effects::{Effect, FilterSlope, ResonantFilter, ResonantMode};
use audiobox::mixer::{BusId, Fade, Mixer, MixerConfig, Play};
use audiobox::synth::Score;
use audiobox::{Audio, AudioFormat, FadeCurve, Result, encode};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

fn music(rate: u32) -> Result<Audio> {
    let score = Score::parse(
        "tempo 112
instrument bass wave=saw voices=1 adsr=2,80,70,40
instrument pad wave=saw unison=5 detune=18 spread=90 voices=6 adsr=60,150,80,300
instrument kick drum=kick kit=electronic
instrument hat drum=closed-hat kit=electronic
channel bass=@bass l8 o2 [a a >a <a g g >g <g f f >f <f e e >e <e]2
channel pad=@pad l1 o3 {a >c e} {g b >d} {f a >c} {e g# b} {a >c e} {g b >d} {f a >c} {e g# b}
channel kick=@kick l4 [c c c c]8
channel hat=@hat l8 [r c r c r c r c]8",
    )?;
    score.render(rate)
}

/// Renders `input` through one filter that moves from `from` to `to` (cutoff in Hz)
/// over `seconds` after the start, then back when `back` is set.
fn render(
    input: &Audio,
    filter: ResonantFilter,
    to: f32,
    seconds: f64,
    back: bool,
) -> Result<(Audio, f64, f64)> {
    let rate = input.sample_rate();
    let channels = input.channels();
    let (mut mixer, mut handle) = Mixer::new(MixerConfig {
        sample_rate: rate,
        channels,
        limiter: None,
        ..Default::default()
    })?;
    handle.set_effects(BusId::MASTER, &[Effect::Resonant(filter)])?;
    handle.play(
        input.clone(),
        &Play {
            gain: 0.6,
            ..Play::default()
        },
    )?;
    let fade = Fade {
        seconds,
        curve: FadeCurve::Exponential,
    };
    handle.set_effect(
        BusId::MASTER,
        0,
        Effect::Resonant(ResonantFilter {
            cutoff_hz: to,
            ..filter
        }),
        fade,
    )?;
    if back {
        handle.at((seconds * rate as f64) as u64).set_effect(
            BusId::MASTER,
            0,
            Effect::Resonant(filter),
            fade,
        )?;
    }
    let frames = input.frames();
    let mut out = vec![0.0f32; frames * channels];
    let sweep_frames = ((seconds * rate as f64) as usize).min(frames);
    let start = Instant::now();
    for block in out[..sweep_frames * channels].chunks_mut(512 * channels) {
        mixer.render(block);
    }
    let sweeping = start.elapsed().as_secs_f64() / (sweep_frames as f64 / rate as f64);
    // Static cost: the same filter with no ramp, over the same span.
    let (mut fixed, mut fixed_handle) = Mixer::new(MixerConfig {
        sample_rate: rate,
        channels,
        limiter: None,
        ..Default::default()
    })?;
    fixed_handle.set_effects(BusId::MASTER, &[Effect::Resonant(filter)])?;
    fixed_handle.play(
        input.clone(),
        &Play {
            gain: 0.6,
            ..Play::default()
        },
    )?;
    let mut scratch = vec![0.0f32; sweep_frames * channels];
    let start = Instant::now();
    for block in scratch.chunks_mut(512 * channels) {
        fixed.render(block);
    }
    let still = start.elapsed().as_secs_f64() / (sweep_frames as f64 / rate as f64);
    for block in out[sweep_frames * channels..].chunks_mut(512 * channels) {
        mixer.render(block);
    }
    let data = (0..channels)
        .map(|c| out.iter().skip(c).step_by(channels).copied().collect())
        .collect();
    Ok((Audio::new(data, rate)?, still, sweeping))
}

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from("target").join("resonant-filters"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir)?;
    let rate = 48_000;
    let input = music(rate)?;
    let cases = [
        (
            "lowpass-24",
            ResonantFilter {
                mode: ResonantMode::LowPass,
                slope: FilterSlope::Db24,
                cutoff_hz: 200.0,
                q: 6.0,
            },
            12_000.0,
            8.0,
            false,
        ),
        (
            "lowpass-12",
            ResonantFilter {
                mode: ResonantMode::LowPass,
                slope: FilterSlope::Db12,
                cutoff_hz: 200.0,
                q: 6.0,
            },
            12_000.0,
            8.0,
            false,
        ),
        (
            "bandpass",
            ResonantFilter {
                mode: ResonantMode::BandPass,
                slope: FilterSlope::Db12,
                cutoff_hz: 4000.0,
                q: 4.0,
            },
            300.0,
            4.0,
            true,
        ),
        (
            "highpass-24",
            ResonantFilter {
                mode: ResonantMode::HighPass,
                slope: FilterSlope::Db24,
                cutoff_hz: 20.0,
                q: 2.0,
            },
            2000.0,
            8.0,
            false,
        ),
    ];
    let mut report =
        String::from("case,peak,static_seconds_per_second,sweeping_seconds_per_second\n");
    for (name, filter, to, seconds, back) in cases {
        let (audio, still, sweeping) = render(&input, filter, to, seconds, back)?;
        let peak = (0..audio.channels())
            .flat_map(|c| audio.channel_data(c).unwrap().iter())
            .fold(0.0f32, |a, v| a.max(v.abs()));
        let _ = writeln!(report, "{name},{peak:.3},{still:.5},{sweeping:.5}");
        std::fs::write(
            dir.join(format!("{name}.wav")),
            encode(&audio, AudioFormat::Wav)?,
        )?;
    }
    std::fs::write(dir.join("report.csv"), &report)?;
    print!("{report}");
    Ok(())
}

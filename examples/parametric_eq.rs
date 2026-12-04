//! Parametric bus EQ (#70): listening fixtures and per-band cost.
//!
//! `cargo run --release --example parametric_eq --features mixer,synth [OUT_DIR]`
//! writes to `target/parametric-eq` (or OUT_DIR) a synthwave loop:
//! - `flat.wav`: unequalized;
//! - `shaped.wav`: a four-band mix EQ (low shelf +4 dB at 90 Hz, bell -5 dB at
//!   350 Hz, bell +3 dB at 3 kHz, high shelf +3 dB at 9 kHz);
//! - `telephone.wav`: the bells swept to a narrow mid-range over 6 s and back,
//!   with the shelves at -24 dB, to hear the ramps;
//!
//! and `report.csv` with the render cost of 0, 1, 4, 8 and 16 bands, static and
//! while every band ramps.
use audiobox::mixer::effects::{Effect, EqBand, EqShape};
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
channel bass=@bass l8 o2 [a a >a <a g g >g <g f f >f <f e e >e <e]3
channel pad=@pad l1 o3 [{a >c e} {g b >d} {f a >c} {e g# b}]3
channel kick=@kick l4 [c c c c]12
channel hat=@hat l8 [r c r c r c r c]12",
    )?;
    score.render(rate)
}

fn eq(shape: EqShape, frequency_hz: f32, q: f32, gain_db: f32) -> Effect {
    Effect::Eq(EqBand {
        shape,
        frequency_hz,
        q,
        gain_db,
    })
}

fn shaped() -> [Effect; 4] {
    [
        eq(
            EqShape::LowShelf,
            90.0,
            std::f32::consts::FRAC_1_SQRT_2,
            4.0,
        ),
        eq(EqShape::Peaking, 350.0, 1.2, -5.0),
        eq(EqShape::Peaking, 3000.0, 0.9, 3.0),
        eq(
            EqShape::HighShelf,
            9000.0,
            std::f32::consts::FRAC_1_SQRT_2,
            3.0,
        ),
    ]
}

fn telephone() -> [Effect; 4] {
    [
        eq(
            EqShape::LowShelf,
            400.0,
            std::f32::consts::FRAC_1_SQRT_2,
            -24.0,
        ),
        eq(EqShape::Peaking, 1200.0, 3.0, 9.0),
        eq(EqShape::Peaking, 2200.0, 3.0, 6.0),
        eq(
            EqShape::HighShelf,
            3000.0,
            std::f32::consts::FRAC_1_SQRT_2,
            -24.0,
        ),
    ]
}

/// Renders `input` through `start`, ramping to `to` over `seconds` and back when
/// given. Returns the audio and its cost in seconds per second.
fn render(
    input: &Audio,
    start: &[Effect],
    to: Option<(&[Effect], f64)>,
    frames: usize,
) -> Result<(Audio, f64)> {
    let rate = input.sample_rate();
    let channels = input.channels();
    let (mut mixer, mut handle) = Mixer::new(MixerConfig {
        sample_rate: rate,
        channels,
        limiter: None,
        ..Default::default()
    })?;
    handle.set_effects(BusId::MASTER, start)?;
    handle.play(
        input.clone(),
        &Play {
            gain: 0.5,
            ..Play::default()
        },
    )?;
    if let Some((to, seconds)) = to {
        let fade = Fade {
            seconds,
            curve: FadeCurve::Linear,
        };
        for (slot, (&a, &b)) in start.iter().zip(to).enumerate() {
            handle.set_effect(BusId::MASTER, slot, b, fade)?;
            handle
                .at((seconds * rate as f64) as u64)
                .set_effect(BusId::MASTER, slot, a, fade)?;
        }
    }
    let mut out = vec![0.0f32; frames * channels];
    let clock = Instant::now();
    for block in out.chunks_mut(512 * channels) {
        mixer.render(block);
    }
    let cost = clock.elapsed().as_secs_f64() / (frames as f64 / rate as f64);
    let data = (0..channels)
        .map(|c| out.iter().skip(c).step_by(channels).copied().collect())
        .collect();
    Ok((Audio::new(data, rate)?, cost))
}

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from("target").join("parametric-eq"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir)?;
    let rate = 48_000;
    let input = music(rate)?;
    let frames = input.frames();
    for (name, start, to) in [
        ("flat", &[][..], None),
        ("shaped", &shaped()[..], None),
        ("telephone", &shaped()[..], Some((&telephone()[..], 6.0))),
    ] {
        let (audio, _) = render(&input, start, to, frames)?;
        std::fs::write(
            dir.join(format!("{name}.wav")),
            encode(&audio, AudioFormat::Wav)?,
        )?;
    }
    // Cost: the best of three runs over 4 s of the loop, so other load counts less.
    let span = (4 * rate as usize).min(frames);
    let mut report = String::from("bands,static_seconds_per_second,ramping_seconds_per_second\n");
    for bands in [0usize, 1, 4, 8, 16] {
        let start: Vec<Effect> = (0..bands)
            .map(|i| eq(EqShape::Peaking, 100.0 * (i + 1) as f32, 1.0, 3.0))
            .collect();
        let to: Vec<Effect> = (0..bands)
            .map(|i| eq(EqShape::Peaking, 150.0 * (i + 1) as f32, 2.0, -3.0))
            .collect();
        let best = |ramp: bool| -> Result<f64> {
            let mut best = f64::MAX;
            for _ in 0..3 {
                let target = ramp.then_some((&to[..], 4.0));
                best = best.min(render(&input, &start, target, span)?.1);
            }
            Ok(best)
        };
        let _ = writeln!(report, "{bands},{:.5},{:.5}", best(false)?, best(true)?);
    }
    std::fs::write(dir.join("report.csv"), &report)?;
    print!("{report}");
    Ok(())
}

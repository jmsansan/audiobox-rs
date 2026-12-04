//! Multiband compression and mid/side (#135): listening fixtures and cost.
//!
//! `cargo run --release --example multiband_mid_side --features mixer,synth [-- OUT_DIR]`
//! writes to `target/multiband-mid-side` (or OUT_DIR) a synthwave loop, master
//! processed:
//! - `flat.wav`: unprocessed;
//! - `multiband.wav`: three bands at 150 Hz and 4 kHz, the lows held down (4:1
//!   from -26 dBFS) and the highs tamed (3:1 from -30 dBFS), the mids untouched;
//! - `mono-bass.wav`: the side high-passed at 150 Hz between mid/side stages, so
//!   the bass sits in the centre while the stereo pad keeps its width;
//! - `width.wav`: the stereo width swept from 1 to 2.5 over 6 s, then to 0 (mono);
//!
//! and `report.csv` with the render cost of 2, 3 and 4 bands, static and ramping,
//! and of the mid/side bass chain.
use audiobox::mixer::effects::{
    Band, Channels, Effect, FilterSlope, MidSide, Multiband, ResonantFilter, ResonantMode,
};
use audiobox::mixer::{BusId, Fade, Mixer, MixerConfig, Play};
use audiobox::synth::Score;
use audiobox::{Audio, AudioFormat, FadeCurve, Result, encode};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

fn music(rate: u32) -> Result<Audio> {
    let score = Score::parse(
        "tempo 112
instrument bass wave=saw voices=1 adsr=2,80,70,40 pan=-40
instrument pad wave=saw unison=5 detune=18 spread=100 voices=6 adsr=60,150,80,300
instrument kick drum=kick kit=electronic
instrument hat drum=closed-hat kit=electronic
channel bass=@bass l8 o2 [a a >a <a g g >g <g f f >f <f e e >e <e]3
channel pad=@pad l1 o3 [{a >c e} {g b >d} {f a >c} {e g# b}]3
channel kick=@kick l4 [c c c c]12
channel hat=@hat l8 [r c r c r c r c]12",
    )?;
    score.render_stereo(rate)
}

/// A scheduled `set_effect`: slot, effect, start second, fade seconds.
type Move = (usize, Effect, f64, f64);

fn multiband(bands: u8) -> Multiband {
    let neutral = Band::default();
    let low = Band {
        threshold_db: -26.0,
        ratio: 4.0,
        attack_ms: 15.0,
        release_ms: 150.0,
        gain_db: 1.0,
    };
    let high = Band {
        threshold_db: -30.0,
        ratio: 3.0,
        attack_ms: 2.0,
        release_ms: 60.0,
        gain_db: 0.0,
    };
    let (crossovers_hz, band) = match bands {
        2 => ([150.0, 0.0, 0.0], [low, high, neutral, neutral]),
        3 => ([150.0, 4000.0, 0.0], [low, neutral, high, neutral]),
        _ => ([150.0, 1000.0, 4000.0], [low, neutral, neutral, high]),
    };
    Multiband {
        bands,
        crossovers_hz,
        band,
    }
}

fn mono_bass() -> [Effect; 5] {
    [
        Effect::MidSide(MidSide::Encode),
        Effect::Channels(Channels::Side),
        Effect::Resonant(ResonantFilter {
            mode: ResonantMode::HighPass,
            slope: FilterSlope::Db24,
            cutoff_hz: 150.0,
            q: std::f32::consts::FRAC_1_SQRT_2,
        }),
        Effect::Channels(Channels::All),
        Effect::MidSide(MidSide::Decode),
    ]
}

/// Renders `input` through `effects`, applying `moves` (slot, effect, at second,
/// fade seconds). Returns the audio and its cost in seconds per second.
fn render(
    input: &Audio,
    effects: &[Effect],
    moves: &[Move],
    frames: usize,
) -> Result<(Audio, f64)> {
    let rate = input.sample_rate();
    let (mut mixer, mut handle) = Mixer::new(MixerConfig {
        sample_rate: rate,
        channels: 2,
        limiter: None,
        ..Default::default()
    })?;
    handle.set_effects(BusId::MASTER, effects)?;
    handle.play(
        input.clone(),
        &Play {
            gain: 0.5,
            ..Play::default()
        },
    )?;
    for &(slot, effect, at, seconds) in moves {
        let fade = Fade {
            seconds,
            curve: FadeCurve::Linear,
        };
        handle
            .at((at * rate as f64) as u64)
            .set_effect(BusId::MASTER, slot, effect, fade)?;
    }
    let mut out = vec![0.0f32; frames * 2];
    let clock = Instant::now();
    for block in out.chunks_mut(512 * 2) {
        mixer.render(block);
    }
    let cost = clock.elapsed().as_secs_f64() / (frames as f64 / rate as f64);
    let data = (0..2)
        .map(|c| out.iter().skip(c).step_by(2).copied().collect())
        .collect();
    Ok((Audio::new(data, rate)?, cost))
}

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from("target").join("multiband-mid-side"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir)?;
    let rate = 48_000;
    let input = music(rate)?;
    let frames = input.frames();
    let width = |width| Effect::Width { width };
    let fixtures: [(&str, Vec<Effect>, Vec<Move>); 4] = [
        ("flat", vec![], vec![]),
        ("multiband", vec![Effect::Multiband(multiband(3))], vec![]),
        ("mono-bass", mono_bass().to_vec(), vec![]),
        (
            "width",
            vec![width(1.0)],
            vec![(0, width(2.5), 0.0, 6.0), (0, width(0.0), 7.0, 3.0)],
        ),
    ];
    for (name, effects, moves) in &fixtures {
        let (audio, _) = render(&input, effects, moves, frames)?;
        std::fs::write(
            dir.join(format!("{name}.wav")),
            encode(&audio, AudioFormat::Wav)?,
        )?;
    }
    // Cost: the best of three runs over 4 s of the loop, so other load counts less.
    let span = (4 * rate as usize).min(frames);
    let best = |effects: &[Effect], moves: &[Move]| -> Result<f64> {
        let mut best = f64::MAX;
        for _ in 0..3 {
            best = best.min(render(&input, effects, moves, span)?.1);
        }
        Ok(best)
    };
    let mut report = String::from("chain,static_seconds_per_second,ramping_seconds_per_second\n");
    let none = best(&[], &[])?;
    let _ = writeln!(report, "none,{none:.5},{none:.5}");
    for bands in [2u8, 3, 4] {
        let start = Effect::Multiband(multiband(bands));
        // Every lane moves: crossovers and all five settings of every band.
        let mut moved = multiband(bands);
        for hz in &mut moved.crossovers_hz {
            *hz *= 1.5;
        }
        for band in &mut moved.band {
            *band = Band {
                threshold_db: band.threshold_db - 6.0,
                ratio: band.ratio + 2.0,
                attack_ms: band.attack_ms + 5.0,
                release_ms: band.release_ms + 50.0,
                gain_db: band.gain_db - 3.0,
            };
        }
        let ramp = [(0, Effect::Multiband(moved), 0.0, 4.0)];
        let (fixed, ramping) = (best(&[start], &[])?, best(&[start], &ramp)?);
        let _ = writeln!(report, "multiband-{bands},{fixed:.5},{ramping:.5}");
    }
    let chain = best(&mono_bass(), &[])?;
    let _ = writeln!(report, "mid-side-bass,{chain:.5},{chain:.5}");
    std::fs::write(dir.join("report.csv"), &report)?;
    print!("{report}");
    Ok(())
}

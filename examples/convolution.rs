//! Convolution with prepared impulse responses (#72): listening fixtures and cost.
//!
//! `cargo run --release --example convolution --features mixer,synth [-- OUT_DIR]`
//! writes to `target/convolution` (or OUT_DIR) a synthwave loop, master
//! processed with synthetic responses:
//! - `dry.wav`: unprocessed;
//! - `cabinet.wav`: a 20 ms speaker-cabinet response (resonances at 110 Hz,
//!   1.6 kHz and 3.1 kHz, darker above), fully wet at -12 dB;
//! - `room.wav`: a 1.2 s stereo room (decorrelated decaying noise, darkening as it
//!   decays) at 35% wet;
//! - `hall.wav`: a 4 s stereo hall at 30% wet, its wet level swept from -12 dB to
//!   0 dB over the first 6 s;
//!
//! and `report.csv` with the render cost of each response and its longest
//! 128-frame render call.
use audiobox::mixer::effects::{Convolution, Effect};
use audiobox::mixer::{BusId, Fade, Mixer, MixerConfig, Play};
use audiobox::synth::Score;
use audiobox::{Audio, AudioFormat, FadeCurve, Result, encode};
use std::f64::consts::TAU;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Instant;

fn music(rate: u32) -> Result<Audio> {
    let score = Score::parse(
        "tempo 112
instrument bass wave=saw voices=1 adsr=2,80,70,40 pan=-40
instrument lead wave=pulse voices=1 adsr=5,120,60,120 pan=30
instrument kick drum=kick kit=electronic
instrument snare drum=snare kit=electronic
channel bass=@bass l8 o2 [a a >a <a g g >g <g f f >f <f e e >e <e]3
channel lead=@lead l8 o4 [e r a r >c r <b a g r e r d e r r]3
channel kick=@kick l4 [c r c r]12
channel snare=@snare l4 [r c r c]12",
    )?;
    score.render_stereo(rate)
}

/// Scales `channels` so white noise keeps its level through them (unit energy
/// per channel).
fn normalize(channels: &mut [Vec<f32>]) {
    for taps in channels {
        let energy: f64 = taps.iter().map(|&t| t as f64 * t as f64).sum();
        let scale = 1.0 / energy.sqrt();
        for t in taps {
            *t = (*t as f64 * scale) as f32;
        }
    }
}

fn cabinet(rate: u32) -> Result<Audio> {
    let frames = rate as usize / 50;
    let mut taps: Vec<f32> = (0..frames)
        .map(|n| {
            let t = n as f64 / rate as f64;
            [
                (110.0, 0.006, 0.6),
                (1600.0, 0.002, 1.0),
                (3100.0, 0.0012, 0.7),
            ]
            .iter()
            .map(|&(hz, tau, a)| a * (-t / tau).exp() * (TAU * hz * t).sin())
            .sum::<f64>() as f32
        })
        .collect();
    // Darker above the resonances: two passes of a one-pole low-pass.
    for _ in 0..2 {
        let mut y = 0.0;
        for t in &mut taps {
            y += 0.45 * (*t - y);
            *t = y;
        }
    }
    let mut channels = vec![taps];
    normalize(&mut channels);
    Audio::new(channels, rate)
}

/// A stereo space of `seconds` (RT60), decorrelated noise darkening as it decays.
fn space(rate: u32, seconds: f64, seed: u32) -> Result<Audio> {
    let frames = (seconds * rate as f64) as usize;
    let mut channels: Vec<Vec<f32>> = (0..2u32)
        .map(|c| {
            let mut state = seed.wrapping_mul(2654435761).wrapping_add(c * 977 + 1);
            let mut y = 0.0;
            (0..frames)
                .map(|n| {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    let white = state as f64 / u32::MAX as f64 - 0.5;
                    let t = n as f64 / frames as f64;
                    // The low-pass closes from open to about 2 kHz over the tail.
                    y += (1.0 - 0.9 * t) * (white - y);
                    let decay = (-6.9 * n as f64 / (seconds * rate as f64)).exp();
                    (y * decay) as f32
                })
                .collect()
        })
        .collect();
    normalize(&mut channels);
    Audio::new(channels, rate)
}

/// A scheduled wet gain change: dB, start second, fade seconds.
type Move = (f32, f64, f64);
/// A fixture: name, response, mix, wet gain in dB and moves.
type Fixture<'a> = (&'a str, Option<&'a Audio>, f32, f32, Vec<Move>);

/// Renders `input` through a master convolution with `response` at `mix`,
/// applying `moves`, in calls of `block` frames. Returns the audio, its cost in
/// seconds per second and the longest call in seconds.
fn render(
    input: &Audio,
    response: Option<&Audio>,
    mix: f32,
    gain_db: f32,
    moves: &[Move],
    frames: usize,
    block: usize,
) -> Result<(Audio, f64, f64)> {
    let rate = input.sample_rate();
    let (mut mixer, mut handle) = Mixer::new(MixerConfig {
        sample_rate: rate,
        channels: 2,
        limiter: None,
        ..Default::default()
    })?;
    if let Some(response) = response {
        let impulse = handle.add_impulse(response)?;
        let effect = |gain_db| {
            Effect::Convolution(Convolution {
                impulse,
                mix,
                gain_db,
            })
        };
        handle.set_effects(BusId::MASTER, &[effect(gain_db)])?;
        for &(gain_db, at, seconds) in moves {
            let fade = Fade {
                seconds,
                curve: FadeCurve::Linear,
            };
            handle.at((at * rate as f64) as u64).set_effect(
                BusId::MASTER,
                0,
                effect(gain_db),
                fade,
            )?;
        }
    }
    handle.play(
        input.clone(),
        &Play {
            gain: 0.5,
            ..Play::default()
        },
    )?;
    let mut out = vec![0.0f32; frames * 2];
    let clock = Instant::now();
    let mut longest = 0.0f64;
    for chunk in out.chunks_mut(block * 2) {
        let call = Instant::now();
        mixer.render(chunk);
        longest = longest.max(call.elapsed().as_secs_f64());
    }
    let cost = clock.elapsed().as_secs_f64() / (frames as f64 / rate as f64);
    let data = (0..2)
        .map(|c| out.iter().skip(c).step_by(2).copied().collect())
        .collect();
    Ok((Audio::new(data, rate)?, cost, longest))
}

fn main() -> Result<()> {
    let dir = std::env::args().nth(1).map_or_else(
        || PathBuf::from("target").join("convolution"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&dir)?;
    let rate = 48_000;
    let input = music(rate)?;
    // Room for the longest tail after the loop.
    let frames = input.frames() + 4 * rate as usize;
    let (cabinet, room, hall) = (cabinet(rate)?, space(rate, 1.2, 3)?, space(rate, 4.0, 7)?);
    let fixtures: [Fixture; 4] = [
        ("dry", None, 0.0, 0.0, vec![]),
        ("cabinet", Some(&cabinet), 1.0, -12.0, vec![]),
        ("room", Some(&room), 0.35, 0.0, vec![]),
        ("hall", Some(&hall), 0.3, -12.0, vec![(0.0, 0.0, 6.0)]),
    ];
    for (name, response, mix, gain_db, moves) in &fixtures {
        let (audio, ..) = render(&input, *response, *mix, *gain_db, moves, frames, 512)?;
        std::fs::write(
            dir.join(format!("{name}.wav")),
            encode(&audio, AudioFormat::Wav)?,
        )?;
    }
    // Cost: the best of three runs over 4 s of the loop in 512-frame calls, so
    // other load counts less; and the longest 128-frame call (2.7 ms of audio),
    // which carries its share of the spread partition work and, when it
    // completes a block, that block's two transforms per channel.
    let span = 4 * rate as usize;
    let mut report = String::from("response,frames,seconds_per_second,longest_128_frame_call_ms\n");
    for (name, response) in [
        ("none", None),
        ("cabinet", Some(&cabinet)),
        ("room", Some(&room)),
        ("hall", Some(&hall)),
    ] {
        let (mut best, mut longest) = (f64::MAX, f64::MAX);
        for _ in 0..3 {
            best = best.min(render(&input, response, 0.5, 0.0, &[], span, 512)?.1);
            longest = longest.min(render(&input, response, 0.5, 0.0, &[], span, 128)?.2);
        }
        let length = response.map_or(0, Audio::frames);
        let longest = longest * 1000.0;
        let _ = writeln!(report, "{name},{length},{best:.5},{longest:.3}");
    }
    std::fs::write(dir.join("report.csv"), &report)?;
    print!("{report}");
    Ok(())
}

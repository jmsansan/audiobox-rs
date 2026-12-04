//! Cost of continuous bus pan and send gain (#119) on the largest routing graph.
//!
//! `cargo run --release --example routing_ramps --features mixer` renders 10 s of
//! a stereo 48 kHz mix in 256-frame callbacks: 255 named buses in series, 1,024
//! routes (769 sends), 64 looping voices. It prints the render time per second of
//! audio with constant controls, then with every send gain and every bus pan
//! ramping at once over the whole render, on an equal-power curve (`CURVE=linear`
//! for a linear one).
use audiobox::mixer::{
    BusId, BusRouting, BusSend, Fade, Loop, Mixer, MixerConfig, Play, SendPosition,
};
use audiobox::{Audio, FadeCurve};
use std::sync::Arc;
use std::time::Instant;

const RATE: u32 = 48_000;
const BUSES: usize = 255;
const ROUTES: usize = 1024;
const SECONDS: usize = 10;

fn run(ramping: bool) -> f64 {
    let names: Vec<String> = (0..BUSES).map(|i| format!("bus-{i}")).collect();
    let (mut mixer, mut handle) = Mixer::new(MixerConfig {
        sample_rate: RATE,
        channels: 2,
        max_voices: 64,
        buses: names.clone(),
        queue: 2048,
        ..Default::default()
    })
    .unwrap();
    let ids: Vec<BusId> = names.iter().map(|n| handle.bus(n).unwrap()).collect();
    let mut settings: Vec<BusRouting> = ids
        .iter()
        .enumerate()
        .map(|(i, &b)| BusRouting {
            output: Some(ids.get(i + 1).copied().unwrap_or(BusId::MASTER)),
            ..BusRouting::new(b)
        })
        .collect();
    let mut sends = Vec::new();
    'fill: for jump in 2..BUSES {
        for from in 0..BUSES - jump {
            if BUSES + sends.len() == ROUTES {
                break 'fill;
            }
            settings[from].sends.push(BusSend {
                destination: ids[from + jump],
                gain: 0.01,
                position: if sends.len() % 2 == 0 {
                    SendPosition::PreFader
                } else {
                    SendPosition::PostFader
                },
            });
            sends.push((ids[from], ids[from + jump]));
        }
    }
    handle.set_routing(&settings).unwrap();
    let tone: Vec<f32> = (0..RATE as usize)
        .map(|i| (i as f32 * 0.0573).sin() * 0.5)
        .collect();
    let tone = Arc::new(Audio::new(vec![tone.clone(), tone], RATE).unwrap());
    for v in 0..64 {
        handle
            .play(
                tone.clone(),
                &Play {
                    bus: ids[v % (BUSES / 4)],
                    gain: 0.025,
                    looping: Loop::Whole,
                    ..Default::default()
                },
            )
            .unwrap();
    }
    mixer.render(&mut []);
    if ramping {
        let curve = match std::env::var("CURVE").as_deref() {
            Ok("linear") => FadeCurve::Linear,
            _ => FadeCurve::EqualPower,
        };
        let fade = Fade::new(SECONDS as f64, curve);
        for &(bus, destination) in &sends {
            handle.set_send_gain(bus, destination, 0.02, fade).unwrap();
        }
        for &bus in &ids {
            handle.set_bus_pan(bus, 0.5, fade).unwrap();
        }
        mixer.render(&mut []);
    }
    let mut out = vec![0.0f32; 256 * 2];
    let clock = Instant::now();
    for _ in 0..SECONDS * RATE as usize / 256 {
        mixer.render(&mut out);
    }
    clock.elapsed().as_secs_f64() / SECONDS as f64
}

fn main() {
    let (constant, ramping) = (run(false), run(true));
    println!("constant controls: {constant:.5} s per second of audio");
    println!("every send and pan ramping: {ramping:.5} s per second of audio");
}

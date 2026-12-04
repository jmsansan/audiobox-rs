//! Convolution with prepared impulse responses (#72).
#![cfg(feature = "mixer")]
use audiobox::mixer::effects::*;
use audiobox::mixer::*;
use audiobox::{Audio, ErrorCode, FadeCurve};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Count;
thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}
fn note() {
    if ENABLED.try_with(Cell::get).unwrap_or(false) {
        ALLOCS.with(|a| a.set(a.get() + 1));
    }
}
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note();
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        note();
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        note();
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        note();
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static GLOBAL: Count = Count;

const RATE: u32 = 48_000;

fn mixer(channels: usize) -> (Mixer, MixerHandle) {
    Mixer::new(MixerConfig {
        sample_rate: RATE,
        channels,
        limiter: None,
        ..Default::default()
    })
    .unwrap()
}
fn convolution(impulse: ImpulseId, mix: f32, gain_db: f32) -> Effect {
    Effect::Convolution(Convolution {
        impulse,
        mix,
        gain_db,
    })
}
/// Renders `data` (one vector per channel, then `tail` frames of silence)
/// through a master convolution with `response`, in blocks of `block` frames,
/// asserting no render allocates. Interleaved output.
fn render(response: &Audio, mix: f32, data: &[Vec<f32>], tail: usize, block: usize) -> Vec<f32> {
    let (mut m, mut h) = mixer(data.len());
    let id = h.add_impulse(response).unwrap();
    h.set_effects(BusId::MASTER, &[convolution(id, mix, 0.0)])
        .unwrap();
    h.play(Audio::new(data.to_vec(), RATE).unwrap(), &Play::default())
        .unwrap();
    let mut out = vec![0.0f32; (data[0].len() + tail) * data.len()];
    for chunk in out.chunks_mut(block * data.len()) {
        ALLOCS.with(|a| a.set(0));
        ENABLED.with(|e| e.set(true));
        m.render(chunk);
        ENABLED.with(|e| e.set(false));
        assert_eq!(ALLOCS.with(Cell::get), 0, "render allocated");
    }
    out
}
fn channel(interleaved: &[f32], c: usize, channels: usize) -> Vec<f32> {
    interleaved
        .iter()
        .skip(c)
        .step_by(channels)
        .copied()
        .collect()
}
fn noise(frames: usize, seed: u32) -> Vec<f32> {
    let mut state = seed;
    (0..frames)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state as f64 / u32::MAX as f64 - 0.5) as f32 * 0.6
        })
        .collect()
}
/// A decaying noise response of `frames`, like a small room.
fn room(frames: usize, seed: u32) -> Vec<f32> {
    noise(frames, seed)
        .iter()
        .enumerate()
        .map(|(i, &s)| s * (-(i as f32) / (frames as f32 / 6.0)).exp())
        .collect()
}
/// Direct convolution in f64.
fn direct(x: &[f32], h: &[f32], frames: usize) -> Vec<f64> {
    (0..frames)
        .map(|n| {
            (0..h.len().min(n + 1))
                .filter(|&k| n - k < x.len())
                .map(|k| h[k] as f64 * x[n - k] as f64)
                .sum()
        })
        .collect()
}
fn max_error(a: &[f32], b: &[f64]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(&a, &b)| (a as f64 - b).abs())
        .fold(0.0, f64::max)
}

#[test]
fn a_click_reproduces_the_response_with_no_latency() {
    // Lengths around the partition size, and a long room.
    for frames in [1, 255, 256, 257, 1000, 24_000] {
        let response = room(frames, frames as u32 + 1);
        let out = render(
            &Audio::new(vec![response.clone()], RATE).unwrap(),
            1.0,
            &[vec![1.0]],
            frames + 600,
            512,
        );
        for (i, (&o, &r)) in out.iter().zip(&response).enumerate() {
            assert!(
                (o - r).abs() < 1e-6,
                "{frames} frames, sample {i}: {o} vs {r}"
            );
        }
        // The tail ends with the response.
        assert!(out[frames..].iter().all(|s| s.abs() < 1e-6), "{frames}");
    }
}

#[test]
fn noise_matches_direct_convolution() {
    let response = room(3000, 7);
    let x = noise(6000, 3);
    let out = render(
        &Audio::new(vec![response.clone()], RATE).unwrap(),
        1.0,
        std::slice::from_ref(&x),
        3500,
        300,
    );
    let expected = direct(&x, &response, out.len());
    let error = max_error(&out, &expected);
    assert!(error < 1e-5, "{error}");
}

#[test]
fn mix_and_gain_blend_dry_and_wet() {
    let response = room(700, 11);
    let x = noise(4000, 5);
    let (mut m, mut h) = mixer(1);
    let id = h
        .add_impulse(&Audio::new(vec![response.clone()], RATE).unwrap())
        .unwrap();
    h.set_effects(BusId::MASTER, &[convolution(id, 0.25, 6.0)])
        .unwrap();
    h.play(Audio::new(vec![x.clone()], RATE).unwrap(), &Play::default())
        .unwrap();
    let mut out = vec![0.0f32; 4000];
    m.render(&mut out);
    let wet = direct(&x, &response, 4000);
    let gain = 10f64.powf(6.0 / 20.0);
    let expected: Vec<f64> = (0..4000)
        .map(|n| x[n] as f64 * 0.75 + wet[n] * gain * 0.25)
        .collect();
    let error = max_error(&out, &expected);
    assert!(error < 1e-5, "{error}");
}

#[test]
fn mono_and_per_channel_responses_on_a_stereo_mixer() {
    let mut left = room(900, 21);
    left.resize(1300, 0.0);
    let right = room(1300, 22);
    let x = [noise(3000, 1), noise(3000, 2)];
    // A mono response convolves both channels.
    let mono = Audio::new(vec![left.clone()], RATE).unwrap();
    let out = render(&mono, 1.0, &x, 1500, 512);
    for (c, x) in x.iter().enumerate() {
        let expected = direct(x, &left, 4500);
        let error = max_error(&channel(&out, c, 2), &expected);
        assert!(error < 1e-5, "mono response, channel {c}: {error}");
    }
    // A stereo response convolves each channel with its own.
    let stereo = Audio::new(vec![left.clone(), right.clone()], RATE).unwrap();
    let out = render(&stereo, 1.0, &x, 1500, 512);
    for (c, response) in [(0, &left), (1, &right)] {
        let expected = direct(&x[c], response, 4500);
        let error = max_error(&channel(&out, c, 2), &expected);
        assert!(error < 1e-5, "stereo response, channel {c}: {error}");
    }
}

#[test]
fn block_sizes_do_not_change_the_output() {
    let response = Audio::new(vec![room(5000, 9)], RATE).unwrap();
    let x = [noise(8000, 4)];
    let whole = render(&response, 0.6, &x, 6000, 14_000);
    for block in [1, 7, 128, 256, 333, 1024] {
        let chunked = render(&response, 0.6, &x, 6000, block);
        assert_eq!(whole, chunked, "block {block}");
    }
}

#[test]
fn mix_and_gain_ramp_with_set_effect() {
    let taps = room(600, 13);
    let response = Audio::new(vec![taps.clone()], RATE).unwrap();
    let x = noise(9600, 8);
    let run = |block: usize| {
        let (mut m, mut h) = mixer(1);
        let id = h.add_impulse(&response).unwrap();
        h.set_effects(BusId::MASTER, &[convolution(id, 0.0, 0.0)])
            .unwrap();
        h.play(Audio::new(vec![x.clone()], RATE).unwrap(), &Play::default())
            .unwrap();
        let mut out = vec![0.0f32; 9600];
        m.render(&mut out[..2400]);
        h.set_effect(
            BusId::MASTER,
            0,
            convolution(id, 1.0, -6.0),
            Fade {
                seconds: 0.05,
                curve: FadeCurve::Linear,
            },
        )
        .unwrap();
        for chunk in out[2400..].chunks_mut(block) {
            m.render(chunk);
        }
        out
    };
    let whole = run(7200);
    assert_eq!(whole, run(100));
    // Dry before the ramp, wet at -6 dB after it.
    assert_eq!(&whole[..2400], &x[..2400]);
    let wet = direct(&x, &taps, 9600);
    let gain = 10f64.powf(-6.0 / 20.0);
    let after: Vec<f64> = wet[4800..].iter().map(|w| w * gain).collect();
    let error = max_error(&whole[4800..], &after);
    assert!(error < 1e-5, "{error}");
}

#[test]
fn invalid_responses_and_settings_are_rejected() {
    let (_m, mut h) = mixer(2);
    let long = vec![0.1f32; MAX_IMPULSE_SECONDS as usize * RATE as usize + 1];
    for response in [
        Audio::new(vec![long], RATE).unwrap(),
        Audio::new(vec![vec![0.5; 10]], 44_100).unwrap(),
        Audio::new(vec![vec![0.5; 10]; 3], RATE).unwrap(),
    ] {
        let error = h.add_impulse(&response).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }
    if let Ok(empty) = Audio::new(vec![vec![]], RATE) {
        let error = h.add_impulse(&empty).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }
    // The longest response is accepted.
    let longest = vec![0.0f32; MAX_IMPULSE_SECONDS as usize * RATE as usize];
    let id = h
        .add_impulse(&Audio::new(vec![longest], RATE).unwrap())
        .unwrap();
    for effect in [
        convolution(id, 1.1, 0.0),
        convolution(id, -0.1, 0.0),
        convolution(id, 0.5, 25.0),
        convolution(id, 0.5, f32::NAN),
    ] {
        let error = h.set_effects(BusId::MASTER, &[effect]).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{effect:?}");
    }
    // Ids from another handle are refused, even with an index in range here.
    let (_m, mut other) = mixer(2);
    let small = Audio::new(vec![vec![1.0]], RATE).unwrap();
    let foreign = other.add_impulse(&small).unwrap();
    for result in [
        h.set_effects(BusId::MASTER, &[convolution(foreign, 1.0, 0.0)]),
        h.set_effect(
            BusId::MASTER,
            0,
            convolution(foreign, 1.0, 0.0),
            Fade::default(),
        ),
    ] {
        assert_eq!(result.unwrap_err().code, ErrorCode::InvalidArgument);
    }
    // A handle holds a bounded number of responses.
    for _ in 1..MAX_IMPULSES {
        h.add_impulse(&small).unwrap();
    }
    assert!(h.add_impulse(&small).is_err());
}

#[test]
fn changing_the_impulse_needs_a_new_chain() {
    let (mut m, mut h) = mixer(1);
    let a = h
        .add_impulse(&Audio::new(vec![vec![1.0]], RATE).unwrap())
        .unwrap();
    let b = h
        .add_impulse(&Audio::new(vec![vec![0.0, 1.0]], RATE).unwrap())
        .unwrap();
    h.set_effects(BusId::MASTER, &[convolution(a, 1.0, 0.0)])
        .unwrap();
    let mut out = vec![0.0; 256];
    m.render(&mut out);
    h.set_effect(BusId::MASTER, 0, convolution(b, 1.0, 0.0), Fade::default())
        .unwrap();
    m.render(&mut out);
    let events: Vec<_> = std::iter::from_fn(|| h.poll_event()).collect();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, MixerEvent::EffectsRejected(..))),
        "{events:?}"
    );
    // A new chain with the other response applies, from silent history.
    h.set_effects(BusId::MASTER, &[convolution(b, 1.0, 0.0)])
        .unwrap();
    h.play(Audio::new(vec![vec![1.0]], RATE).unwrap(), &Play::default())
        .unwrap();
    let mut out = vec![0.0; 4];
    m.render(&mut out);
    assert_eq!(out, [0.0, 1.0, 0.0, 0.0]);
}

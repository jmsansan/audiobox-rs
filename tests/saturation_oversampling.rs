//! Oversampled saturation (#71): alias reduction, transfer, alignment, extremes,
//! determinism and preparation.
#![cfg(feature = "mixer")]
use audiobox::mixer::effects::*;
use audiobox::mixer::*;
use audiobox::{Audio, ErrorCode};
use std::f64::consts::TAU;

const RATE: u32 = 48_000;
const LATENCY: usize = SATURATION_OVERSAMPLE_LATENCY;

fn saturation(drive_db: f32, mix: f32, oversample: u8) -> Saturation {
    Saturation {
        drive_db,
        output_db: 0.0,
        mix,
        oversample,
    }
}

fn process(input: &[f32], effect: Saturation, chunk: usize) -> Vec<f32> {
    let (mut m, mut h) = Mixer::new(MixerConfig {
        sample_rate: RATE,
        channels: 1,
        ..Default::default()
    })
    .unwrap();
    h.set_effects(BusId::MASTER, &[Effect::Saturation(effect)])
        .unwrap();
    h.play(
        Audio::new(vec![input.to_vec()], RATE).unwrap(),
        &Play::default(),
    )
    .unwrap();
    let mut out = vec![0.0; input.len() + LATENCY + 200];
    for part in out.chunks_mut(chunk) {
        m.render(part);
    }
    out
}

fn sine(hz: f64, amplitude: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|n| ((TAU * hz * n as f64 / RATE as f64).sin() * amplitude) as f32)
        .collect()
}

/// Share of a one-second window's power that is neither DC nor an in-band
/// harmonic of `hz`, in dB. With integer `hz` every harmonic falls on a bin.
fn alias_db(out: &[f32], hz: u32) -> f64 {
    let n = RATE as usize;
    let window = &out[n / 10..n / 10 + n];
    let total: f64 = window.iter().map(|&v| v as f64 * v as f64).sum::<f64>() / n as f64;
    let power = |f: u32| {
        let (re, im) = window
            .iter()
            .enumerate()
            .fold((0.0, 0.0), |(re, im), (i, &v)| {
                let phase = TAU * f as f64 * i as f64 / n as f64;
                (re + v as f64 * phase.cos(), im + v as f64 * phase.sin())
            });
        2.0 * (re * re + im * im) / (n as f64 * n as f64)
    };
    let mean = window.iter().map(|&v| v as f64).sum::<f64>() / n as f64;
    let harmonics: f64 = (1..)
        .map(|k| k * hz)
        .take_while(|&f| f < RATE / 2)
        .map(power)
        .sum();
    10.0 * ((total - harmonics - mean * mean).max(1e-30) / total).log10()
}

#[test]
fn oversampling_reduces_alias_energy() {
    let mut report = Vec::new();
    for hz in [2_999, 7_001, 11_003] {
        let input = sine(hz as f64, 0.5, RATE as usize * 6 / 5);
        let plain = alias_db(&process(&input, saturation(18.0, 1.0, 1), 512), hz);
        let twice = alias_db(&process(&input, saturation(18.0, 1.0, 2), 512), hz);
        let four = alias_db(&process(&input, saturation(18.0, 1.0, 4), 512), hz);
        report.push((hz, plain, twice, four));
    }
    println!("{report:?}");
    for (hz, plain, twice, four) in report {
        assert!(twice < plain - 8.0, "{hz}: {plain} {twice}");
        assert!(four < plain - 30.0, "{hz}: {plain} {four}");
    }
}

#[test]
fn small_signals_follow_the_curve_after_the_latency() {
    for factor in [2, 4] {
        let input = sine(200.0, 0.3, 9_600);
        let out = process(&input, saturation(0.0, 1.0, factor), 777);
        for i in 0..input.len() {
            let v = input[i] as f64;
            let expected = v - v * v * v / 3.0;
            let error = (out[i + LATENCY] as f64 - expected).abs();
            assert!(error < 2e-4, "{factor}x frame {i}: {error}");
        }
        // Nothing comes out before the latency.
        assert!(out[..LATENCY].iter().all(|&v| v.abs() < 1e-3));
    }
}

#[test]
fn dry_path_is_aligned_with_the_wet_path() {
    let input = sine(440.0, 0.5, 4_800);
    let dry = process(&input, saturation(12.0, 0.0, 4), 300);
    assert!(dry[..LATENCY].iter().all(|&v| v == 0.0));
    assert_eq!(&dry[LATENCY..LATENCY + input.len()], &input[..]);
    // A half blend of an almost linear curve lines up without comb filtering.
    let half = process(&input, saturation(-0.0, 0.5, 2), 300);
    let wet = process(&input, saturation(-0.0, 1.0, 2), 300);
    for i in 0..input.len() {
        let expected = 0.5 * input[i] as f64 + 0.5 * wet[i + LATENCY] as f64;
        assert!((half[i + LATENCY] as f64 - expected).abs() < 1e-6);
    }
    assert_eq!(saturation(0.0, 1.0, 1).latency_frames(), 0);
    assert_eq!(saturation(0.0, 1.0, 4).latency_frames(), 40);
}

#[test]
fn extremes_stay_finite_and_tails_end() {
    let mut input = vec![0.0f32; 2_000];
    for (i, v) in input.iter_mut().enumerate().take(1_000) {
        *v = if i % 2 == 0 { 1e30 } else { -1e30 };
    }
    for factor in [2, 4] {
        let out = process(&input, saturation(36.0, 1.0, factor), 256);
        assert!(
            out.iter().all(|v| v.is_finite() && v.abs() < 1.5),
            "{factor}"
        );
        // Once the input is silent, the filters empty after the latency.
        assert!(out[1_000 + 2 * LATENCY + 2..].iter().all(|&v| v == 0.0));
    }
}

#[test]
fn chunking_does_not_change_the_output() {
    let input = sine(5_000.0, 0.8, 9_000);
    let effect = saturation(24.0, 0.7, 4);
    let whole = process(&input, effect, usize::MAX >> 1);
    assert_eq!(whole, process(&input, effect, 1));
    assert_eq!(whole, process(&input, effect, 333));
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for v in &whole {
        for byte in v.to_bits().to_le_bytes() {
            hash = (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    assert_eq!(hash, 0x618d_4aed_f5a3_6fc8, "{hash:#018x}");
}

#[test]
fn factor_is_prepared_and_validated() {
    let (mut m, mut h) = Mixer::new(MixerConfig {
        sample_rate: RATE,
        channels: 2,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        h.set_effects(
            BusId::MASTER,
            &[Effect::Saturation(saturation(6.0, 1.0, 3))]
        )
        .unwrap_err()
        .code,
        ErrorCode::InvalidArgument
    );
    h.set_effects(
        BusId::MASTER,
        &[Effect::Saturation(saturation(6.0, 1.0, 2))],
    )
    .unwrap();
    m.render(&mut [0.0; 64]);
    while h.poll_event().is_some() {}
    // Drive and mix ramp on the prepared filters; the factor cannot change.
    h.set_effect(
        BusId::MASTER,
        0,
        Effect::Saturation(saturation(12.0, 0.5, 2)),
        Fade::NONE,
    )
    .unwrap();
    m.render(&mut [0.0; 64]);
    assert_eq!(h.poll_event(), None);
    h.set_effect(
        BusId::MASTER,
        0,
        Effect::Saturation(saturation(12.0, 0.5, 4)),
        Fade::NONE,
    )
    .unwrap();
    m.render(&mut [0.0; 64]);
    assert_eq!(
        h.poll_event(),
        Some(MixerEvent::EffectsRejected(
            BusId::MASTER,
            ErrorCode::InvalidArgument
        ))
    );
}

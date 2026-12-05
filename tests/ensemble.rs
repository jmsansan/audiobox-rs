//! The three-phase ensemble effect (#132).
#![cfg(feature = "mixer")]
use audiobox::Audio;
use audiobox::mixer::effects::*;
use audiobox::mixer::*;
use std::f64::consts::TAU;

const RATE: u32 = 48_000;

fn mixer(rate: u32, channels: usize) -> (Mixer, MixerHandle) {
    Mixer::new(MixerConfig {
        sample_rate: rate,
        channels,
        ..Default::default()
    })
    .unwrap()
}
fn process(data: Vec<Vec<f32>>, effect: Effect, frames: usize, rate: u32) -> Vec<f32> {
    let (mut m, mut h) = mixer(rate, data.len());
    h.set_effects(BusId::MASTER, &[effect]).unwrap();
    h.play(Audio::new(data, rate).unwrap(), &Play::default())
        .unwrap();
    let mut out = vec![0.0; frames * m.channels()];
    m.render(&mut out);
    out
}
fn sine(hz: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|n| (TAU * hz * n as f64 / RATE as f64).sin() as f32 * 0.2)
        .collect()
}
/// Amplitude of `hz` in channel `c` of interleaved stereo `s`, over `len`
/// frames from `start`.
fn magnitude(s: &[f32], c: usize, hz: f64, start: usize, len: usize) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for n in start..start + len {
        let p = TAU * hz * n as f64 / RATE as f64;
        re += s[2 * n + c] as f64 * p.cos();
        im += s[2 * n + c] as f64 * p.sin();
    }
    2.0 * (re * re + im * im).sqrt() / len as f64
}
/// The Bessel function of the first kind, by its power series.
fn bessel(n: u32, x: f64) -> f64 {
    let mut term = (x / 2.0).powi(n as i32) / (1..=n).map(f64::from).product::<f64>();
    let mut sum = 0.0;
    for k in 0..40 {
        sum += term;
        let k = k as f64;
        term *= -(x * x / 4.0) / ((k + 1.0) * (k + 1.0 + n as f64));
    }
    sum
}
fn hash(s: &[f32]) -> u64 {
    s.iter().fold(0xcbf29ce484222325u64, |h, x| {
        (h ^ x.to_bits() as u64).wrapping_mul(0x100000001b3)
    })
}

#[test]
fn each_modulation_has_its_designed_rate_and_depth() {
    // A tap delayed by d + D sin(2 pi r t) phase-modulates a sine at f with
    // index beta = 2 pi f D. Three taps a third of a cycle apart cancel every
    // sideband but the multiples of three: the carrier keeps J0(beta) and the
    // nearest sidebands, at f +- 3r, J3(beta).
    let f = 1000.0;
    for (slow, fast, r) in [(true, false, 2.5), (false, true, 5.0)] {
        let depth_ms = 0.24;
        let effect = Effect::Ensemble(Ensemble {
            slow_rate: ModulationRate::Hertz(if slow { r } else { 0.0 }),
            slow_depth_ms: if slow { depth_ms } else { 0.0 },
            fast_rate: ModulationRate::Hertz(if fast { r } else { 0.0 }),
            fast_depth_ms: if fast { depth_ms } else { 0.0 },
            delay_ms: 10.0,
            mix: 1.0,
        });
        let input = sine(f, 48_000);
        let out = process(vec![input.clone(), input], effect, 48_000, RATE);
        let beta = TAU * f * depth_ms as f64 / 1000.0;
        let (start, len) = (4800, 38_400);
        for c in 0..2 {
            let carrier = magnitude(&out, c, f, start, len) / 0.2;
            assert!(
                (carrier - bessel(0, beta)).abs() < 0.01,
                "{c} {r}: {carrier}"
            );
            for side in [f - 3.0 * r, f + 3.0 * r] {
                let got = magnitude(&out, c, side, start, len) / 0.2;
                assert!((got - bessel(3, beta)).abs() < 0.005, "{c} {side}: {got}");
            }
            // The first sidebands cancel between the taps.
            for side in [f - r, f + r, f - 2.0 * r, f + 2.0 * r] {
                let got = magnitude(&out, c, side, start, len) / 0.2;
                assert!(got < 0.003, "{c} {side}: {got}");
            }
        }
    }
}

#[test]
fn the_taps_average_to_the_centre_delay() {
    // On a ramp, linear interpolation is exact, and the three taps' offsets
    // sum to zero: the wet signal is the ramp delayed by the centre delay.
    let frames = 4800;
    let ramp: Vec<f32> = (0..frames).map(|n| n as f32 / frames as f32).collect();
    let effect = Effect::Ensemble(Ensemble {
        slow_depth_ms: 3.0,
        fast_depth_ms: 0.5,
        delay_ms: 10.0,
        mix: 1.0,
        ..Default::default()
    });
    let out = process(vec![ramp.clone(), ramp], effect, frames, RATE);
    for n in 1000..frames {
        let want = (n - 480) as f64 / frames as f64;
        for c in 0..2 {
            let got = out[2 * n + c] as f64;
            assert!((got - want).abs() < 1e-6, "{n} {c}: {got} vs {want}");
        }
    }
}

#[test]
fn the_channels_differ_and_mix_blends() {
    let input = sine(440.0, 24_000);
    let wet = process(
        vec![input.clone(), input.clone()],
        Effect::Ensemble(Ensemble {
            mix: 1.0,
            ..Default::default()
        }),
        24_000,
        RATE,
    );
    let difference: f64 = wet
        .chunks_exact(2)
        .map(|p| (p[0] as f64 - p[1] as f64).abs())
        .sum::<f64>();
    assert!(difference > 1.0, "{difference}");
    // Mix 0 is the dry input exactly.
    let dry = process(
        vec![input.clone(), input.clone()],
        Effect::Ensemble(Ensemble {
            mix: 0.0,
            ..Default::default()
        }),
        24_000,
        RATE,
    );
    for (n, p) in dry.chunks_exact(2).enumerate() {
        assert_eq!(p[0], input[n]);
    }
    // Mono uses the left channel's taps.
    let mono = process(
        vec![input.clone()],
        Effect::Ensemble(Ensemble::default()),
        24_000,
        RATE,
    );
    let stereo = process(
        vec![input.clone(), input],
        Effect::Ensemble(Ensemble::default()),
        24_000,
        RATE,
    );
    for (n, &v) in mono.iter().enumerate() {
        assert!((v - stereo[2 * n]).abs() < 1e-6, "{n}");
    }
}

#[test]
fn modulation_is_click_bounded_and_ramps_stay_finite() {
    // The output can step no further between samples than the input sine
    // scaled by the fastest read-head speed.
    let effect = Ensemble {
        slow_rate: ModulationRate::Hertz(20.0),
        slow_depth_ms: 10.0,
        fast_rate: ModulationRate::Hertz(20.0),
        fast_depth_ms: 5.0,
        delay_ms: 20.0,
        mix: 1.0,
    };
    let out = process(
        vec![sine(1000.0, 48_000)],
        Effect::Ensemble(effect),
        48_000,
        RATE,
    );
    let input_step = 0.2 * TAU * 1000.0 / RATE as f64;
    let speed = TAU * (20.0 * 0.010 + 20.0 * 0.005);
    let largest = out
        .windows(2)
        .map(|w| (w[1] - w[0]).abs() as f64)
        .fold(0.0, f64::max);
    assert!(largest <= input_step * (1.0 + speed) * 1.01, "{largest}");
    // Ramping between extremes keeps the taps inside the prepared buffer,
    // and the update applies.
    let ramped = |update: bool| {
        let (mut m, mut h) = mixer(RATE, 2);
        h.set_effects(BusId::MASTER, &[Effect::Ensemble(effect)])
            .unwrap();
        let input = sine(211.0, 40_000);
        h.play(
            Audio::new(vec![input.clone(), input], RATE).unwrap(),
            &Play::default(),
        )
        .unwrap();
        if update {
            h.at(100)
                .set_effect(
                    BusId::MASTER,
                    0,
                    Effect::Ensemble(Ensemble {
                        slow_depth_ms: 0.0,
                        fast_depth_ms: 19.0,
                        delay_ms: 20.0,
                        ..effect
                    }),
                    Fade::new(0.3, audiobox::FadeCurve::EqualPower),
                )
                .unwrap();
        }
        let mut out = vec![0.0; 80_000];
        m.render(&mut out);
        while let Some(event) = h.poll_event() {
            assert!(
                !matches!(event, MixerEvent::EffectsRejected(..)),
                "{event:?}"
            );
        }
        out
    };
    let (moved, still) = (ramped(true), ramped(false));
    assert!(moved.iter().all(|v| v.is_finite() && v.abs() < 1.0));
    assert_eq!(moved[..200], still[..200]);
    assert_ne!(moved[40_000..], still[40_000..]);
}

#[test]
fn invalid_settings_are_errors() {
    let (_m, mut h) = mixer(RATE, 2);
    for effect in [
        Ensemble {
            delay_ms: 39.0,
            slow_depth_ms: 2.0,
            ..Default::default()
        },
        Ensemble {
            delay_ms: 2.0,
            slow_depth_ms: 2.0,
            ..Default::default()
        },
        Ensemble {
            fast_depth_ms: -1.0,
            ..Default::default()
        },
        Ensemble {
            fast_rate: ModulationRate::Hertz(21.0),
            ..Default::default()
        },
        Ensemble {
            slow_rate: ModulationRate::Hertz(f64::NAN),
            ..Default::default()
        },
        // Only the fast depth crosses the lower or upper bound.
        Ensemble {
            delay_ms: 1.5,
            slow_depth_ms: 0.5,
            fast_depth_ms: 1.0,
            ..Default::default()
        },
        Ensemble {
            delay_ms: 38.0,
            slow_depth_ms: 1.0,
            fast_depth_ms: 1.5,
            ..Default::default()
        },
        Ensemble {
            mix: 1.5,
            ..Default::default()
        },
        Ensemble {
            delay_ms: f32::INFINITY,
            ..Default::default()
        },
    ] {
        assert!(
            h.set_effects(BusId::MASTER, &[Effect::Ensemble(effect)])
                .is_err(),
            "{effect:?}"
        );
    }
    h.set_effects(BusId::MASTER, &[Effect::Ensemble(Ensemble::default())])
        .unwrap();
    // The upper bound itself is accepted.
    for (delay_ms, slow_depth_ms, fast_depth_ms) in [(30.0, 5.0, 5.0), (25.0, 10.0, 5.0)] {
        h.set_effects(
            BusId::MASTER,
            &[Effect::Ensemble(Ensemble {
                delay_ms,
                slow_depth_ms,
                fast_depth_ms,
                ..Default::default()
            })],
        )
        .unwrap();
    }
}

#[test]
fn renders_are_chunk_independent_and_pinned() {
    let render = |chunk: usize| {
        let (mut m, mut h) = mixer(RATE, 2);
        h.set_effects(BusId::MASTER, &[Effect::Ensemble(Ensemble::default())])
            .unwrap();
        // A rate and depth ramp mid-render, and a paused stretch.
        h.at(12_000)
            .set_effect(
                BusId::MASTER,
                0,
                Effect::Ensemble(Ensemble {
                    slow_rate: ModulationRate::Hertz(1.5),
                    fast_depth_ms: 0.6,
                    ..Default::default()
                }),
                Fade::linear(0.1),
            )
            .unwrap();
        h.at(30_000)
            .pause_bus(BusId::MASTER, Fade::linear(0.01))
            .unwrap();
        h.at(36_000)
            .resume_bus(BusId::MASTER, Fade::linear(0.01))
            .unwrap();
        let saw: Vec<f32> = (0..48_000)
            .map(|n| ((n as f64 * 220.0 / RATE as f64).fract() * 0.4 - 0.2) as f32)
            .collect();
        h.play(
            Audio::new(vec![saw.clone(), saw], RATE).unwrap(),
            &Play::default(),
        )
        .unwrap();
        let mut out = vec![0.0; 96_000];
        for block in out.chunks_mut(chunk * 2) {
            m.render(block);
        }
        out
    };
    let whole = render(48_000);
    assert_eq!(whole, render(37));
    assert_eq!(hash(&whole), PINNED);
}
const PINNED: u64 = 11315125404984541522;

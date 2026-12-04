//! Parametric bus EQ bands: design, offline agreement, ramps and chunking.
#![cfg(feature = "mixer")]
use audiobox::mixer::effects::*;
use audiobox::mixer::*;
use audiobox::{Audio, ErrorCode, FadeCurve, FilterOptions, FilterType};
use std::f64::consts::TAU;

fn mixer(rate: u32, channels: usize) -> (Mixer, MixerHandle) {
    Mixer::new(MixerConfig {
        sample_rate: rate,
        channels,
        limiter: None,
        ..Default::default()
    })
    .unwrap()
}
fn band(shape: EqShape, frequency_hz: f32, q: f32, gain_db: f32) -> Effect {
    Effect::Eq(EqBand {
        shape,
        frequency_hz,
        q,
        gain_db,
    })
}
fn noise(frames: usize, seed: u32) -> Vec<f32> {
    let mut state = seed;
    (0..frames)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state as f32 / u32::MAX as f32 - 0.5) * 0.25
        })
        .collect()
}
fn render(effects: &[Effect], data: &[f32], rate: u32) -> Vec<f32> {
    let (mut m, mut h) = mixer(rate, 1);
    h.set_effects(BusId::MASTER, effects).unwrap();
    h.play(
        Audio::new(vec![data.to_vec()], rate).unwrap(),
        &Play::default(),
    )
    .unwrap();
    let mut out = vec![0.0f32; data.len()];
    m.render(&mut out);
    out
}
fn measured_gain(effect: Effect, hz: f64, rate: u32) -> f64 {
    let frames = rate as usize;
    let data: Vec<f32> = (0..frames)
        .map(|i| (0.25 * (TAU * hz * i as f64 / rate as f64).sin()) as f32)
        .collect();
    let out = render(&[effect], &data, rate);
    let start = frames / 2;
    let (mut s, mut c) = (0.0, 0.0);
    for (i, &v) in out.iter().enumerate().skip(start) {
        let phase = TAU * hz * i as f64 / rate as f64;
        s += v as f64 * phase.sin();
        c += v as f64 * phase.cos();
    }
    (s * s + c * c).sqrt() * 2.0 / (frames - start) as f64 / 0.25
}
/// The audio-EQ-cookbook magnitude at `hz`.
fn designed_gain(shape: EqShape, f0: f64, q: f64, gain_db: f64, hz: f64, rate: u32) -> f64 {
    let w0 = TAU * f0 / rate as f64;
    let (s, c) = w0.sin_cos();
    let alpha = s / (2.0 * q);
    let a = 10f64.powf(gain_db / 40.0);
    let beta = 2.0 * a.sqrt() * alpha;
    let (b0, b1, b2, a0, a1, a2) = match shape {
        EqShape::Peaking => (
            1.0 + alpha * a,
            -2.0 * c,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * c,
            1.0 - alpha / a,
        ),
        EqShape::LowShelf => (
            a * ((a + 1.0) - (a - 1.0) * c + beta),
            2.0 * a * ((a - 1.0) - (a + 1.0) * c),
            a * ((a + 1.0) - (a - 1.0) * c - beta),
            (a + 1.0) + (a - 1.0) * c + beta,
            -2.0 * ((a - 1.0) + (a + 1.0) * c),
            (a + 1.0) + (a - 1.0) * c - beta,
        ),
        EqShape::HighShelf => (
            a * ((a + 1.0) + (a - 1.0) * c + beta),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - beta),
            (a + 1.0) - (a - 1.0) * c + beta,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - beta,
        ),
    };
    let w = TAU * hz / rate as f64;
    let response = |p0: f64, p1: f64, p2: f64| {
        let re = p0 + p1 * w.cos() + p2 * (2.0 * w).cos();
        let im = -(p1 * w.sin() + p2 * (2.0 * w).sin());
        (re * re + im * im).sqrt()
    };
    response(b0, b1, b2) / response(a0, a1, a2)
}
fn db(g: f64) -> f64 {
    20.0 * g.log10()
}
const SHAPES: [EqShape; 3] = [EqShape::Peaking, EqShape::LowShelf, EqShape::HighShelf];

#[test]
fn responses_match_the_cookbook_across_rates() {
    for rate in [44_100, 48_000, 96_000] {
        for shape in SHAPES {
            for (f0, q, gain) in [
                (100.0, std::f64::consts::FRAC_1_SQRT_2, 9.0),
                (1000.0, 4.0, -12.0),
                (6000.0, 0.3, 24.0),
                (2500.0, 18.0, -24.0),
            ] {
                for ratio in [0.25, 0.7, 1.0, 1.4, 4.0] {
                    let hz = f0 * ratio;
                    if hz >= rate as f64 * 0.45 {
                        continue;
                    }
                    let want = designed_gain(shape, f0, q, gain, hz, rate);
                    let got =
                        measured_gain(band(shape, f0 as f32, q as f32, gain as f32), hz, rate);
                    assert!(
                        (db(got) - db(want)).abs() < 0.05,
                        "{rate} {shape:?} f0 {f0} q {q} gain {gain} at {hz}: {} dB, designed {} dB",
                        db(got),
                        db(want)
                    );
                }
            }
        }
    }
}

#[test]
fn centre_gains_and_shelf_plateaus() {
    let rate = 48_000;
    for gain in [-24.0f32, -6.0, 6.0, 24.0] {
        for q in [0.5f32, 2.0, 10.0] {
            let at = db(measured_gain(
                band(EqShape::Peaking, 1000.0, q, gain),
                1000.0,
                rate,
            ));
            assert!(
                (at - gain as f64).abs() < 0.02,
                "bell q {q} gain {gain}: {at} dB"
            );
        }
        let half = gain as f64 / 2.0;
        let low = band(
            EqShape::LowShelf,
            500.0,
            std::f32::consts::FRAC_1_SQRT_2,
            gain,
        );
        assert!((db(measured_gain(low, 500.0, rate)) - half).abs() < 0.02);
        assert!((db(measured_gain(low, 30.0, rate)) - gain as f64).abs() < 0.1);
        assert!(db(measured_gain(low, 10_000.0, rate)).abs() < 0.05);
        let high = band(
            EqShape::HighShelf,
            4000.0,
            std::f32::consts::FRAC_1_SQRT_2,
            gain,
        );
        assert!((db(measured_gain(high, 4000.0, rate)) - half).abs() < 0.02);
        assert!((db(measured_gain(high, 20_000.0, rate)) - gain as f64).abs() < 0.1);
        assert!(db(measured_gain(high, 100.0, rate)).abs() < 0.05);
    }
    // 0 dB passes the signal unchanged.
    let data = noise(4800, 7);
    for shape in SHAPES {
        assert_eq!(render(&[band(shape, 1000.0, 2.0, 0.0)], &data, rate), data);
    }
}

#[test]
fn static_bands_agree_with_offline_filtering() {
    for rate in [44_100, 48_000] {
        let data = noise(rate as usize / 2, 0x1234_5678);
        let audio = Audio::new(vec![data.clone()], rate).unwrap();
        for (shape, kind) in [
            (EqShape::Peaking, FilterType::Peaking),
            (EqShape::LowShelf, FilterType::Lowshelf),
            (EqShape::HighShelf, FilterType::Highshelf),
        ] {
            for (f0, q, gain) in [
                (250.0, std::f64::consts::FRAC_1_SQRT_2, 6.0),
                (3000.0, 5.0, -15.0),
                (12_000.0, 0.4, 18.0),
            ] {
                let offline = audio
                    .filter(FilterOptions {
                        kind,
                        frequency: f0,
                        q,
                        gain_db: gain,
                    })
                    .unwrap();
                let offline = offline.channel_data(0).unwrap();
                let live = render(
                    &[band(shape, f0 as f32, q as f32, gain as f32)],
                    &data,
                    rate,
                );
                let worst = live
                    .iter()
                    .zip(offline)
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0f32, f32::max);
                assert!(
                    worst < 1e-5,
                    "{rate} {shape:?} {f0} {q} {gain}: worst {worst}"
                );
            }
        }
    }
}

fn ramp_render(rate: u32, chunk: usize, frames: usize, shape: EqShape) -> Vec<f32> {
    let (mut m, mut h) = mixer(rate, 2);
    h.set_effects(
        BusId::MASTER,
        &[
            band(shape, 10.0, 18.0, 24.0),
            band(EqShape::Peaking, 3000.0, 0.1, -24.0),
        ],
    )
    .unwrap();
    h.play(
        Audio::new(vec![noise(frames, 99)], rate).unwrap(),
        &Play::default(),
    )
    .unwrap();
    // Alternate fast (100 frames) and slow (3000 frames) ramps between the bounds.
    let mut at = 0u64;
    let mut step = 0;
    while (at as usize) < frames {
        let len = if step % 2 == 0 { 100 } else { 3000 };
        let top = step % 2 == 0;
        let (hz, q, gain) = if top {
            (rate as f32 * 0.449, 0.1, -24.0)
        } else {
            (10.0, 18.0, 24.0)
        };
        let curve = [
            FadeCurve::Linear,
            FadeCurve::EqualPower,
            FadeCurve::Exponential,
        ][step % 3];
        let fade = Fade {
            seconds: len as f64 / rate as f64,
            curve,
        };
        h.at(at)
            .set_effect(BusId::MASTER, 0, band(shape, hz, q, gain), fade)
            .unwrap();
        h.at(at)
            .set_effect(
                BusId::MASTER,
                1,
                band(EqShape::Peaking, hz, 18.1 - q, -gain),
                fade,
            )
            .unwrap();
        at += len + 400;
        step += 1;
    }
    let mut out = vec![0.0f32; frames * 2];
    for block in out.chunks_mut(chunk * 2) {
        m.render(block);
    }
    out
}

#[test]
fn ramps_stay_finite_bounded_and_chunk_independent() {
    for rate in [44_100, 96_000] {
        for shape in SHAPES {
            let frames = 20_000;
            let whole = ramp_render(rate, frames, frames, shape);
            for chunk in [1, 37, 480] {
                assert_eq!(
                    whole,
                    ramp_render(rate, chunk, frames, shape),
                    "{shape:?} chunk {chunk} at {rate}"
                );
            }
            assert!(whole.iter().all(|v| v.is_finite()));
            let peak = whole.iter().fold(0.0f32, |a, v| a.max(v.abs()));
            // Two bands of up to +24 dB each on noise peaking at 0.125.
            assert!(
                peak < 0.125 * 2.0 * 15.85 * 15.85,
                "{shape:?} peak {peak} at {rate}"
            );
        }
    }
}

#[test]
fn deterministic_fixture() {
    let out = ramp_render(48_000, 128, 12_000, EqShape::HighShelf);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for v in &out {
        for b in v.to_bits().to_le_bytes() {
            hash = (hash ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    assert_eq!(
        hash, 0x6876_8b79_1d2e_b01d,
        "update the fixture hash: {hash:#x}"
    );
}

#[test]
fn validation_and_structural_updates() {
    let (mut m, mut h) = mixer(48_000, 1);
    for bad in [
        band(EqShape::Peaking, 9.0, 1.0, 0.0),
        band(EqShape::Peaking, 21_601.0, 1.0, 0.0),
        band(EqShape::Peaking, 1000.0, 0.09, 0.0),
        band(EqShape::Peaking, 1000.0, 18.5, 0.0),
        band(EqShape::Peaking, 1000.0, 1.0, 24.5),
        band(EqShape::Peaking, 1000.0, 1.0, f32::NAN),
    ] {
        let err = h.set_effects(BusId::MASTER, &[bad]).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
    }
    h.set_effects(BusId::MASTER, &[band(EqShape::Peaking, 1000.0, 1.0, 3.0)])
        .unwrap();
    for other in [
        band(EqShape::LowShelf, 1000.0, 1.0, 3.0),
        Effect::LowPass { cutoff_hz: 1000.0 },
    ] {
        h.set_effect(BusId::MASTER, 0, other, Fade::default())
            .unwrap();
        m.render(&mut [0.0; 64]);
        assert!(
            std::iter::from_fn(|| h.poll_event())
                .any(|e| matches!(e, MixerEvent::EffectsRejected(..))),
            "{other:?}"
        );
    }
    h.set_effect(
        BusId::MASTER,
        0,
        band(EqShape::Peaking, 200.0, 8.0, -9.0),
        Fade::default(),
    )
    .unwrap();
    m.render(&mut [0.0; 64]);
    assert!(
        !std::iter::from_fn(|| h.poll_event())
            .any(|e| matches!(e, MixerEvent::EffectsRejected(..)))
    );
}

/// Review regression: a fast `q` ramp on a sustained tone must not release the band
/// state a high `q` built up through the larger mix of a low `q`.
#[test]
fn fast_q_ramps_on_a_sustained_tone_do_not_burst() {
    let rate = 48_000;
    for (hz, f0) in [
        (10.0f64, 10.0f32),
        (1000.0, 1000.0),
        (1000.0, 980.0),
        (10.0, 1000.0),
        (1000.0, 10.0),
        (60.0, 120.0),
    ] {
        for (shape, gain) in [
            (EqShape::Peaking, 24.0f32),
            (EqShape::Peaking, -24.0),
            (EqShape::LowShelf, 24.0),
            (EqShape::LowShelf, -24.0),
            (EqShape::HighShelf, 24.0),
            (EqShape::HighShelf, -24.0),
        ] {
            for (from, to) in [(18.0f32, 0.1f32), (0.1, 18.0)] {
                let frames = rate as usize * 2;
                let data: Vec<f32> = (0..frames)
                    .map(|i| (0.1 * (TAU * hz * i as f64 / rate as f64).sin()) as f32)
                    .collect();
                let (mut m, mut h) = mixer(rate, 1);
                h.set_effects(BusId::MASTER, &[band(shape, f0, from, gain)])
                    .unwrap();
                h.play(
                    Audio::new(vec![data.clone()], rate).unwrap(),
                    &Play::default(),
                )
                .unwrap();
                // The same render with either endpoint and no ramp: their onsets
                // ring as a high `q` does, which a ramp may excite too.
                let fixed = render(&[band(shape, f0, from, gain)], &data, rate);
                let target = render(&[band(shape, f0, to, gain)], &data, rate);
                h.at(rate as u64)
                    .set_effect(
                        BusId::MASTER,
                        0,
                        band(shape, f0, to, gain),
                        Fade {
                            seconds: 100.0 / rate as f64,
                            curve: FadeCurve::Linear,
                        },
                    )
                    .unwrap();
                let mut out = vec![0.0f32; frames];
                m.render(&mut out);
                let after = rate as usize;
                let peak_of =
                    |v: &[f32]| v[after..].iter().fold(0.0f32, |a, v| a.max(v.abs())) as f64;
                let peak = peak_of(&out);
                // From the ramp on: never above the unramped output, the new
                // settings' own onset, its steady level or the input, by more than 1.6 times
                // (the worst case measured is 1.5; the review measured about 150 before rescaling).
                let steady = designed_gain(shape, f0 as f64, to as f64, gain as f64, hz, rate);
                let onset = target.iter().fold(0.0f32, |a, v| a.max(v.abs())) as f64;
                let bound = peak_of(&fixed).max(onset).max(0.1 * steady).max(0.1) * 1.6;
                assert!(
                    peak < bound,
                    "{shape:?} {hz} Hz, band {f0} Hz {gain} dB, q {from}->{to}: peak {peak}, bound {bound}"
                );
            }
        }
    }
}

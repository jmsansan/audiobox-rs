//! Measured responses, automation and chunking of the resonant bus filters.
#![cfg(feature = "mixer")]
use audiobox::mixer::effects::*;
use audiobox::mixer::*;
use audiobox::{Audio, ErrorCode, FadeCurve};
use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

fn mixer(rate: u32, channels: usize) -> (Mixer, MixerHandle) {
    Mixer::new(MixerConfig {
        sample_rate: rate,
        channels,
        ..Default::default()
    })
    .unwrap()
}
fn play(handle: &mut MixerHandle, data: Vec<f32>) {
    let audio = Audio::new(vec![data], handle.sample_rate()).unwrap();
    handle.play(audio, &Play::default()).unwrap();
}
fn filter(mode: ResonantMode, slope: FilterSlope, cutoff_hz: f32, q: f32) -> Effect {
    Effect::Resonant(ResonantFilter {
        mode,
        slope,
        cutoff_hz,
        q,
    })
}
fn sine(hz: f64, rate: u32, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| (0.5 * (TAU * hz * i as f64 / rate as f64).sin()) as f32)
        .collect()
}
/// Gain of a steady sine after the filter, by correlation over whole periods late
/// in the render, so the transient has decayed.
fn measured_gain(effect: Effect, hz: f64, rate: u32) -> f64 {
    let frames = rate as usize;
    let (mut m, mut h) = mixer(rate, 1);
    h.set_effects(BusId::MASTER, &[effect]).unwrap();
    play(&mut h, sine(hz, rate, frames));
    let mut out = vec![0.0f32; frames];
    m.render(&mut out);
    let start = frames / 2;
    let (mut s, mut c) = (0.0, 0.0);
    for (i, &v) in out.iter().enumerate().skip(start) {
        let phase = TAU * hz * i as f64 / rate as f64;
        s += v as f64 * phase.sin();
        c += v as f64 * phase.cos();
    }
    let n = (frames - start) as f64;
    (s * s + c * c).sqrt() * 2.0 / n / 0.5
}
/// The design: the bilinear transform, prewarped at the cutoff, of the analogue
/// sections.
fn designed_gain(
    mode: ResonantMode,
    slope: FilterSlope,
    cutoff: f64,
    q: f64,
    hz: f64,
    rate: u32,
) -> f64 {
    let w = (PI * hz / rate as f64).tan() / (PI * cutoff / rate as f64).tan();
    let section = |q: f64| {
        let den = ((1.0 - w * w).powi(2) + (w / q).powi(2)).sqrt();
        match mode {
            ResonantMode::LowPass => 1.0 / den,
            ResonantMode::HighPass => w * w / den,
            ResonantMode::BandPass => w / q / den,
        }
    };
    match (slope, mode) {
        (FilterSlope::Db12, _) => section(q),
        (FilterSlope::Db24, ResonantMode::BandPass) => section(q).powi(2),
        (FilterSlope::Db24, _) => {
            section(0.541_196_100_146_197) * section(q * 1.306_562_964_876_376_7 / FRAC_1_SQRT_2)
        }
    }
}
fn db(g: f64) -> f64 {
    20.0 * g.log10()
}

const MODES: [ResonantMode; 3] = [
    ResonantMode::LowPass,
    ResonantMode::HighPass,
    ResonantMode::BandPass,
];
const SLOPES: [FilterSlope; 2] = [FilterSlope::Db12, FilterSlope::Db24];

#[test]
fn responses_match_the_design_across_rates() {
    for rate in [44_100, 48_000, 96_000] {
        for mode in MODES {
            for slope in SLOPES {
                for (cutoff, q) in [(200.0, FRAC_1_SQRT_2), (1000.0, 4.0), (5000.0, 0.5)] {
                    for ratio in [0.25, 0.5, 1.0, 2.0, 4.0] {
                        let hz = cutoff * ratio;
                        let want = designed_gain(mode, slope, cutoff, q, hz, rate);
                        if want < 1e-3 {
                            continue;
                        }
                        let got =
                            measured_gain(filter(mode, slope, cutoff as f32, q as f32), hz, rate);
                        assert!(
                            (db(got) - db(want)).abs() < 0.05,
                            "{rate} {mode:?} {slope:?} fc {cutoff} q {q} at {hz}: {} dB, designed {} dB",
                            db(got),
                            db(want)
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn butterworth_cutoffs_slopes_and_band_centres() {
    let rate = 48_000;
    let q = FRAC_1_SQRT_2 as f32;
    for slope in SLOPES {
        for mode in [ResonantMode::LowPass, ResonantMode::HighPass] {
            let at = db(measured_gain(filter(mode, slope, 1000.0, q), 1000.0, rate));
            assert!(
                (at + 3.01).abs() < 0.05,
                "{mode:?} {slope:?} at cutoff: {at} dB"
            );
        }
        // One octave to two octaves beyond the cutoff, far from Nyquist.
        let per_octave = if slope == FilterSlope::Db12 {
            12.0
        } else {
            24.0
        };
        let low = |hz| {
            db(measured_gain(
                filter(ResonantMode::LowPass, slope, 200.0, q),
                hz,
                rate,
            ))
        };
        let fall = low(800.0) - low(1600.0);
        assert!(
            (fall - per_octave).abs() < 0.6,
            "{slope:?} low-pass octave fall {fall} dB"
        );
        let high = |hz| {
            db(measured_gain(
                filter(ResonantMode::HighPass, slope, 4000.0, q),
                hz,
                rate,
            ))
        };
        let fall = high(1000.0) - high(500.0);
        assert!(
            (fall - per_octave).abs() < 0.3,
            "{slope:?} high-pass octave fall {fall} dB"
        );
        for q in [0.5, 2.0, 12.0] {
            let centre = db(measured_gain(
                filter(ResonantMode::BandPass, slope, 1500.0, q),
                1500.0,
                rate,
            ));
            assert!(
                centre.abs() < 0.02,
                "band-pass {slope:?} q {q} centre {centre} dB"
            );
        }
    }
}

#[test]
fn resonance_peaks_match_the_design() {
    let rate = 48_000;
    for slope in SLOPES {
        for q in [2.0, 8.0, 20.0] {
            // Find the designed peak on a fine grid below the cutoff.
            let (mut best, mut best_hz) = (0.0, 0.0);
            let mut hz = 500.0;
            while hz <= 1000.0 {
                let g = designed_gain(ResonantMode::LowPass, slope, 1000.0, q, hz, rate);
                if g > best {
                    best = g;
                    best_hz = hz;
                }
                hz += 0.5;
            }
            let got = measured_gain(
                filter(ResonantMode::LowPass, slope, 1000.0, q as f32),
                best_hz,
                rate,
            );
            assert!(
                (db(got) - db(best)).abs() < 0.1,
                "{slope:?} q {q}: peak {} dB at {best_hz} Hz, designed {} dB",
                db(got),
                db(best)
            );
            let floor = if slope == FilterSlope::Db12 {
                db(q) - 0.1
            } else {
                db(q)
            };
            assert!(db(best) > floor, "{slope:?} q {q}: peak {} dB", db(best));
        }
    }
}

fn sweep_render(rate: u32, channels: usize, chunk: usize, frames: usize) -> Vec<f32> {
    let (mut m, mut h) = mixer(rate, channels);
    let noise: Vec<f32> = {
        let mut state = 0x9e37_79b9_u32;
        (0..frames)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (state as f32 / u32::MAX as f32 - 0.5) * 0.5
            })
            .collect()
    };
    let start = filter(ResonantMode::LowPass, FilterSlope::Db24, 40.0, 20.0);
    h.set_effects(BusId::MASTER, &[start]).unwrap();
    play(&mut h, noise);
    // Full-range sweeps every 2000 frames, alternately up and down, with q
    // swinging between its bounds, all scheduled before rendering.
    for step in 0..frames.div_ceil(2000) {
        {
            let up = step % 2 == 0;
            let (hz, q) = if up {
                (rate as f32 * 0.45, 0.5)
            } else {
                (10.0, 20.0)
            };
            let curve = if step % 4 < 2 {
                FadeCurve::Linear
            } else {
                FadeCurve::EqualPower
            };
            h.at(step as u64 * 2000)
                .set_effect(
                    BusId::MASTER,
                    0,
                    filter(ResonantMode::LowPass, FilterSlope::Db24, hz, q),
                    Fade {
                        seconds: 1500.0 / rate as f64,
                        curve,
                    },
                )
                .unwrap();
        }
    }
    let mut out = vec![0.0f32; frames * channels];
    let mut done = 0;
    while done < frames {
        let n = chunk.min(frames - done);
        m.render(&mut out[done * channels..(done + n) * channels]);
        done += n;
    }
    out
}

#[test]
fn fast_sweeps_stay_finite_bounded_and_chunk_independent() {
    for rate in [44_100, 96_000] {
        let frames = 24_000;
        let whole = sweep_render(rate, 2, frames, frames);
        for chunk in [1, 37, 480] {
            assert_eq!(
                whole,
                sweep_render(rate, 2, chunk, frames),
                "chunk {chunk} at {rate}"
            );
        }
        assert!(whole.iter().all(|v| v.is_finite()));
        let peak = whole.iter().fold(0.0f32, |a, v| a.max(v.abs()));
        assert!(peak < 8.0, "peak {peak} at {rate}");
        // Clicks: the largest sample step stays within what the noise itself and
        // the resonance can produce, not a discontinuity from a coefficient jump.
        let step = whole
            .chunks_exact(2)
            .zip(whole.chunks_exact(2).skip(1))
            .map(|(a, b)| (a[0] - b[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(step < 4.0, "largest step {step} at {rate}");
    }
}

#[test]
fn deterministic_fixture() {
    let out = sweep_render(48_000, 2, 128, 16_000);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for v in &out {
        for b in v.to_bits().to_le_bytes() {
            hash = (hash ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    assert_eq!(
        hash, 0x24bf_ecc1_7b58_ddc1,
        "update the fixture hash: {hash:#x}"
    );
}

#[test]
fn validation_and_structural_updates() {
    let (mut m, mut h) = mixer(48_000, 1);
    for bad in [
        filter(ResonantMode::LowPass, FilterSlope::Db12, 9.0, 1.0),
        filter(ResonantMode::LowPass, FilterSlope::Db12, 21_601.0, 1.0),
        filter(ResonantMode::LowPass, FilterSlope::Db12, f32::NAN, 1.0),
        filter(ResonantMode::LowPass, FilterSlope::Db12, 1000.0, 0.49),
        filter(ResonantMode::LowPass, FilterSlope::Db12, 1000.0, 20.5),
    ] {
        let err = h.set_effects(BusId::MASTER, &[bad]).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
    }
    h.set_effects(
        BusId::MASTER,
        &[filter(
            ResonantMode::LowPass,
            FilterSlope::Db12,
            1000.0,
            1.0,
        )],
    )
    .unwrap();
    // Changing the mode or slope is structural and refused at application.
    for other in [
        filter(ResonantMode::HighPass, FilterSlope::Db12, 1000.0, 1.0),
        filter(ResonantMode::LowPass, FilterSlope::Db24, 1000.0, 1.0),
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
        filter(ResonantMode::LowPass, FilterSlope::Db12, 3000.0, 6.0),
        Fade::default(),
    )
    .unwrap();
    m.render(&mut [0.0; 64]);
    assert!(
        !std::iter::from_fn(|| h.poll_event())
            .any(|e| matches!(e, MixerEvent::EffectsRejected(..)))
    );
}

/// Review regression: a fast `q` ramp on a band-pass with a sustained tone at its
/// centre keeps the output near unity gain.
#[test]
fn fast_q_ramps_on_a_band_pass_do_not_burst() {
    let rate = 48_000;
    for slope in SLOPES {
        for (from, to) in [(20.0f32, 0.5f32), (0.5, 20.0)] {
            let frames = rate as usize * 2;
            let (mut m, mut h) = mixer(rate, 1);
            h.set_effects(
                BusId::MASTER,
                &[filter(ResonantMode::BandPass, slope, 1000.0, from)],
            )
            .unwrap();
            play(&mut h, sine(1000.0, rate, frames));
            h.at(rate as u64)
                .set_effect(
                    BusId::MASTER,
                    0,
                    filter(ResonantMode::BandPass, slope, 1000.0, to),
                    Fade {
                        seconds: 100.0 / rate as f64,
                        curve: FadeCurve::Linear,
                    },
                )
                .unwrap();
            let mut out = vec![0.0f32; frames];
            m.render(&mut out);
            let peak = out.iter().fold(0.0f32, |a, v| a.max(v.abs()));
            assert!(peak < 0.5 * 1.25, "{slope:?} q {from}->{to}: peak {peak}");
        }
    }
}

/// Review regression: the advertised top cutoff, as the `f32` it rounds to, is
/// accepted at install and as a ramp target, even where it rounds up.
#[test]
fn the_rounded_top_cutoff_is_accepted() {
    let rate = 48_002;
    let top = (rate as f64 * 0.45) as f32;
    assert!(top as f64 > rate as f64 * 0.45);
    let (mut m, mut h) = mixer(rate, 1);
    h.set_effects(
        BusId::MASTER,
        &[
            filter(ResonantMode::LowPass, FilterSlope::Db24, top, 1.0),
            Effect::Eq(EqBand {
                frequency_hz: top,
                ..EqBand::default()
            }),
            Effect::LowPass { cutoff_hz: top },
        ],
    )
    .unwrap();
    for (slot, effect) in [
        filter(ResonantMode::LowPass, FilterSlope::Db24, 100.0, 1.0),
        Effect::Eq(EqBand {
            frequency_hz: 100.0,
            ..EqBand::default()
        }),
    ]
    .into_iter()
    .enumerate()
    {
        h.set_effect(BusId::MASTER, slot, effect, Fade::NONE)
            .unwrap();
    }
    for (slot, effect) in [
        filter(ResonantMode::LowPass, FilterSlope::Db24, top, 1.0),
        Effect::Eq(EqBand {
            frequency_hz: top,
            ..EqBand::default()
        }),
    ]
    .into_iter()
    .enumerate()
    {
        h.at(100)
            .set_effect(BusId::MASTER, slot, effect, Fade::linear(0.001))
            .unwrap();
    }
    play(&mut h, sine(1000.0, rate, 4800));
    let mut out = vec![0.0f32; 4800];
    m.render(&mut out);
    assert!(out.iter().all(|v| v.is_finite()));
    assert!(
        !std::iter::from_fn(|| h.poll_event())
            .any(|e| matches!(e, MixerEvent::EffectsRejected(..)))
    );
}

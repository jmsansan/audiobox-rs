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
        hash, 0x8149_cb64_2bf8_0ff5,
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

/// Review regressions: ramps and jumps on a settled tone stay near the largest
/// steady gain along the parameter path, and a band-pass whose `q` changes at its
/// centre keeps its level. The cases are the worst of `ramp_grid_report` and the
/// review's scenarios.
#[test]
fn ramps_on_a_settled_tone_stay_near_their_steady_gains() {
    use FilterSlope::{Db12, Db24};
    use ResonantMode::{BandPass, HighPass, LowPass};
    let cases = [
        Case {
            mode: BandPass,
            slope: Db24,
            from: (21_600.0, 20.0),
            to: (10.0, 0.5),
            tone: 21_600.0,
            ramp: 100,
        },
        Case {
            mode: BandPass,
            slope: Db24,
            from: (10.0, 0.5),
            to: (10.0, 20.0),
            tone: 10.0,
            ramp: 100,
        },
        Case {
            mode: BandPass,
            slope: Db24,
            from: (1000.0, 20.0),
            to: (1000.0, 0.5),
            tone: 1000.0,
            ramp: 0,
        },
        Case {
            mode: BandPass,
            slope: Db12,
            from: (1000.0, 0.5),
            to: (1000.0, 20.0),
            tone: 1000.0,
            ramp: 0,
        },
        Case {
            mode: HighPass,
            slope: Db24,
            from: (10.0, 20.0),
            to: (10.0, 0.5),
            tone: 10.0,
            ramp: 100,
        },
        Case {
            mode: HighPass,
            slope: Db12,
            from: (980.0, 20.0),
            to: (980.0, 0.5),
            tone: 1000.0,
            ramp: 0,
        },
        Case {
            mode: HighPass,
            slope: Db24,
            from: (1000.0, 0.5),
            to: (10.0, 20.0),
            tone: 1000.0,
            ramp: 0,
        },
        Case {
            mode: HighPass,
            slope: Db24,
            from: (1000.0, 0.5),
            to: (10.0, 20.0),
            tone: 1000.0,
            ramp: 100,
        },
        Case {
            mode: LowPass,
            slope: Db24,
            from: (980.0, 0.5),
            to: (980.0, 20.0),
            tone: 1000.0,
            ramp: 100,
        },
        // Review cases: fast sweeps and jumps release stored energy.
        Case {
            mode: HighPass,
            slope: Db24,
            from: (980.0, 0.5),
            to: (10.0, 0.5),
            tone: 1000.0,
            ramp: 20,
        },
        Case {
            mode: HighPass,
            slope: Db24,
            from: (1000.0, 0.5),
            to: (10.0, 0.5),
            tone: 1000.0,
            ramp: 20,
        },
        Case {
            mode: HighPass,
            slope: Db24,
            from: (1000.0, 0.5),
            to: (10.0, 0.5),
            tone: 1000.0,
            ramp: 100,
        },
        Case {
            mode: LowPass,
            slope: Db24,
            from: (1000.0, 0.5),
            to: (21_600.0, 20.0),
            tone: 1000.0,
            ramp: 0,
        },
        Case {
            mode: BandPass,
            slope: Db12,
            from: (21_600.0, 0.5),
            to: (21_600.0, 20.0),
            tone: 10_000.0,
            ramp: 0,
        },
        Case {
            mode: HighPass,
            slope: Db24,
            from: (500.0, 0.5),
            to: (10.0, 0.5),
            tone: 500.0,
            ramp: 100,
        },
        Case {
            mode: HighPass,
            slope: Db24,
            from: (100.0, 0.5),
            to: (10.0, 0.5),
            tone: 50.0,
            ramp: 2400,
        },
        Case {
            mode: HighPass,
            slope: Db24,
            from: (21_600.0, 20.0),
            to: (10.0, 0.5),
            tone: 500.0,
            ramp: 2400,
        },
        Case {
            mode: HighPass,
            slope: Db24,
            from: (15_000.0, 0.5),
            to: (10.0, 0.5),
            tone: 15_000.0,
            ramp: 0,
        },
    ];
    for case in &cases {
        let (peak, steady, dip, start, end) = ramp_measure(case, 48_000);
        let label = format!(
            "{:?} {:?} {:?}->{:?} tone {} ramp {}",
            case.mode, case.slope, case.from, case.to, case.tone, case.ramp
        );
        // The reference is the largest steady gain at the tone along the path,
        // at least unity. The grid's maxima (48 kHz, linear ramps): 2.37 instant,
        // 2.45 over 20 frames, 2.26 over 100, 2.09 over 2400.
        let allowance = 2.6;
        assert!(
            peak <= allowance * steady.max(1.0),
            "{label}: peak {peak}, steady {steady}"
        );
        if case.mode == BandPass && case.from.0 == case.to.0 {
            let low = start.min(end);
            assert!(
                dip >= 0.9 * low,
                "{label}: dip {dip}, smaller end gain {low}"
            );
        }
    }
}

/// Review regression: each channel keeps its own state through a ramp.
#[test]
fn channels_ramp_independently() {
    let rate = 48_000;
    let frames = 24_000;
    let render = |left: &[f32], right: &[f32]| {
        let (mut m, mut h) = mixer(rate, 2);
        h.set_effects(
            BusId::MASTER,
            &[filter(
                ResonantMode::BandPass,
                FilterSlope::Db24,
                300.0,
                20.0,
            )],
        )
        .unwrap();
        let audio = Audio::new(vec![left.to_vec(), right.to_vec()], rate).unwrap();
        h.play(audio, &Play::default()).unwrap();
        h.at(12_000)
            .set_effect(
                BusId::MASTER,
                0,
                filter(ResonantMode::BandPass, FilterSlope::Db24, 3000.0, 0.5),
                Fade::linear(0.002),
            )
            .unwrap();
        let mut out = vec![0.0f32; frames * 2];
        m.render(&mut out);
        assert!(
            !std::iter::from_fn(|| h.poll_event())
                .any(|e| matches!(e, MixerEvent::EffectsRejected(..)))
        );
        out
    };
    let low = sine(300.0, rate, frames);
    let high = sine(3000.0, rate, frames);
    let silent = vec![0.0f32; frames];
    let both = render(&low, &high);
    let left = render(&low, &silent);
    let right = render(&silent, &high);
    for n in 0..frames {
        assert_eq!(both[2 * n], left[2 * n], "left {n}");
        assert_eq!(both[2 * n + 1], right[2 * n + 1], "right {n}");
    }
}

struct Case {
    mode: ResonantMode,
    slope: FilterSlope,
    from: (f32, f32),
    to: (f32, f32),
    tone: f64,
    ramp: u64,
}
/// From the ramp on: the peak output and the smallest per-cycle peak after the
/// ramp, over the input amplitude, with the largest and the final designed steady
/// gains along the (linear) parameter path.
fn ramp_measure(case: &Case, rate: u32) -> (f64, f64, f64, f64, f64) {
    let settle = rate as usize * 4;
    let frames = settle + rate as usize;
    let data = sine(case.tone, rate, frames);
    let (f0, q0) = case.from;
    let (f1, q1) = case.to;
    let (mut m, mut h) = mixer(rate, 1);
    h.set_effects(BusId::MASTER, &[filter(case.mode, case.slope, f0, q0)])
        .unwrap();
    play(&mut h, data);
    h.at(settle as u64)
        .set_effect(
            BusId::MASTER,
            0,
            filter(case.mode, case.slope, f1, q1),
            Fade {
                seconds: case.ramp as f64 / rate as f64,
                curve: FadeCurve::Linear,
            },
        )
        .unwrap();
    let mut out = vec![0.0f32; frames];
    m.render(&mut out);
    let peak = out[settle..].iter().fold(0.0f32, |a, v| a.max(v.abs())) as f64 / 0.5;
    // The envelope from the start of the ramp: a window of at least a period and
    // 1 ms, so near-Nyquist tones, whose samples beat against their peaks, still
    // show their true amplitude.
    let period = ((rate as f64 / case.tone).ceil() as usize + 1).max(rate as usize / 1000);
    let dip = out[settle..]
        .chunks(period)
        .filter(|c| c.len() == period)
        .map(|c| c.iter().fold(0.0f32, |a, v| a.max(v.abs())) as f64 / 0.5)
        .fold(f64::MAX, f64::min);
    let gain = |t: f64| {
        let lerp = |a: f32, b: f32| a as f64 + (b as f64 - a as f64) * t;
        designed_gain(
            case.mode,
            case.slope,
            lerp(f0, f1),
            lerp(q0, q1),
            case.tone,
            rate,
        )
    };
    let steady = (0..=200)
        .map(|i| gain(i as f64 / 200.0))
        .fold(0.0, f64::max);
    (peak, steady, dip, gain(0.0), gain(1.0))
}

#[test]
#[ignore]
fn ramp_grid_report() {
    let rate = 48_000;
    let mut cases = vec![];
    for mode in [
        ResonantMode::BandPass,
        ResonantMode::HighPass,
        ResonantMode::LowPass,
    ] {
        for slope in SLOPES {
            for (tone, f) in [
                (10.0, 10.0f32),
                (1000.0, 1000.0),
                (1000.0, 980.0),
                (10.0, 1000.0),
                (1000.0, 10.0),
                (21_000.0, 21_000.0),
                (21_600.0, 21_600.0),
                (15_000.0, 15_000.0),
                (10_000.0, 21_600.0),
                (500.0, 500.0),
                (50.0, 100.0),
                (300.0, 2000.0),
            ] {
                for ramp in [0u64, 20, 100, 2400] {
                    for (q0, q1) in [(20.0f32, 0.5f32), (0.5, 20.0)] {
                        cases.push(Case {
                            mode,
                            slope,
                            from: (f, q0),
                            to: (f, q1),
                            tone,
                            ramp,
                        });
                    }
                    cases.push(Case {
                        mode,
                        slope,
                        from: (21_600.0, 20.0),
                        to: (10.0, 0.5),
                        tone,
                        ramp,
                    });
                    // Downward sweeps from the pair's cutoff.
                    for q in [0.5f32, 20.0] {
                        cases.push(Case {
                            mode,
                            slope,
                            from: (f, q),
                            to: (10.0, q),
                            tone,
                            ramp,
                        });
                    }
                    cases.push(Case {
                        mode,
                        slope,
                        from: (10.0, 20.0),
                        to: (1000.0, 0.5),
                        tone,
                        ramp,
                    });
                    cases.push(Case {
                        mode,
                        slope,
                        from: (1000.0, 0.5),
                        to: (10.0, 0.5),
                        tone,
                        ramp,
                    });
                    cases.push(Case {
                        mode,
                        slope,
                        from: (1000.0, 0.5),
                        to: (10.0, 20.0),
                        tone,
                        ramp,
                    });
                }
            }
        }
    }
    let mut rows: Vec<(f64, f64, String, bool)> = cases
        .iter()
        .map(|c| {
            let centred = c.mode == ResonantMode::BandPass
                && c.from.0 == c.to.0
                && c.tone == c.from.0 as f64;
            let (peak, steady, dip, start, end) = ramp_measure(c, rate);
            (
                peak / steady.max(1.0),
                dip / start.min(end),
                format!("{:?} {:?} {:?}->{:?} tone {} ramp {}: peak {peak:.2} steady {steady:.2} dip {dip:.3} end {end:.3}", c.mode, c.slope, c.from, c.to, c.tone, c.ramp),
                centred,
            )
        })
        .collect();
    rows.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (r, _, s, _) in rows.iter().take(8) {
        eprintln!("PEAK {r:.3} {s}");
    }
    for ramp in [0, 20, 100, 2400] {
        let tag = format!(" ramp {ramp}:");
        if let Some((r, _, s, _)) = rows.iter().find(|r| r.2.contains(&tag)) {
            eprintln!("WORST {r:.3} {s}");
        }
    }
    // Dips: band-pass changes of `q` on a tone at the centre, whose gain stays 1.
    rows.retain(|r| r.3);
    rows.sort_by(|a, b| a.1.total_cmp(&b.1));
    for (_, d, s, _) in rows.iter().take(6) {
        eprintln!("DIP {d:.3} {s}");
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
    // The first-order low-pass at the rounded top passes 1 kHz as at the exact
    // top (about -0.0006 dB), so the tone keeps its level.
    let (mut m, mut h) = mixer(rate, 1);
    h.set_effects(BusId::MASTER, &[Effect::LowPass { cutoff_hz: top }])
        .unwrap();
    play(&mut h, sine(1000.0, rate, 9600));
    let mut out = vec![0.0f32; 9600];
    m.render(&mut out);
    let peak = out[4800..].iter().fold(0.0f32, |a, v| a.max(v.abs()));
    assert!((peak - 0.5).abs() < 1e-3, "peak {peak}");
}

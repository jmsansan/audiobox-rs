//! Gate and expander: curves, timing, keying, automation and chunking.
#![cfg(feature = "mixer")]
use audiobox::mixer::effects::*;
use audiobox::mixer::*;
use audiobox::{Audio, ErrorCode, FadeCurve};

const RATE: u32 = 48_000;

fn mono() -> (Mixer, MixerHandle) {
    Mixer::new(MixerConfig {
        sample_rate: RATE,
        channels: 1,
        limiter: None,
        ..Default::default()
    })
    .unwrap()
}
fn play(h: &mut MixerHandle, data: Vec<f32>, bus: BusId) {
    h.play(
        Audio::new(vec![data], RATE).unwrap(),
        &Play {
            bus,
            ..Default::default()
        },
    )
    .unwrap();
}
fn instant() -> Gate {
    Gate {
        threshold_db: -20.0,
        hysteresis_db: 6.0,
        range_db: -80.0,
        ratio: 100.0,
        attack_ms: 0.0,
        hold_ms: 10.0,
        release_ms: 0.0,
        sidechain: None,
    }
}
fn through(gate: Gate, data: Vec<f32>) -> Vec<f32> {
    let (mut m, mut h) = mono();
    h.set_effects(BusId::MASTER, &[Effect::Gate(gate)]).unwrap();
    let mut out = vec![0.0; data.len()];
    play(&mut h, data, BusId::MASTER);
    m.render(&mut out);
    out
}
fn db(v: f64) -> f64 {
    20.0 * v.log10()
}

#[test]
fn opens_at_once_and_closes_after_the_detector_fall_and_hold() {
    // 0.5 (-6 dB) for 2400 frames, then 0.01 (-40 dB).
    let mut data = vec![0.01f32; 2400];
    data.extend(vec![0.5f32; 2400]);
    data.extend(vec![0.01f32; 9600]);
    let out = through(instant(), data);
    let floor = 10f64.powf(-80.0 / 20.0);
    // Closed before the burst: the floor exactly (the first frame starts at its target).
    assert!(
        (out[100] as f64 - 0.01 * floor).abs() < 1e-9,
        "{}",
        out[100]
    );
    // Open on the burst's first frame.
    assert_eq!(out[2400], 0.5);
    // The detector falls from 0.5 with a 10 ms time constant; it crosses the closing
    // level (-26 dB) after tau·ln(0.5 / level) frames, then the hold runs.
    let close_level = 10f64.powf(-26.0 / 20.0);
    let tau = GATE_DETECTOR_FALL_MS / 1000.0 * RATE as f64;
    let below = 4800 + (tau * (0.5 / close_level).ln()).ceil() as usize;
    let hold = (10.0 / 1000.0 * RATE as f64) as usize;
    let closes = below + hold;
    for (n, &v) in out.iter().enumerate().take(closes - 2).skip(4800) {
        assert_eq!(v, 0.01, "still open at {n}");
    }
    assert!((out[closes + 2] as f64) < 0.01, "closing at {}", closes + 2);
    // Fully closed once the detector is under the expander's knee.
    assert!((out[closes + 2400] as f64 - 0.01 * floor).abs() < 1e-9);
}

#[test]
fn attack_and_release_are_exponential_time_constants() {
    let gate = Gate {
        attack_ms: 5.0,
        release_ms: 50.0,
        hold_ms: 0.0,
        ..instant()
    };
    let mut data = vec![0.0f32; 4800];
    data.extend(vec![0.5f32; 9600]);
    data.extend(vec![0.0f32; 9600]);
    let out = through(gate, data);
    let floor = 10f64.powf(-80.0 / 20.0);
    // Opening: 63.2% of the way after one attack time constant (240 frames).
    let a = (-1000.0 / (5.0 * RATE as f64)).exp();
    for n in [0usize, 239, 959] {
        let want = 1.0 + (floor - 1.0) * a.powi(n as i32 + 1);
        let got = out[4800 + n] as f64 / 0.5;
        assert!((got - want).abs() < 1e-6, "attack {n}: {got} vs {want}");
    }
    // Closing after the input stops: the gain falls towards the floor with the
    // release constant; measure it on a sustained key instead, below.
    let key_gate = Gate {
        release_ms: 50.0,
        attack_ms: 0.0,
        hold_ms: 0.0,
        ..instant()
    };
    let (mut m, mut h) = Mixer::new(MixerConfig {
        sample_rate: RATE,
        channels: 1,
        limiter: None,
        buses: vec!["target".into(), "key".into()],
        ..Default::default()
    })
    .unwrap();
    let target = h.bus("target").unwrap();
    let key = h.bus("key").unwrap();
    h.set_effects(
        target,
        &[Effect::Gate(Gate {
            sidechain: Some(key),
            ..key_gate
        })],
    )
    .unwrap();
    h.set_bus_gain(key, 0.0, Fade::NONE).unwrap();
    play(&mut h, vec![0.25f32; 24_000], target);
    let mut out = vec![0.0f32; 4800];
    m.render(&mut out);
    // A silent key: the gain is at the floor from the first frame.
    assert!((out[10] as f64 - 0.25 * floor).abs() < 1e-9);
    // Now an audible key for 2400 frames.
    h.set_bus_gain(key, 1.0, Fade::NONE).unwrap();
    play(&mut h, vec![0.5f32; 2400], key);
    let mut out = vec![0.0f32; 12_000];
    m.render(&mut out);
    let r = (-1000.0 / (50.0 * RATE as f64)).exp();
    let tau = GATE_DETECTOR_FALL_MS / 1000.0 * RATE as f64;
    let close_level = 10f64.powf(-26.0 / 20.0);
    // The key's own 0.5 sums into the output while it plays; read after it ends.
    let start = 2400 + (tau * (0.5 / close_level).ln()).ceil() as usize + 1;
    let gain_at = |n: usize| out[n] as f64 / 0.25;
    // While the expander slope and then the floor drive the target, the gain stays
    // between them; after the detector passes the knee, it is exactly the release.
    let knee_frames =
        (tau * (0.5 / (close_level * floor.powf(1.0 / 99.0))).ln()).ceil() as usize + 2400 + 2;
    let g0 = gain_at(knee_frames);
    for n in [knee_frames + 1, knee_frames + 2400, knee_frames + 4800] {
        let want = floor + (g0 - floor) * r.powi((n - knee_frames) as i32);
        assert!(
            (gain_at(n) - want).abs() < 1e-6,
            "release {n}: {} vs {want}",
            gain_at(n)
        );
    }
    assert!(gain_at(start) < 1.0);
}

#[test]
fn expander_curve_matches_the_design() {
    for ratio in [1.5f32, 2.0, 4.0] {
        for level_db in [-22.0f64, -30.0, -45.0, -70.0] {
            let gate = Gate {
                threshold_db: -20.0,
                hysteresis_db: 0.0,
                range_db: -60.0,
                ratio,
                ..instant()
            };
            let level = 10f64.powf(level_db / 20.0);
            let out = through(gate, vec![level as f32; 4800]);
            let want = ((level_db + 20.0) * (ratio as f64 - 1.0)).max(-60.0);
            let got = db(out[4000] as f64 / level as f32 as f64);
            assert!(
                (got - want).abs() < 0.01,
                "ratio {ratio} at {level_db}: {got} vs {want}"
            );
        }
    }
    // Ratio 1 leaves the signal unchanged.
    let data: Vec<f32> = (0..4800)
        .map(|i| ((i % 97) as f32 - 48.0) / 400.0)
        .collect();
    let gate = Gate {
        ratio: 1.0,
        ..instant()
    };
    assert_eq!(through(gate, data.clone()), data);
}

fn keyed_render(chunk: usize, gated: bool) -> Vec<f32> {
    keyed_render_with(chunk, gated, true)
}
fn keyed_render_with(chunk: usize, gated: bool, with_snare: bool) -> Vec<f32> {
    let (mut m, mut h) = Mixer::new(MixerConfig {
        sample_rate: RATE,
        channels: 2,
        limiter: None,
        buses: vec!["drums".into(), "kick".into()],
        ..Default::default()
    })
    .unwrap();
    let drums = h.bus("drums").unwrap();
    let kick = h.bus("kick").unwrap();
    let mut chain = vec![Effect::Reverb(Reverb {
        decay_seconds: 3.0,
        damping: 0.2,
        mix: 1.0,
    })];
    if gated {
        chain.push(Effect::Gate(Gate {
            threshold_db: -30.0,
            hysteresis_db: 6.0,
            range_db: -90.0,
            ratio: 100.0,
            attack_ms: 0.2,
            hold_ms: 120.0,
            release_ms: 15.0,
            sidechain: Some(kick),
        }));
    }
    h.set_effects(drums, &chain).unwrap();
    // A snare-like noise burst into the reverb, and a 50 ms kick tone as the key.
    let mut state = 0x2545_f491u32;
    let snare: Vec<f32> = (0..2400)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state as f32 / u32::MAX as f32 - 0.5) * (1.0 - i as f32 / 2400.0)
        })
        .collect();
    let kick_tone: Vec<f32> = (0..2400)
        .map(|i| (std::f32::consts::TAU * 60.0 * i as f32 / RATE as f32).sin() * 0.5)
        .collect();
    if with_snare {
        play(&mut h, snare, drums);
    }
    play(&mut h, kick_tone, kick);
    let frames = RATE as usize;
    let mut out = vec![0.0f32; frames * 2];
    for block in out.chunks_mut(chunk * 2) {
        m.render(block);
    }
    out
}

#[test]
fn a_keyed_gate_closes_a_reverb_tail_on_the_key_timing() {
    let open = keyed_render(RATE as usize, false);
    let gated = keyed_render(RATE as usize, true);
    for chunk in [1, 37, 480] {
        assert_eq!(gated, keyed_render(chunk, true), "chunk {chunk}");
    }
    let energy = |data: &[f32], from: usize, to: usize| {
        data[from * 2..to * 2]
            .iter()
            .map(|&v| (v as f64).powi(2))
            .sum::<f64>()
    };
    // The key as the detector hears it (after the bus's pan law): its last peak,
    // then the detector's 10 ms fall to the closing level (-36 dBFS), then the
    // 120 ms hold (5760 frames). The gate starts closing on the next frame.
    let key = keyed_render_with(RATE as usize, false, false);
    let level = |n: usize| key[n * 2].abs().max(key[n * 2 + 1].abs()) as f64;
    let (peak_at, peak) = (2000..2400)
        .map(|n| (n, level(n)))
        .fold((0, 0.0), |a, b| if b.1 >= a.1 { b } else { a });
    let close_level = 10f64.powf(-36.0 / 20.0);
    let fall = (-1.0 / (GATE_DETECTOR_FALL_MS / 1000.0 * RATE as f64)).exp();
    let mut detector = peak;
    let mut below = peak_at;
    while detector >= close_level {
        below += 1;
        detector *= fall;
    }
    let closes = below + 5760;
    let first = (0..48_000).find(|&n| gated[n * 2] != open[n * 2]).unwrap();
    // The expander starts just under unity, so the first sample that rounds to a
    // different f32 comes a few frames after the designed close.
    assert!(
        (closes..closes + 40).contains(&first),
        "first change at {first}, designed close {closes}"
    );
    let before = closes - 1;
    // Open until then: the tail is the ungated one.
    assert!(
        (energy(&gated, 2400, before) / energy(&open, 2400, before) - 1.0).abs() < 1e-9,
        "the gate must not touch the tail before it closes"
    );
    let after = closes + 15 * 48 * 10;
    let reduction = 10.0 * (energy(&gated, after, 48_000) / energy(&open, after, 48_000)).log10();
    assert!(reduction < -80.0, "tail reduced by {reduction} dB");
}

fn automation_render(chunk: usize) -> Vec<f32> {
    let (mut m, mut h) = mono();
    let target = BusId::MASTER;
    let base = Gate {
        attack_ms: 1.0,
        release_ms: 1.0,
        ..instant()
    };
    h.set_effects(target, &[Effect::Gate(base)]).unwrap();
    play(&mut h, vec![0.5f32; 30_000], target);
    // Jump every parameter between its extremes every 250 frames with 1-frame fades.
    for step in 0..120u64 {
        let wild = step % 2 == 0;
        let g = Gate {
            // The DC input (-6 dBFS) is under a 0 dB threshold and over -96 dB, so
            // the gate alternates; the other parameters jump between their bounds.
            threshold_db: if wild { 0.0 } else { -96.0 },
            hysteresis_db: if (step / 2) % 2 == 0 { 0.0 } else { 24.0 },
            range_db: if step % 6 == 5 { 0.0 } else { -96.0 },
            ratio: if step % 7 == 3 { 1.0 } else { 100.0 },
            hold_ms: if step % 5 == 4 { 5000.0 } else { 0.0 },
            ..base
        };
        let curve = [FadeCurve::Linear, FadeCurve::Exponential][step as usize % 2];
        h.at(step * 250)
            .set_effect(
                target,
                0,
                Effect::Gate(g),
                Fade {
                    seconds: 1.0 / RATE as f64,
                    curve,
                },
            )
            .unwrap();
    }
    let mut out = vec![0.0f32; 30_000];
    for block in out.chunks_mut(chunk) {
        m.render(block);
    }
    out
}

#[test]
fn extreme_automation_stays_finite_click_bounded_and_chunk_independent() {
    let whole = automation_render(30_000);
    for chunk in [1, 37, 480] {
        assert_eq!(whole, automation_render(chunk), "chunk {chunk}");
    }
    assert!(whole.iter().all(|v| v.is_finite() && v.abs() <= 0.5));
    // With 1 ms attack and release, the gain moves at most 1 - e^(-1/48) per frame.
    let limit = 0.5 * (1.0 - (-1000.0f64 / (1.0 * RATE as f64)).exp()) + 1e-6;
    let step = whole
        .windows(2)
        .map(|w| (w[1] - w[0]).abs() as f64)
        .fold(0.0, f64::max);
    assert!(step <= limit, "largest step {step}, limit {limit}");
    // It did move: the gate opened and closed.
    assert!(whole.iter().any(|&v| v > 0.49) && whole.iter().any(|&v| v < 0.01));
}

#[test]
fn deterministic_fixture() {
    let out = keyed_render(128, true);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for v in &out {
        for b in v.to_bits().to_le_bytes() {
            hash = (hash ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    assert_eq!(
        hash, 0xfd14_6f1a_1a0d_6ab1,
        "update the fixture hash: {hash:#x}"
    );
}

#[test]
fn validation() {
    let (_m, mut h) = Mixer::new(MixerConfig {
        buses: vec!["a".into()],
        ..Default::default()
    })
    .unwrap();
    let a = h.bus("a").unwrap();
    for bad in [
        Gate {
            threshold_db: 0.5,
            ..Gate::default()
        },
        Gate {
            threshold_db: -97.0,
            ..Gate::default()
        },
        Gate {
            hysteresis_db: 25.0,
            ..Gate::default()
        },
        Gate {
            range_db: 1.0,
            ..Gate::default()
        },
        Gate {
            ratio: 0.9,
            ..Gate::default()
        },
        Gate {
            ratio: 101.0,
            ..Gate::default()
        },
        Gate {
            attack_ms: 501.0,
            ..Gate::default()
        },
        Gate {
            hold_ms: 5001.0,
            ..Gate::default()
        },
        Gate {
            release_ms: f32::NAN,
            ..Gate::default()
        },
        Gate {
            sidechain: Some(a),
            ..Gate::default()
        },
        Gate {
            sidechain: Some(BusId::MASTER),
            ..Gate::default()
        },
    ] {
        let err = h.set_effects(a, &[Effect::Gate(bad)]).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "{bad:?}");
    }
    h.set_effects(a, &[Effect::Gate(Gate::default())]).unwrap();
}

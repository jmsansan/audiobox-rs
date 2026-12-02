use audiobox::analyze::{OnsetOptions, TempoOptions, TempoRelation, TempoState};
use audiobox::{Audio, ErrorCode};

const RATE: u32 = 48_000;

/// A click of `amplitude` at each frame.
fn clicks(frames: usize, at: &[(usize, f32)]) -> Vec<f32> {
    let mut out = vec![0.0; frames];
    for &(t, a) in at {
        out[t] = a;
    }
    out
}

/// Beats of `bpm` from `start` frames, rounded to the nearest frame.
fn beats(bpm: f64, start: f64, seconds: f64) -> Vec<usize> {
    let period = 60.0 * f64::from(RATE) / bpm;
    (0..)
        .map(|k| start + k as f64 * period)
        .take_while(|&t| t < seconds * f64::from(RATE))
        .map(|t| t.round() as usize)
        .collect()
}

/// A small pseudo-random generator, so that noise is the same on every run.
fn noise(seed: &mut u64) -> f32 {
    *seed = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    ((*seed >> 33) as f64 / (1u64 << 31) as f64 * 2.0 - 1.0) as f32
}

/// A percussive hit at each frame: a pitch-falling decaying sine (a kick) plus a
/// burst of decaying noise.
fn drums(frames: usize, at: &[usize], seed: u64) -> Vec<f32> {
    let mut out = vec![0.0f32; frames];
    let mut seed = seed;
    for &t in at {
        let mut phase = 0.0f64;
        for i in 0..(RATE as usize / 5) {
            let Some(s) = out.get_mut(t + i) else { break };
            let time = i as f64 / f64::from(RATE);
            let hz = 50.0 + 100.0 * (-time * 30.0).exp();
            phase += std::f64::consts::TAU * hz / f64::from(RATE);
            *s += (0.6 * phase.sin() * (-time * 12.0).exp()) as f32
                + 0.3 * noise(&mut seed) * (-time * 60.0).exp() as f32;
        }
    }
    out
}

fn audio(samples: Vec<f32>) -> Audio {
    Audio::new(vec![samples], RATE).unwrap()
}

fn options() -> OnsetOptions {
    OnsetOptions::new(2048, 512)
}

#[test]
fn clicks_are_placed_on_their_frame() {
    let at = beats(120.0, 1_000.0, 6.0);
    let input: Vec<(usize, f32)> = at.iter().map(|&t| (t, 0.8)).collect();
    let onsets = audio(clicks(6 * RATE as usize, &input))
        .onsets(&options())
        .unwrap();
    assert!(!onsets.silent);
    assert_eq!(onsets.refine_frames, 64);
    let found: Vec<usize> = onsets.onsets.iter().map(|o| o.frame).collect();
    assert_eq!(found, at);
    for o in &onsets.onsets {
        assert!((o.peak * 512).abs_diff(o.frame) <= 1024);
        assert!(o.strength > 0.5 && o.salience > 0.3, "{o:?}");
    }
}

#[test]
fn click_tracks_at_fractional_tempos() {
    for bpm in [71.3, 97.25, 120.0, 133.7, 174.9] {
        let at = beats(bpm, 3_217.0, 20.0);
        let input: Vec<(usize, f32)> = at.iter().map(|&t| (t, 0.5)).collect();
        let onsets = audio(clicks(20 * RATE as usize, &input))
            .onsets(&options())
            .unwrap();
        assert_eq!(onsets.onsets.len(), at.len(), "{bpm}");
        let tempo = onsets.tempo(&TempoOptions::default()).unwrap();
        assert_eq!(tempo.state, TempoState::Estimated);
        let first = tempo.candidates[0];
        assert!((first.bpm - bpm).abs() < 0.01, "{bpm}: {first:?}");
        assert_eq!(first.relation, TempoRelation::First);
        assert!(first.confidence > 0.99, "{bpm}: {first:?}");
        assert!((first.first_beat - 3_217.0).abs() < 2.0, "{bpm}: {first:?}");
        assert_eq!(first.onsets_on_grid, at.len());
        // Half time, where it is in the range, explains half the onsets.
        if let Some(half) = tempo
            .candidates
            .iter()
            .find(|c| c.relation == TempoRelation::Half)
        {
            assert!(bpm / 2.0 >= 60.0 * 0.97);
            assert!((half.bpm - bpm / 2.0).abs() < 0.01, "{bpm}: {half:?}");
            assert!((half.onset_fit - 0.5).abs() < 0.06, "{bpm}: {half:?}");
            assert!(half.confidence < 0.6);
        }
    }
}

#[test]
fn half_and_double_time_are_both_reported() {
    // Kicks on the beat at 100 BPM and quieter hats between them: 200 BPM eighths.
    let kick = beats(100.0, 2_400.0, 16.0);
    let hats = beats(100.0, 2_400.0 + 14_400.0, 16.0);
    let mut input: Vec<(usize, f32)> = kick.iter().map(|&t| (t, 0.9)).collect();
    input.extend(
        hats.iter()
            .filter(|&&t| t < 16 * RATE as usize)
            .map(|&t| (t, 0.3)),
    );
    let onsets = audio(clicks(16 * RATE as usize, &input))
        .onsets(&options())
        .unwrap();
    assert_eq!(onsets.onsets.len(), input.len());
    let options = TempoOptions {
        min_bpm: 60.0,
        max_bpm: 240.0,
        ..TempoOptions::default()
    };
    let tempo = onsets.tempo(&options).unwrap();
    let first = tempo.candidates[0];
    assert!((first.bpm - 200.0).abs() < 0.01, "{tempo:?}");
    assert!(first.confidence > 0.99);
    let half = tempo
        .candidates
        .iter()
        .find(|c| c.relation == TempoRelation::Half)
        .expect("half time");
    assert!((half.bpm - 100.0).abs() < 0.01);
    // The kicks carry three quarters of the strength: the half-time grid is strong
    // evidence too, and the scores say how strong.
    assert!(half.onset_fit > 0.6 && half.onset_fit < 0.9, "{half:?}");
    assert!((half.first_beat - 2_400.0).abs() < 2.0, "{half:?}");
    // Only kicks: 100 BPM first, with 200 as double time, every other beat empty.
    let kicks: Vec<(usize, f32)> = kick.iter().map(|&t| (t, 0.9)).collect();
    let onsets = audio(clicks(16 * RATE as usize, &kicks))
        .onsets(&self::options())
        .unwrap();
    let tempo = onsets.tempo(&options).unwrap();
    assert!((tempo.candidates[0].bpm - 100.0).abs() < 0.01, "{tempo:?}");
    let double = tempo
        .candidates
        .iter()
        .find(|c| c.relation == TempoRelation::Double)
        .expect("double time");
    assert!((double.bpm - 200.0).abs() < 0.01);
    assert!((double.beat_support - 0.5).abs() < 0.05, "{double:?}");
}

#[test]
fn weak_and_offset_beats() {
    // A loud beat and three beats 18 dB quieter, the grid starting a third of a beat
    // in.
    let at = beats(90.0, 32_000.0 / 3.0 + 500.0, 12.0);
    let input: Vec<(usize, f32)> = at
        .iter()
        .enumerate()
        .map(|(i, &t)| (t, if i % 4 == 0 { 0.8 } else { 0.1 }))
        .collect();
    let onsets = audio(clicks(12 * RATE as usize, &input))
        .onsets(&options())
        .unwrap();
    let found: Vec<usize> = onsets.onsets.iter().map(|o| o.frame).collect();
    assert_eq!(found, at);
    let tempo = onsets.tempo(&TempoOptions::default()).unwrap();
    let first = tempo.candidates[0];
    assert!((first.bpm - 90.0).abs() < 0.01, "{tempo:?}");
    assert!((first.first_beat - at[0] as f64).abs() < 2.0);
    assert!(first.confidence > 0.99);
}

#[test]
fn percussion_with_noise() {
    let at = beats(128.0, 5_000.0, 15.0);
    let onsets = audio(drums(15 * RATE as usize, &at, 7))
        .onsets(&options())
        .unwrap();
    assert_eq!(onsets.onsets.len(), at.len(), "{:?}", onsets.onsets);
    for (o, &t) in onsets.onsets.iter().zip(&at) {
        // Within 2 ms of the hit.
        assert!(o.frame.abs_diff(t) <= 96, "{} against {t}", o.frame);
    }
    let tempo = onsets.tempo(&TempoOptions::default()).unwrap();
    assert!((tempo.candidates[0].bpm - 128.0).abs() < 0.05, "{tempo:?}");
}

#[test]
fn silence_and_too_few_onsets() {
    let silent = audio(vec![0.0; RATE as usize]).onsets(&options()).unwrap();
    assert!(silent.silent);
    assert!(silent.onsets.is_empty());
    assert!(silent.strength.iter().all(|&s| s == 0.0));
    let tempo = silent.tempo(&TempoOptions::default()).unwrap();
    assert_eq!(tempo.state, TempoState::Silent);
    assert!(tempo.candidates.is_empty());
    // Below the silence gate counts as silence.
    let quiet = clicks(RATE as usize, &[(1_000, 1e-6), (30_000, 1e-6)]);
    assert!(audio(quiet).onsets(&options()).unwrap().silent);

    let two = audio(clicks(4 * RATE as usize, &[(10_000, 0.5), (34_000, 0.5)]));
    let onsets = two.onsets(&options()).unwrap();
    assert_eq!(onsets.onsets.len(), 2);
    let tempo = onsets.tempo(&TempoOptions::default()).unwrap();
    assert_eq!(tempo.state, TempoState::Insufficient);
    assert!(tempo.candidates.is_empty());

    let empty = audio(Vec::new()).onsets(&options()).unwrap();
    assert!(empty.silent && empty.strength.is_empty() && empty.input_frames == 0);
}

#[test]
fn a_steady_tone_has_one_onset() {
    let tone: Vec<f32> = (0..3 * RATE as usize)
        .map(|i| {
            if i < 20_000 {
                0.0
            } else {
                0.5 * (std::f32::consts::TAU * 440.0 * i as f32 / RATE as f32).sin()
            }
        })
        .collect();
    let onsets = audio(tone).onsets(&options()).unwrap();
    assert_eq!(onsets.onsets.len(), 1, "{:?}", onsets.onsets);
    assert!(onsets.onsets[0].frame.abs_diff(20_000) <= 64);
}

#[test]
fn min_interval_and_channels() {
    let at = [(10_000, 0.5), (11_000, 0.3), (40_000, 0.5)];
    let input = clicks(RATE as usize, &at);
    let found = |o: &OnsetOptions| -> Vec<usize> {
        audio(input.clone())
            .onsets(o)
            .unwrap()
            .onsets
            .iter()
            .map(|o| o.frame)
            .collect()
    };
    assert_eq!(found(&options()), [10_000, 40_000]);
    let close = OnsetOptions {
        min_interval_s: 0.0,
        ..OnsetOptions::new(512, 128)
    };
    assert_eq!(found(&close), [10_000, 11_000, 40_000]);

    let stereo = Audio::new(vec![input.clone(), vec![0.0; RATE as usize]], RATE).unwrap();
    let left = OnsetOptions {
        channel: Some(0),
        ..options()
    };
    let right = OnsetOptions {
        channel: Some(1),
        ..options()
    };
    assert_eq!(stereo.onsets(&left).unwrap().onsets.len(), 2);
    assert!(stereo.onsets(&right).unwrap().silent);
    assert_eq!(stereo.onsets(&options()).unwrap().onsets.len(), 2);
}

#[test]
fn invalid_options_and_input() {
    let a = audio(vec![0.1; 4_096]);
    let kind = |o: OnsetOptions| a.onsets(&o).unwrap_err().code;
    for o in [
        OnsetOptions::new(1000, 256),
        OnsetOptions::new(8, 4),
        OnsetOptions::new(1024, 0),
        OnsetOptions::new(1024, 2048),
        OnsetOptions {
            channel: Some(1),
            ..options()
        },
        OnsetOptions {
            silence_db: f64::NAN,
            ..options()
        },
        OnsetOptions {
            threshold: 1.5,
            ..options()
        },
        OnsetOptions {
            delta: -0.1,
            ..options()
        },
        OnsetOptions {
            min_interval_s: f64::INFINITY,
            ..options()
        },
    ] {
        assert_eq!(kind(o), ErrorCode::InvalidArgument, "{o:?}");
    }
    // Too much work: the largest frames at a hop of 1.
    let long = audio(vec![0.0; RATE as usize]);
    assert_eq!(
        long.onsets(&OnsetOptions::new(1 << 16, 1))
            .unwrap_err()
            .code,
        ErrorCode::LimitExceeded
    );

    let onsets = a.onsets(&options()).unwrap();
    for t in [
        TempoOptions {
            min_bpm: 0.0,
            ..TempoOptions::default()
        },
        TempoOptions {
            min_bpm: 120.0,
            max_bpm: 120.0,
            ..TempoOptions::default()
        },
        TempoOptions {
            max_bpm: f64::NAN,
            ..TempoOptions::default()
        },
        TempoOptions {
            max_candidates: 0,
            ..TempoOptions::default()
        },
        TempoOptions {
            max_candidates: 17,
            ..TempoOptions::default()
        },
        TempoOptions {
            min_onsets: 1,
            ..TempoOptions::default()
        },
    ] {
        assert_eq!(
            onsets.tempo(&t).unwrap_err().code,
            ErrorCode::InvalidArgument,
            "{t:?}"
        );
    }
}

#[test]
fn results_repeat() {
    let at = beats(110.0, 900.0, 8.0);
    let samples = drums(8 * RATE as usize, &at, 3);
    let a = audio(samples.clone()).onsets(&options()).unwrap();
    let b = audio(samples).onsets(&options()).unwrap();
    assert_eq!(a, b);
    assert_eq!(
        a.tempo(&TempoOptions::default()).unwrap(),
        b.tempo(&TempoOptions::default()).unwrap()
    );
}

#[test]
fn review_regressions() {
    let small = OnsetOptions {
        min_interval_s: f64::MAX,
        ..OnsetOptions::new(16, 16)
    };
    // The largest interval: one onset, no overflow.
    let one = audio(clicks(4_096, &[(16, 0.5), (2_000, 0.5)]));
    assert_eq!(one.onsets(&small).unwrap().onsets.len(), 1);

    // An extreme tempo range is refused or answered, never a panic.
    let at: Vec<(usize, f32)> = beats(120.0, 1_000.0, 4.0)
        .into_iter()
        .map(|t| (t, 0.5))
        .collect();
    let onsets = audio(clicks(4 * RATE as usize, &at))
        .onsets(&options())
        .unwrap();
    let wide = TempoOptions {
        max_bpm: f64::MAX,
        ..TempoOptions::default()
    };
    match onsets.tempo(&wide) {
        Ok(t) => assert!(t.candidates.iter().all(|c| c.bpm.is_finite())),
        Err(e) => assert_eq!(e.code, ErrorCode::LimitExceeded),
    }

    // A quiet click after a very loud one is not rounded away.
    let rate = 1_000;
    let mut loud = vec![0.0f32; 1_024];
    loud[16] = 1e8;
    loud[512] = 0.5;
    let a = Audio::new(vec![loud], rate).unwrap();
    let close = OnsetOptions {
        min_interval_s: 0.0,
        threshold: 0.0,
        delta: 0.0,
        ..OnsetOptions::new(16, 16)
    };
    let found = a.onsets(&close).unwrap();
    assert!(
        found.strength[512 / 16] > 0.0,
        "{:?}",
        &found.strength[28..36]
    );
    assert!(
        found.onsets.iter().any(|o| o.frame == 512),
        "{:?}",
        found.onsets
    );

    // The interval holds between placed onsets.
    let a = Audio::new(vec![clicks(256, &[(21, 0.5), (43, 0.5)])], rate).unwrap();
    let spaced = OnsetOptions {
        min_interval_s: 0.03,
        ..OnsetOptions::new(16, 16)
    };
    let found = a.onsets(&spaced).unwrap();
    for pair in found.onsets.windows(2) {
        assert!(pair[1].frame - pair[0].frame >= 30, "{:?}", found.onsets);
    }

    // Candidates stay in the range asked for.
    let at: Vec<(usize, f32)> = (0..8).map(|k| (100 + k * 512, 0.5)).collect();
    let a = Audio::new(vec![clicks(8 * 512 + 200, &at)], 1_024).unwrap();
    let found = a.onsets(&OnsetOptions::new(16, 16)).unwrap();
    let narrow = TempoOptions {
        min_bpm: 121.0,
        max_bpm: 122.0,
        ..TempoOptions::default()
    };
    let tempo = found.tempo(&narrow).unwrap();
    for c in &tempo.candidates {
        assert!((121.0..=122.0).contains(&c.bpm), "{c:?}");
    }
}

#[test]
fn second_review_regressions() {
    // The interval rounds up: 32.4 ms at 1 kHz keeps one of two clicks 32 frames apart.
    let a = Audio::new(vec![clicks(256, &[(16, 0.5), (48, 0.5)])], 1_000).unwrap();
    let spaced = OnsetOptions {
        min_interval_s: 0.0324,
        ..OnsetOptions::new(16, 16)
    };
    assert_eq!(a.onsets(&spaced).unwrap().onsets.len(), 1);
    // A tempo at the end of the range is kept despite rounding.
    let at: Vec<(usize, f32)> = (0..11).map(|k| (96 + k * 512, 0.5)).collect();
    let a = Audio::new(vec![clicks(11 * 512 + 200, &at)], 1_024).unwrap();
    let found = a.onsets(&OnsetOptions::new(16, 16)).unwrap();
    let tempo = found
        .tempo(&TempoOptions {
            min_bpm: 118.8,
            max_bpm: 120.0,
            ..TempoOptions::default()
        })
        .unwrap();
    assert!(
        tempo
            .candidates
            .iter()
            .any(|c| (c.bpm - 120.0).abs() < 1e-6),
        "{tempo:?}"
    );
}

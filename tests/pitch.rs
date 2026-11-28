use audiobox::analyze::{PitchOptions, PitchState, PitchTrack};
use audiobox::{Audio, ErrorCode};
use std::f64::consts::PI;

const RATE: u32 = 48_000;

fn mono(samples: Vec<f32>) -> Audio {
    Audio::new(vec![samples], RATE).unwrap()
}

/// A tone whose frequency at time `t` (s) is `pitch(t)`, with harmonics
/// `(number, amplitude)`, `seconds` long. The phase follows the frequency.
fn tone(seconds: f64, harmonics: &[(u32, f64)], pitch: impl Fn(f64) -> f64) -> Vec<f32> {
    let mut phase = 0.0;
    (0..(seconds * RATE as f64) as usize)
        .map(|i| {
            let t = i as f64 / RATE as f64;
            let value: f64 = harmonics
                .iter()
                .map(|&(k, a)| a * (k as f64 * phase).sin())
                .sum();
            phase += 2.0 * PI * pitch(t) / RATE as f64;
            value as f32
        })
        .collect()
}

fn track(samples: Vec<f32>, options: PitchOptions) -> PitchTrack {
    mono(samples).pitch_track(&options).unwrap()
}

fn cents(a: f64, b: f64) -> f64 {
    1200.0 * (a / b).log2()
}

/// The time of a frame's middle, in seconds.
fn middle(track: &PitchTrack, i: usize) -> f64 {
    (track.frames[i].start_frame + track.span_frames / 2) as f64 / RATE as f64
}

#[test]
fn isolated_tones_have_their_pitch() {
    for f in [82.41, 110.0, 220.0, 440.0, 880.0, 1760.0] {
        let t = track(
            tone(0.5, &[(1, 0.5)], |_| f),
            PitchOptions::new(60.0, 2000.0, 480),
        );
        for frame in &t.frames {
            assert_eq!(frame.state, PitchState::Voiced, "{f} Hz: {frame:?}");
            let p = frame.frequency_hz.unwrap();
            assert!(cents(p, f).abs() < 5.0, "{f} Hz: {p}");
            assert!(frame.confidence > 0.95, "{f} Hz: {frame:?}");
        }
    }
}

#[test]
fn harmonic_rich_notes_have_their_fundamental() {
    // A band-limited sawtooth and a reed-like tone with odd harmonics.
    let saw: Vec<(u32, f64)> = (1..=30).map(|k| (k, 0.5 / k as f64)).collect();
    let odd: Vec<(u32, f64)> = (0..10)
        .map(|k| (2 * k + 1, 0.5 / (2 * k + 1) as f64))
        .collect();
    for (harmonics, f) in [(&saw, 147.0), (&saw, 523.25), (&odd, 196.0)] {
        let t = track(
            tone(0.5, harmonics, |_| f),
            PitchOptions::new(60.0, 2000.0, 480),
        );
        let p = t.median_frequency(0..t.input_frames).unwrap().unwrap();
        assert!(cents(p, f).abs() < 5.0, "{f} Hz: {p}");
        assert!(t.frames.iter().all(|f| f.state == PitchState::Voiced));
    }
}

#[test]
fn slides_and_vibrato_are_followed() {
    // A glide from 220 to 440 Hz in one second, even in cents.
    let glide = |t: f64| 220.0 * 2f64.powf(t);
    let t = track(
        tone(1.0, &[(1, 0.5), (2, 0.2)], glide),
        PitchOptions::new(100.0, 1000.0, 480),
    );
    for i in 0..t.frames.len() {
        let p = t.frames[i].frequency_hz.unwrap();
        let expected = glide(middle(&t, i));
        assert!(cents(p, expected).abs() < 15.0, "{i}: {p} vs {expected}");
    }
    // 440 Hz with ±50 cents of vibrato at 5 Hz.
    let vibrato = |t: f64| 440.0 * 2f64.powf(50.0 / 1200.0 * (2.0 * PI * 5.0 * t).sin());
    let t = track(
        tone(1.0, &[(1, 0.5)], vibrato),
        PitchOptions::new(100.0, 1000.0, 240),
    );
    let mut deviation = (0.0f64, 0.0f64);
    for i in 0..t.frames.len() {
        let p = t.frames[i].frequency_hz.unwrap();
        let expected = vibrato(middle(&t, i));
        assert!(cents(p, expected).abs() < 15.0, "{i}: {p} vs {expected}");
        let c = cents(p, 440.0);
        deviation = (deviation.0.min(c), deviation.1.max(c));
    }
    assert!(deviation.0 < -40.0 && deviation.1 > 40.0, "{deviation:?}");
}

#[test]
fn noise_and_rests_have_no_pitch() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let noise: Vec<f32> = (0..24_000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            ((seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5) as f32
        })
        .collect();
    let t = track(noise, PitchOptions::new(60.0, 2000.0, 480));
    let voiced = t
        .frames
        .iter()
        .filter(|f| f.state == PitchState::Voiced)
        .count();
    assert!(
        voiced * 20 <= t.frames.len(),
        "{voiced} of {}",
        t.frames.len()
    );
    for frame in &t.frames {
        assert_eq!(
            frame.frequency_hz.is_some(),
            frame.state == PitchState::Voiced
        );
    }

    // A note, a rest, a note.
    let mut samples = tone(0.3, &[(1, 0.5)], |_| 330.0);
    samples.extend(vec![0.0; 14_400]);
    samples.extend(tone(0.3, &[(1, 0.5)], |_| 330.0));
    let t = track(samples, PitchOptions::new(60.0, 2000.0, 480));
    let rest = 14_400..28_800;
    let mut silent = 0;
    for frame in &t.frames {
        // Frames whose first period lies in the rest.
        let heard = frame.start_frame..frame.start_frame + t.span_frames / 2;
        if rest.contains(&heard.start) && rest.contains(&(heard.end - 1)) {
            assert_eq!(frame.state, PitchState::Silent, "{frame:?}");
            assert_eq!((frame.frequency_hz, frame.confidence), (None, 0.0));
            assert_eq!(frame.alternative, None);
            silent += 1;
        }
    }
    assert!(silent > 20, "{silent}");
}

#[test]
fn a_change_of_register_is_followed() {
    let mut samples = tone(0.5, &[(1, 0.5), (2, 0.2)], |_| 110.0);
    samples.extend(tone(0.5, &[(1, 0.5), (2, 0.2)], |_| 880.0));
    let t = track(samples, PitchOptions::new(60.0, 2000.0, 480));
    for frame in &t.frames {
        let end = frame.start_frame + t.span_frames;
        let expected = if end <= 24_000 {
            110.0
        } else if frame.start_frame >= 24_000 {
            880.0
        } else {
            // Frames that straddle the change.
            continue;
        };
        let p = frame.frequency_hz.unwrap();
        assert!(cents(p, expected).abs() < 5.0, "{frame:?}");
    }
}

#[test]
fn chords_and_octaves_show_in_confidence_and_alternatives() {
    let options = PitchOptions::new(60.0, 2000.0, 480);
    // A fifth (220 + 330 Hz) repeats at 110 Hz: that is the period found.
    let fifth = track(tone(0.5, &[(2, 0.4), (3, 0.4)], |_| 110.0), options);
    let p = fifth
        .median_frequency(0..fifth.input_frames)
        .unwrap()
        .unwrap();
    assert!(cents(p, 110.0).abs() < 5.0, "{p}");
    // Two tones a tritone apart, an irrational ratio: no common period.
    let mut a = tone(0.5, &[(1, 0.4)], |_| 220.0);
    for (s, b) in a
        .iter_mut()
        .zip(tone(0.5, &[(1, 0.4)], |_| 220.0 * 2f64.sqrt()))
    {
        *s += b;
    }
    let tritone = track(a, options);
    let pure = track(tone(0.5, &[(1, 0.4)], |_| 220.0), options);
    let mean =
        |t: &PitchTrack| t.frames.iter().map(|f| f.confidence).sum::<f64>() / t.frames.len() as f64;
    assert!(
        mean(&tritone) < mean(&pure) - 0.05,
        "{} vs {}",
        mean(&tritone),
        mean(&pure)
    );
    // A weak fundamental under a strong octave: the other octave is the alternative.
    let octave = track(tone(0.5, &[(1, 0.05), (2, 0.5)], |_| 220.0), options);
    for frame in &octave.frames {
        let p = frame.frequency_hz.unwrap();
        let other = frame.alternative.unwrap().frequency_hz;
        let pair = if p < other { (p, other) } else { (other, p) };
        assert!(
            cents(pair.0, 220.0).abs() < 5.0 && cents(pair.1, 440.0).abs() < 5.0,
            "{frame:?}"
        );
    }
}

#[test]
fn median_smoothing_removes_a_lone_wrong_frame() {
    // A 3 ms burst of 1 kHz inside a 220 Hz note.
    let mut samples = tone(0.4, &[(1, 0.5)], |_| 220.0);
    let burst = tone(0.003, &[(1, 0.5)], |_| 1000.0);
    samples[9600..9600 + burst.len()].copy_from_slice(&burst);
    let options = PitchOptions {
        median: 5,
        ..PitchOptions::new(100.0, 2000.0, 480)
    };
    let smooth = track(samples.clone(), options);
    let raw = track(
        samples,
        PitchOptions {
            median: 1,
            ..options
        },
    );
    let worst = |t: &PitchTrack| {
        t.frames
            .iter()
            .filter_map(|f| f.frequency_hz)
            .map(|p| cents(p, 220.0).abs())
            .fold(0.0, f64::max)
    };
    assert!(worst(&smooth) <= worst(&raw));
    assert!(worst(&smooth) < 20.0, "{}", worst(&smooth));
    assert_eq!(smooth.options.median, 5);
}

#[test]
fn short_empty_and_repeated_inputs() {
    let options = PitchOptions::new(100.0, 1000.0, 100);
    let empty = Audio::new(vec![Vec::new()], RATE).unwrap();
    let t = empty.pitch_track(&options).unwrap();
    assert!(t.frames.is_empty());
    assert_eq!(t.median_frequency(0..0).unwrap(), None);
    // Shorter than a frame (two periods of 100 Hz and the margin, 962 frames):
    // one padded frame.
    let t = track(tone(0.005, &[(1, 0.5)], |_| 440.0), options);
    assert_eq!(t.frames.len(), 1);
    assert_eq!(t.span_frames, 962);
    // Whole frames only: none starts past the last whole one.
    let t = track(tone(0.1, &[(1, 0.5)], |_| 440.0), options);
    assert_eq!(t.frames.len(), (4800 - 962) / 100 + 1);
    assert!(t.frames.iter().all(|f| f.start_frame + 962 <= 4800));
    // The same input, the same track.
    let samples = tone(0.2, &[(1, 0.5), (3, 0.1)], |_| 300.0);
    assert_eq!(track(samples.clone(), options), track(samples, options));
}

#[test]
fn bad_arguments_are_refused() {
    let audio = mono(vec![0.5; 2000]);
    let options = PitchOptions::new(100.0, 1000.0, 100);
    let code = |o: PitchOptions| audio.pitch_track(&o).unwrap_err().code;
    for bad in [
        PitchOptions {
            min_hz: 0.0,
            ..options
        },
        PitchOptions {
            min_hz: f64::NAN,
            ..options
        },
        PitchOptions {
            min_hz: 5.0,
            ..options
        },
        PitchOptions {
            max_hz: 100.0,
            ..options
        },
        PitchOptions {
            max_hz: 6_000.1,
            ..options
        },
        PitchOptions { hop: 0, ..options },
        PitchOptions {
            threshold: 0.0,
            ..options
        },
        PitchOptions {
            threshold: 1.0,
            ..options
        },
        PitchOptions {
            silence_db: f64::NEG_INFINITY,
            ..options
        },
        PitchOptions {
            channel: Some(1),
            ..options
        },
        PitchOptions {
            median: 2,
            ..options
        },
        PitchOptions {
            median: 17,
            ..options
        },
    ] {
        assert_eq!(code(bad), ErrorCode::InvalidArgument, "{bad:?}");
    }
    let t = audio.pitch_track(&options).unwrap();
    assert_eq!(
        t.median_frequency(0..2001).unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    // One analysis frame more than the cap, which is checked before the work.
    let long = Audio::new(vec![vec![0.0; (1 << 20) + 962]], RATE).unwrap();
    let error = long
        .pitch_track(&PitchOptions::new(100.0, 1000.0, 1))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(error.message, "Too many pitch analysis frames");
    // The work limit, 2^37, at its edge: at 20 Hz a frame spans 4807 frames,
    // integrates over 2399 and transforms 8192, so 39926 frames ×
    // (8192 × (13 + 1) + 16 × 2^16 + 950 × 2399) fit and one more does not. The input
    // is silent, so nothing is transformed.
    for (frames, fits) in [(39926, true), (39927, false)] {
        let long = Audio::new(vec![vec![0.0; frames + 4806]], RATE).unwrap();
        let result = long.pitch_track(&PitchOptions::new(20.0, 1000.0, 1));
        match fits {
            true => assert_eq!(result.unwrap().frames.len(), frames),
            false => assert_eq!(result.unwrap_err().code, ErrorCode::LimitExceeded),
        }
    }
    // A shorter frame: 100 Hz to 2 kHz spans 962 frames, integrates over 479 and
    // transforms 1024, so 90725 frames × (1024 × (10 + 1) + 16 × 2^16 + 950 ×
    // 479) fit and one more does not.
    for (frames, fits) in [(90725, true), (90726, false)] {
        let long = Audio::new(vec![vec![0.0; frames + 961]], RATE).unwrap();
        let result = long.pitch_track(&PitchOptions::new(100.0, 2000.0, 1));
        match fits {
            true => assert_eq!(result.unwrap().frames.len(), frames),
            false => assert_eq!(result.unwrap_err().code, ErrorCode::LimitExceeded),
        }
    }
}

/// The evaluation recorded in `docs/sound-measurements.md`: the largest error in
/// cents and the voiced share per fixture, all generated here and free to share.
#[test]
fn evaluation_on_generated_fixtures() {
    let options = PitchOptions::new(60.0, 2000.0, 480);
    let saw: Vec<(u32, f64)> = (1..=30).map(|k| (k, 0.5 / k as f64)).collect();
    let cases: Vec<(&str, Vec<f32>, f64)> = vec![
        ("sine 82.41 Hz", tone(1.0, &[(1, 0.5)], |_| 82.41), 82.41),
        ("sine 440 Hz", tone(1.0, &[(1, 0.5)], |_| 440.0), 440.0),
        ("sine 1760 Hz", tone(1.0, &[(1, 0.5)], |_| 1760.0), 1760.0),
        ("sawtooth 147 Hz", tone(1.0, &saw, |_| 147.0), 147.0),
        ("sawtooth 523.25 Hz", tone(1.0, &saw, |_| 523.25), 523.25),
    ];
    for (name, samples, f) in cases {
        let t = track(samples, options);
        let voiced = t
            .frames
            .iter()
            .filter(|f| f.state == PitchState::Voiced)
            .count();
        let worst = t
            .frames
            .iter()
            .filter_map(|f| f.frequency_hz)
            .map(|p| cents(p, f).abs())
            .fold(0.0, f64::max);
        eprintln!(
            "{name}: {voiced}/{} voiced, worst {worst:.3} cents",
            t.frames.len()
        );
        assert_eq!(voiced, t.frames.len(), "{name}");
        assert!(worst < 5.0, "{name}: {worst}");
    }
}

#[test]
fn pitches_stay_within_the_range() {
    let options = PitchOptions::new(60.0, 2000.0, 480);
    // Just outside the range: no pitch, rather than the nearest one in it.
    for f in [55.0, 2050.0] {
        let t = track(tone(0.5, &[(1, 0.5)], |_| f), options);
        for frame in &t.frames {
            assert_ne!(frame.state, PitchState::Voiced, "{f} Hz: {frame:?}");
            assert_eq!(frame.frequency_hz, None);
        }
    }
    // Just inside it: the pitch.
    for f in [62.0, 1950.0] {
        let t = track(tone(0.5, &[(1, 0.5)], |_| f), options);
        let p = t.median_frequency(0..t.input_frames).unwrap().unwrap();
        assert!(cents(p, f).abs() < 5.0, "{f} Hz: {p}");
    }
}

#[test]
fn a_constant_level_is_silence() {
    // A level stuck at one value, or a DC offset alone, has no period.
    for level in [0.5f32, -0.01] {
        let t = track(vec![level; 9600], PitchOptions::new(60.0, 2000.0, 480));
        for frame in &t.frames {
            assert_eq!(frame.state, PitchState::Silent, "{frame:?}");
        }
    }
    // A tone on a DC offset keeps its pitch.
    let shifted: Vec<f32> = tone(0.3, &[(1, 0.3)], |_| 330.0)
        .iter()
        .map(|s| s + 0.4)
        .collect();
    let t = track(shifted, PitchOptions::new(60.0, 2000.0, 480));
    let p = t.median_frequency(0..t.input_frames).unwrap().unwrap();
    assert!(cents(p, 330.0).abs() < 5.0, "{p}");
}

#[test]
fn alternatives_appear_only_for_voiced_frames_with_a_real_rival() {
    let options = PitchOptions::new(60.0, 2000.0, 480);
    // A clean sine repeats every two periods too: that is not a rival.
    let t = track(tone(0.5, &[(1, 0.5)], |_| 220.0), options);
    for frame in &t.frames {
        if let Some(alternative) = frame.alternative {
            assert!(
                (alternative.frequency_hz / 110.0 - 1.0).abs() > 0.03,
                "{frame:?}"
            );
        }
    }
    // Noise: no pitch and no alternative.
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let noise: Vec<f32> = (0..24_000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            ((seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5) as f32
        })
        .collect();
    for frame in &track(noise, options).frames {
        if frame.state != PitchState::Voiced {
            assert_eq!(frame.alternative, None, "{frame:?}");
        }
    }
}

#[test]
fn pitches_at_the_ends_of_the_range_are_found() {
    // The range's own ends: the dips sit on its first and last lags.
    let options = PitchOptions::new(60.0, 2000.0, 480);
    for f in [60.0, 60.05, 1990.0, 1999.0] {
        let t = track(tone(0.5, &[(1, 0.5)], |_| f), options);
        for frame in &t.frames {
            assert_eq!(frame.state, PitchState::Voiced, "{f} Hz: {frame:?}");
            assert!(
                cents(frame.frequency_hz.unwrap(), f).abs() < 5.0,
                "{f} Hz: {frame:?}"
            );
        }
    }
}

#[test]
fn a_period_above_the_range_gives_no_pitch() {
    // YIN takes the first dip below the threshold. When its period is above the
    // range, the frame has no pitch rather than one of the period's multiples:
    // a sine above the range repeats at twice and four times its period too.
    let options = PitchOptions::new(60.0, 430.0, 480);
    for f in [500.0, 1000.0] {
        let t = track(tone(0.5, &[(1, 0.5)], |_| f), options);
        for frame in &t.frames {
            assert_ne!(frame.state, PitchState::Voiced, "{f} Hz: {frame:?}");
        }
    }
    let t = track(
        tone(0.3, &[(1, 0.5)], |_| 5050.0),
        PitchOptions::new(60.0, 2000.0, 480),
    );
    for frame in &t.frames {
        assert_ne!(frame.state, PitchState::Voiced, "{frame:?}");
    }
    // A weak fundamental in the range under a strong harmonic above it is a
    // limit of the method: no pitch. A ceiling above the harmonic gives it, with
    // the fundamental as the alternative.
    let weak = tone(0.5, &[(1, 0.05), (2, 0.5)], |_| 220.0);
    for frame in &track(weak.clone(), options).frames {
        assert_ne!(frame.state, PitchState::Voiced, "{frame:?}");
    }
    for frame in &track(weak, PitchOptions::new(60.0, 1000.0, 480)).frames {
        let other = frame.alternative.unwrap().frequency_hz;
        assert!(
            cents(frame.frequency_hz.unwrap(), 440.0).abs() < 5.0,
            "{frame:?}"
        );
        assert!(cents(other, 220.0).abs() < 5.0, "{frame:?}");
    }
    // A tone just below the range: no pitch, and no confidence from the slope
    // into the end of the range.
    let t = track(
        tone(0.5, &[(1, 0.5)], |_| 59.0),
        PitchOptions::new(60.0, 2000.0, 480),
    );
    for frame in &t.frames {
        assert_ne!(frame.state, PitchState::Voiced, "{frame:?}");
        assert!(frame.confidence < 0.5, "{frame:?}");
    }
}

#[test]
fn alternatives_stay_within_the_range() {
    // A strong octave above the range: it is not offered as the alternative.
    let options = PitchOptions::new(60.0, 300.0, 480);
    let t = track(tone(0.5, &[(1, 0.1), (2, 0.5)], |_| 220.0), options);
    for frame in &t.frames {
        if let Some(alternative) = frame.alternative {
            let f = alternative.frequency_hz;
            assert!((60.0..=300.0).contains(&f), "{frame:?}");
        }
    }
}

#[test]
fn high_clean_tones_have_no_rival() {
    // Short periods, a few samples long: the depths between samples decide.
    let options = PitchOptions::new(100.0, 6000.0, 480);
    for f in [3000.0, 3840.0] {
        let t = track(tone(0.3, &[(1, 0.5)], |_| f), options);
        for frame in &t.frames {
            assert_eq!(frame.state, PitchState::Voiced, "{f} Hz: {frame:?}");
            assert!(
                cents(frame.frequency_hz.unwrap(), f).abs() < 5.0,
                "{f} Hz: {frame:?}"
            );
            if let Some(alternative) = frame.alternative {
                assert!(
                    alternative.confidence < frame.confidence - 0.01,
                    "{f} Hz: {frame:?}"
                );
            }
        }
    }
}

#[test]
fn high_tones_at_the_top_of_the_range_and_strict_thresholds() {
    // A 12-sample period at the top of the range.
    let t = track(
        tone(0.3, &[(1, 0.5)], |_| 4000.0),
        PitchOptions::new(60.0, 4000.0, 480),
    );
    for frame in &t.frames {
        assert_eq!(frame.state, PitchState::Voiced, "{frame:?}");
        assert!(
            cents(frame.frequency_hz.unwrap(), 4000.0).abs() < 5.0,
            "{frame:?}"
        );
    }
    // A strict threshold is applied to the refined depth: still the fundamental.
    let strict = PitchOptions {
        threshold: 0.02,
        ..PitchOptions::new(100.0, 6000.0, 480)
    };
    for frame in &track(tone(0.3, &[(1, 0.5)], |_| 3840.0), strict).frames {
        assert_eq!(frame.state, PitchState::Voiced, "{frame:?}");
        assert!(
            cents(frame.frequency_hz.unwrap(), 3840.0).abs() < 5.0,
            "{frame:?}"
        );
    }
    // A clean 5050 Hz sine, a 9.5-sample period: its repeats are no rival.
    let t = track(
        tone(0.3, &[(1, 0.5)], |_| 5050.0),
        PitchOptions::new(100.0, 6000.0, 480),
    );
    for frame in &t.frames {
        assert_eq!(frame.state, PitchState::Voiced, "{frame:?}");
        assert!(
            cents(frame.frequency_hz.unwrap(), 5050.0).abs() < 5.0,
            "{frame:?}"
        );
        assert_eq!(frame.alternative, None, "{frame:?}");
    }
}

#[test]
fn short_periods_and_the_margins_of_the_range() {
    let sine = |f: f64, rate: u32, seconds: f64| -> Audio {
        let samples = (0..(seconds * rate as f64) as usize)
            .map(|i| (0.5 * (2.0 * PI * f * i as f64 / rate as f64).sin()) as f32)
            .collect();
        Audio::new(vec![samples], rate).unwrap()
    };
    // The ceiling is at most an 8-sample period: 2 kHz at 16 kHz.
    let low_rate = sine(1998.0, 16_000, 0.3);
    assert_eq!(
        low_rate
            .pitch_track(&PitchOptions::new(60.0, 2500.0, 160))
            .unwrap_err()
            .code,
        ErrorCode::InvalidArgument
    );
    let t = low_rate
        .pitch_track(&PitchOptions::new(60.0, 2000.0, 160))
        .unwrap();
    for frame in &t.frames {
        assert_eq!(frame.state, PitchState::Voiced, "{frame:?}");
        assert!(
            cents(frame.frequency_hz.unwrap(), 1998.0).abs() < 5.0,
            "{frame:?}"
        );
    }
    // Tones above the range, of a few samples per period, whose first dip
    // refines too shallow: still no pitch, rather than a repeat.
    for (f, rate, max_hz) in [(4500.0, 16_000, 2000.0), (7700.0, 48_000, 6000.0)] {
        let t = sine(f, rate, 0.3)
            .pitch_track(&PitchOptions::new(100.0, max_hz, 480))
            .unwrap();
        for frame in &t.frames {
            assert_ne!(frame.state, PitchState::Voiced, "{f} Hz: {frame:?}");
        }
    }
    // Within the margin below the floor: set to it.
    let t = track(
        tone(0.5, &[(1, 0.5)], |_| 59.9),
        PitchOptions::new(60.0, 2000.0, 480),
    );
    for frame in &t.frames {
        assert_eq!(frame.state, PitchState::Voiced, "{frame:?}");
        assert_eq!(frame.frequency_hz, Some(60.0), "{frame:?}");
    }
}

#[test]
fn strong_second_harmonics_short_ranges_and_strict_thresholds() {
    let sine = |f: f64, rate: u32| -> Audio {
        let samples = (0..(0.3 * rate as f64) as usize)
            .map(|i| (0.5 * (2.0 * PI * f * i as f64 / rate as f64).sin()) as f32)
            .collect();
        Audio::new(vec![samples], rate).unwrap()
    };
    // A strong second harmonic above the range does not hide the fundamental
    // when its own dip misses the threshold.
    let t = track(
        tone(0.5, &[(1, 0.17), (2, 0.5)], |_| 220.0),
        PitchOptions::new(60.0, 430.0, 480),
    );
    for frame in &t.frames {
        assert_eq!(frame.state, PitchState::Voiced, "{frame:?}");
        assert!(
            cents(frame.frequency_hz.unwrap(), 220.0).abs() < 5.0,
            "{frame:?}"
        );
    }
    // Within the margin below a 50 Hz floor, a dip past the floor's lag.
    let t = track(
        tone(0.5, &[(1, 0.5)], |_| 49.86),
        PitchOptions::new(50.0, 2000.0, 480),
    );
    for frame in &t.frames {
        assert_eq!(frame.frequency_hz, Some(50.0), "{frame:?}");
    }
    // A strict threshold and a tone above the range: no octave error.
    let strict = PitchOptions {
        threshold: 0.02,
        ..PitchOptions::new(60.0, 2000.0, 160)
    };
    for frame in &sine(3520.0, 16_000).pitch_track(&strict).unwrap().frames {
        assert_ne!(frame.state, PitchState::Voiced, "{frame:?}");
    }
    // A range of short periods alone: 1998 Hz at 16 kHz, 1.5 to 2 kHz.
    let t = sine(1998.0, 16_000)
        .pitch_track(&PitchOptions::new(1500.0, 2000.0, 160))
        .unwrap();
    for frame in &t.frames {
        assert_eq!(frame.state, PitchState::Voiced, "{frame:?}");
        assert!(
            cents(frame.frequency_hz.unwrap(), 1998.0).abs() < 5.0,
            "{frame:?}"
        );
    }
}

#[test]
fn short_periods_are_refined_before_the_threshold() {
    let at = |parts: &[(f64, f64)], rate: u32| -> Audio {
        let samples = (0..(0.3 * rate as f64) as usize)
            .map(|i| {
                parts
                    .iter()
                    .map(|&(f, a)| a * (2.0 * PI * f * i as f64 / rate as f64).sin())
                    .sum::<f64>() as f32
            })
            .collect();
        Audio::new(vec![samples], rate).unwrap()
    };
    // B♭6 at 16 kHz with strong second and third harmonics: its own pitch, not
    // the octave below, though its dip's parabola is above the threshold.
    let f = 1864.655;
    let note = at(&[(f, 0.3), (2.0 * f, 0.5), (3.0 * f, 0.5)], 16_000);
    let t = note
        .pitch_track(&PitchOptions::new(60.0, 2000.0, 160))
        .unwrap();
    for frame in &t.frames {
        assert_eq!(frame.state, PitchState::Voiced, "{frame:?}");
        assert!(
            cents(frame.frequency_hz.unwrap(), f).abs() < 5.0,
            "{frame:?}"
        );
    }
    // A voiced frame's refined dip is below the threshold: G6 and B6 together.
    let dyad = at(&[(1567.98, 0.4), (1975.53, 0.4)], 16_000);
    let t = dyad
        .pitch_track(&PitchOptions::new(60.0, 2000.0, 160))
        .unwrap();
    for frame in t.frames.iter().filter(|f| f.state == PitchState::Voiced) {
        assert!(frame.confidence > 0.85, "{frame:?}");
    }
    // In the margin above a ceiling of 1 kHz (48 samples): set to the ceiling.
    let t = track(
        tone(0.3, &[(1, 0.5)], |_| 1002.0),
        PitchOptions::new(100.0, 1000.0, 480),
    );
    for frame in &t.frames {
        assert_eq!(frame.frequency_hz, Some(1000.0), "{frame:?}");
    }
}

#[test]
fn above_the_range_transients_and_octave_alternatives() {
    let at = |parts: &[(f64, f64)], rate: u32| -> Audio {
        let samples = (0..(0.3 * rate as f64) as usize)
            .map(|i| {
                parts
                    .iter()
                    .map(|&(f, a)| a * (2.0 * PI * f * i as f64 / rate as f64).sin())
                    .sum::<f64>() as f32
            })
            .collect();
        Audio::new(vec![samples], rate).unwrap()
    };
    // B♭6 above a 1 kHz ceiling at 16 kHz: no pitch, not the octave below.
    let f = 1864.655;
    let note = at(&[(f, 0.3), (2.0 * f, 0.5), (3.0 * f, 0.5)], 16_000);
    let t = note
        .pitch_track(&PitchOptions::new(60.0, 1000.0, 160))
        .unwrap();
    for frame in &t.frames {
        assert_ne!(frame.state, PitchState::Voiced, "{frame:?}");
    }
    // A 3 kHz ping that dies away in half a millisecond, every 50 ms: no
    // confident pitch from the quiet part of a frame.
    let samples: Vec<f32> = (0..24_000)
        .map(|i| {
            let t = (i % 2400) as f64 / RATE as f64;
            (0.5 * (-t / 0.0005).exp() * (2.0 * PI * 3000.0 * t).sin()) as f32
        })
        .collect();
    let t = track(samples, PitchOptions::new(60.0, 2000.0, 480));
    for frame in t.frames.iter().filter(|f| f.state == PitchState::Voiced) {
        assert!(frame.confidence < 0.99, "{frame:?}");
    }
    // The alternative is the other octave only: a strong octave above the range
    // leaves no rival at its odd repeats.
    let t = track(
        tone(0.5, &[(1, 0.15), (2, 0.5)], |_| 220.0),
        PitchOptions::new(60.0, 430.0, 480),
    );
    for frame in &t.frames {
        let p = frame.frequency_hz.unwrap();
        assert!(cents(p, 220.0).abs() < 5.0, "{frame:?}");
        if let Some(other) = frame.alternative {
            let ratio = other.frequency_hz / p;
            assert!(
                (ratio / 2.0 - 1.0).abs() < 0.06 || (ratio * 2.0 - 1.0).abs() < 0.06,
                "{frame:?}"
            );
        }
    }
}

#[test]
fn strict_and_loose_thresholds_attacks_and_the_upper_margin() {
    let at = |parts: &[(f64, f64)], rate: u32| -> Audio {
        let samples = (0..(0.3 * rate as f64) as usize)
            .map(|i| {
                parts
                    .iter()
                    .map(|&(f, a)| a * (2.0 * PI * f * i as f64 / rate as f64).sin())
                    .sum::<f64>() as f32
            })
            .collect();
        Audio::new(vec![samples], rate).unwrap()
    };
    // F6 with a strong fifth harmonic at 16 kHz and a strict threshold: its own
    // pitch under a 2 kHz ceiling, none under 1 kHz, never the octave below.
    let f = 1396.913;
    let note = at(&[(f, 0.4), (5.0 * f, 0.5)], 16_000);
    for (max_hz, voiced) in [(2000.0, true), (1000.0, false)] {
        let strict = PitchOptions {
            threshold: 0.02,
            ..PitchOptions::new(60.0, max_hz, 160)
        };
        for frame in &note.pitch_track(&strict).unwrap().frames {
            assert_eq!(frame.state == PitchState::Voiced, voiced, "{frame:?}");
            if let Some(p) = frame.frequency_hz {
                assert!(cents(p, f).abs() < 5.0, "{frame:?}");
            }
        }
    }
    // A loose threshold: lag 1 is no dip, so a clean tone keeps its pitch.
    let loose = PitchOptions {
        threshold: 0.65,
        ..PitchOptions::new(60.0, 2000.0, 480)
    };
    for frame in &track(tone(0.3, &[(1, 0.5)], |_| 440.0), loose).frames {
        assert!(
            cents(frame.frequency_hz.unwrap(), 440.0).abs() < 5.0,
            "{frame:?}"
        );
    }
    // An attack whose pitch and level fall within the first frame is judged by
    // the whole window, not its settled part.
    let attack: Vec<f32> = {
        let mut phase = 0.0;
        (0..9600)
            .map(|i| {
                let t = i as f64 / RATE as f64;
                let decay = (-t / 0.0015).exp();
                let f = 1760.0 * (1.0 + decay);
                let a = 0.10 + 0.15 * decay;
                phase += 2.0 * PI * f / RATE as f64;
                (a * phase.sin()) as f32
            })
            .collect()
    };
    let first = track(attack, PitchOptions::new(60.0, 2000.0, 480)).frames[0];
    assert!(
        first.state != PitchState::Voiced || first.confidence < 0.95,
        "{first:?}"
    );
    // The octave at the top of a 26–55 Hz range, within its margin, is offered.
    let t = track(
        tone(0.5, &[(1, 0.11), (2, 0.35)], |_| 27.5),
        PitchOptions::new(26.0, 55.0, 480),
    );
    let frame = t.frames[0];
    assert!(
        cents(frame.frequency_hz.unwrap(), 27.5).abs() < 5.0,
        "{frame:?}"
    );
    let other = frame.alternative.unwrap().frequency_hz;
    assert!(cents(other, 55.0).abs() < 10.0, "{frame:?}");
}

#[test]
fn many_short_dips_and_a_loud_onset() {
    let rate = 16_000u32;
    let at = |parts: &[(f64, f64)]| -> Vec<f32> {
        (0..(0.3 * rate as f64) as usize)
            .map(|i| {
                parts
                    .iter()
                    .map(|&(f, a)| a * (2.0 * PI * f * i as f64 / rate as f64).sin())
                    .sum::<f64>() as f32
            })
            .collect()
    };
    // G5 with strong sixth and seventh harmonics: their many short dips do not
    // keep the fundamental from being refined.
    let f = 783.991;
    let note = Audio::new(vec![at(&[(f, 0.3), (6.0 * f, 0.45), (7.0 * f, 0.5)])], rate).unwrap();
    for (max_hz, voiced) in [(2000.0, true), (700.0, false)] {
        let t = note
            .pitch_track(&PitchOptions::new(60.0, max_hz, 160))
            .unwrap();
        for frame in &t.frames {
            assert_eq!(frame.state == PitchState::Voiced, voiced, "{frame:?}");
            if let Some(p) = frame.frequency_hz {
                assert!(cents(p, f).abs() < 5.0, "{frame:?}");
            }
        }
    }
    // A loud 2 kHz click at the start of a quiet G5: the first frame is judged
    // with the click.
    let mut samples = at(&[(f, 0.1)]);
    for (i, s) in samples.iter_mut().enumerate().take(200) {
        let t = i as f64 / rate as f64;
        *s += (0.8 * (-t / 0.0004).exp() * (2.0 * PI * 2000.0 * t).sin()) as f32;
    }
    let first = Audio::new(vec![samples], rate)
        .unwrap()
        .pitch_track(&PitchOptions::new(60.0, 2000.0, 160))
        .unwrap()
        .frames[0];
    assert!(
        first.state != PitchState::Voiced || first.confidence < 0.9,
        "{first:?}"
    );
}

#[test]
fn exact_search_decides_dc_offsets_cancel() {
    let rate = 16_000u32;
    let sine = |f: f64, rate: u32| -> Vec<f32> {
        (0..(0.3 * rate as f64) as usize)
            .map(|i| (0.5 * (2.0 * PI * f * i as f64 / rate as f64).sin()) as f32)
            .collect()
    };
    // G5 at the floor of a narrow range: the exact period, not the table's
    // estimate, decides the range.
    let f = 783.991;
    let t = Audio::new(vec![sine(f, rate)], rate)
        .unwrap()
        .pitch_track(&PitchOptions::new(f, 980.0, 160))
        .unwrap();
    for frame in &t.frames {
        assert_eq!(frame.state, PitchState::Voiced, "{frame:?}");
        assert!(
            cents(frame.frequency_hz.unwrap(), f).abs() < 1.0,
            "{frame:?}"
        );
    }
    // A quiet 1760 Hz tone on a DC offset keeps its pitch.
    let shifted: Vec<f32> = tone(0.3, &[(1, 0.002)], |_| 1760.0)
        .iter()
        .map(|s| s + 0.1)
        .collect();
    for frame in &track(shifted, PitchOptions::new(60.0, 2000.0, 480)).frames {
        assert!(
            cents(frame.frequency_hz.unwrap(), 1760.0).abs() < 5.0,
            "{frame:?}"
        );
    }
    // A voiced frame's reported depth passes the threshold: an F6 attack whose
    // pitch and level fall in its first milliseconds.
    let f6 = 1396.913;
    let mut phase = 0.0;
    let attack: Vec<f32> = (0..4800)
        .map(|i| {
            let t = i as f64 / rate as f64;
            let decay = (-t / 0.0015).exp();
            phase += 2.0 * PI * f6 * (1.0 + 0.5 * decay) / rate as f64;
            ((0.15 + 0.09 * decay) * phase.sin()) as f32
        })
        .collect();
    let t = Audio::new(vec![attack], rate)
        .unwrap()
        .pitch_track(&PitchOptions::new(60.0, 2000.0, 160))
        .unwrap();
    for frame in t.frames.iter().filter(|f| f.state == PitchState::Voiced) {
        assert!(frame.confidence > 0.85, "{frame:?}");
    }
}

#[test]
fn a_tiny_tone_on_an_offset_with_a_strict_threshold() {
    // D5 at 16 kHz, 0.004 on a 0.1 offset: the offset cancels between samples.
    let rate = 16_000u32;
    let f = 1174.659;
    let samples: Vec<f32> = (0..4800)
        .map(|i| (0.1 + 0.004 * (2.0 * PI * f * i as f64 / rate as f64).sin()) as f32)
        .collect();
    let strict = PitchOptions {
        threshold: 0.02,
        ..PitchOptions::new(100.0, 2000.0, 160)
    };
    let t = Audio::new(vec![samples], rate)
        .unwrap()
        .pitch_track(&strict)
        .unwrap();
    for frame in t.frames.iter().filter(|f| f.state == PitchState::Voiced) {
        assert!(
            cents(frame.frequency_hz.unwrap(), f).abs() < 5.0,
            "{frame:?}"
        );
    }
    assert!(t.frames.iter().any(|f| f.state == PitchState::Voiced));
}

#[test]
fn strict_thresholds_bright_tones_and_offsets_at_the_end() {
    let rate = 16_000u32;
    let at = |parts: &[(f64, f64)], n: usize, dc: f64| -> Audio {
        let samples = (0..n)
            .map(|i| {
                (dc + parts
                    .iter()
                    .map(|&(f, a)| a * (2.0 * PI * f * i as f64 / rate as f64).sin())
                    .sum::<f64>()) as f32
            })
            .collect();
        Audio::new(vec![samples], rate).unwrap()
    };
    let strict = |threshold: f64, min: f64, max: f64| PitchOptions {
        threshold,
        ..PitchOptions::new(min, max, 160)
    };
    // F6 with a strong fifth harmonic at threshold 0.01: never the octave below.
    let f = 1396.913;
    let note = at(&[(f, 0.4), (5.0 * f, 0.5)], 4800, 0.0);
    for frame in &note
        .pitch_track(&strict(0.01, 60.0, 2000.0))
        .unwrap()
        .frames
    {
        if let Some(p) = frame.frequency_hz {
            assert!(cents(p, f).abs() < 1.0, "{frame:?}");
        }
    }
    // A bright E4 pulse, 21 harmonics, period just over 48 samples, at 0.02.
    let e4 = 329.628;
    let pulse: Vec<(f64, f64)> = (1..=21)
        .map(|k| (k as f64 * e4, (PI * k as f64 * 0.05).sin() / k as f64 * 0.3))
        .collect();
    let t = at(&pulse, 4800, 0.0)
        .pitch_track(&strict(0.02, 60.0, 2000.0))
        .unwrap();
    for frame in &t.frames {
        if let Some(p) = frame.frequency_hz {
            assert!(cents(p, e4).abs() < 5.0, "{frame:?}");
        }
    }
    // An offset tone up to the input's end: the last whole frame keeps its pitch.
    let c6 = 1046.502;
    let t = at(&[(c6, 0.002)], 4754, 0.1)
        .pitch_track(&strict(0.02, 1000.0, 2000.0))
        .unwrap();
    let last = t.frames.last().unwrap();
    assert!(
        cents(last.frequency_hz.unwrap(), c6).abs() < 5.0,
        "{last:?}"
    );
}

#[test]
fn an_onset_counts_and_a_bright_note_in_a_narrow_range() {
    let rate = 16_000u32;
    // D6 with a loud decaying 1.9 kHz onset in its first samples: the whole
    // window, onset included, decides.
    let f = 1174.66;
    let samples: Vec<f32> = (0..4800)
        .map(|i| {
            let t = i as f64 / rate as f64;
            (0.3 * (2.0 * PI * f * t).sin()
                + 0.8 * (-t / 0.0006).exp() * (2.0 * PI * 1900.0 * t).sin()) as f32
        })
        .collect();
    let first = Audio::new(vec![samples], rate)
        .unwrap()
        .pitch_track(&PitchOptions::new(100.0, 2000.0, 160))
        .unwrap()
        .frames[0];
    assert!(
        first.state != PitchState::Voiced || first.confidence < 0.9,
        "{first:?}"
    );
    // A bright E4 pulse, 21 harmonics, in 220–600 Hz at threshold 0.02: every
    // whole frame keeps its pitch.
    let e4 = 329.628;
    let samples: Vec<f32> = (0..4800)
        .map(|i| {
            (1..=21)
                .map(|k| {
                    (PI * k as f64 * 0.05).sin() / k as f64
                        * 0.3
                        * (2.0 * PI * k as f64 * e4 * i as f64 / rate as f64).sin()
                })
                .sum::<f64>() as f32
        })
        .collect();
    let strict = PitchOptions {
        threshold: 0.02,
        ..PitchOptions::new(220.0, 600.0, 160)
    };
    let t = Audio::new(vec![samples], rate)
        .unwrap()
        .pitch_track(&strict)
        .unwrap();
    for frame in &t.frames {
        assert_eq!(frame.state, PitchState::Voiced, "{frame:?}");
        assert!(
            cents(frame.frequency_hz.unwrap(), e4).abs() < 5.0,
            "{frame:?}"
        );
    }
}

#[test]
fn a_bright_note_at_the_floor_just_over_48_samples() {
    // A 945 Hz pulse, 20 harmonics, at the floor of a 945–1100 Hz range: the
    // exact search places it, so it stays in the range.
    let f = 945.0;
    let samples: Vec<f32> = (0..9600)
        .map(|i| {
            (1..=20)
                .map(|k| {
                    (PI * k as f64 * 0.04).sin() / k as f64
                        * 0.3
                        * (2.0 * PI * k as f64 * f * i as f64 / RATE as f64).sin()
                })
                .sum::<f64>() as f32
        })
        .collect();
    for threshold in [0.15, 0.01] {
        let o = PitchOptions {
            threshold,
            ..PitchOptions::new(f, 1100.0, 480)
        };
        for frame in &track(samples.clone(), o).frames {
            assert_eq!(frame.state, PitchState::Voiced, "{threshold}: {frame:?}");
            assert!(
                cents(frame.frequency_hz.unwrap(), f).abs() < 1.0,
                "{frame:?}"
            );
        }
    }
}

#[test]
fn measurements_go_to_the_deepest_dips_and_octave_candidates() {
    let rate = 16_000u32;
    let pulse = |f: f64, duty: f64, amp: f64, i: usize| -> f64 {
        (1..)
            .map(|k| k as f64 * f)
            .take_while(|&h| h < 0.45 * rate as f64)
            .enumerate()
            .map(|(n, h)| {
                let k = (n + 1) as f64;
                amp * (PI * k * duty).sin() / k * (2.0 * PI * h * i as f64 / rate as f64).sin()
            })
            .sum()
    };
    // A sine with a strong pulse at its third harmonic, threshold 0.01: the
    // fundamental is measured exactly and kept, not its repeat.
    let f = 316.832;
    let samples: Vec<f32> = (0..4800)
        .map(|i| {
            (0.3 * (2.0 * PI * f * i as f64 / rate as f64).sin() + pulse(3.0 * f, 0.1, 0.4, i))
                as f32
        })
        .collect();
    let strict = PitchOptions {
        threshold: 0.01,
        ..PitchOptions::new(140.0, 400.0, 160)
    };
    for frame in &Audio::new(vec![samples], rate)
        .unwrap()
        .pitch_track(&strict)
        .unwrap()
        .frames
    {
        if let Some(p) = frame.frequency_hz {
            assert!(cents(p, f).abs() < 5.0, "{frame:?}");
        }
    }
    // A pulse over a weak sine an octave below: the octave below is offered.
    let g = 673.684;
    let samples: Vec<f32> = (0..4800)
        .map(|i| {
            (pulse(g, 0.08, 0.4, i) + 0.05 * (2.0 * PI * g / 2.0 * i as f64 / rate as f64).sin())
                as f32
        })
        .collect();
    let t = Audio::new(vec![samples], rate)
        .unwrap()
        .pitch_track(&PitchOptions::new(235.0, 760.0, 160))
        .unwrap();
    let frame = t.frames[0];
    let other = frame
        .alternative
        .expect("an octave alternative")
        .frequency_hz;
    assert!(cents(other, g / 2.0).abs() < 5.0, "{frame:?}");
}

#[test]
fn narrow_pulses_with_strict_thresholds_and_clean_octaves() {
    // A band-limited pulse of `n` harmonics at `f` Hz and `duty`, in cosine phase.
    let pulse = |rate: u32, f: f64, duty: f64, n: usize, len: usize| -> Vec<f32> {
        (0..len)
            .map(|i| {
                (1..=n)
                    .map(|k| {
                        let k = k as f64;
                        0.1 * (PI * k * duty).sin() / k
                            * (2.0 * PI * k * f * i as f64 / rate as f64).cos()
                    })
                    .sum::<f64>() as f32
            })
            .collect()
    };
    // A 2 % pulse at 878 Hz, threshold 0.01: the fundamental, located exactly
    // when its parabola's place fails, not the octave below.
    let rate = 44_100;
    let f = 878.066;
    let strict = PitchOptions {
        threshold: 0.01,
        ..PitchOptions::new(400.0, 1200.0, 441)
    };
    let t = Audio::new(vec![pulse(rate, f, 0.02, 20, 8820)], rate)
        .unwrap()
        .pitch_track(&strict)
        .unwrap();
    for frame in &t.frames {
        let p = frame.frequency_hz.expect("voiced");
        assert!(cents(p, f).abs() < 5.0, "{frame:?}");
    }
    // A clean 5 % pulse at 110 Hz: no rival an octave up.
    let t = Audio::new(vec![pulse(RATE, 110.0, 0.05, 30, 9600)], RATE)
        .unwrap()
        .pitch_track(&PitchOptions::new(60.0, 1000.0, 480))
        .unwrap();
    for frame in &t.frames {
        let p = frame.frequency_hz.expect("voiced");
        assert!(cents(p, 110.0).abs() < 5.0, "{frame:?}");
        if let Some(a) = frame.alternative {
            assert!(a.confidence > 0.5, "{frame:?}");
        }
    }
}

#[test]
fn a_narrow_pulse_past_the_gate_and_placed_octave_rivals() {
    let pulse = |rate: u32, f: f64, n: usize, len: usize| -> Vec<f32> {
        (0..len)
            .map(|i| {
                (1..=n)
                    .map(|k| {
                        let k = k as f64;
                        0.1 * (PI * k * 0.02).sin() / k
                            * (2.0 * PI * k * f * i as f64 / rate as f64).cos()
                    })
                    .sum::<f64>() as f32
            })
            .collect()
    };
    // A 2 % B5 pulse at threshold 0.01: its period's table depth is above the
    // gate, so its repeat is found first, and half of it is the pitch; with the
    // ceiling below the note, the frame has none rather than the octave below.
    let f = 987.77;
    let samples = pulse(RATE, f, 20, 9600);
    for (high, voiced) in [(1200.0, true), (950.0, false)] {
        let strict = PitchOptions {
            threshold: 0.01,
            ..PitchOptions::new(475.0, high, 480)
        };
        for frame in &mono(samples.clone()).pitch_track(&strict).unwrap().frames {
            match voiced {
                true => {
                    let p = frame.frequency_hz.expect("voiced");
                    assert!(cents(p, f).abs() < 5.0, "{frame:?}");
                }
                false => assert_eq!(frame.frequency_hz, None, "{frame:?}"),
            }
        }
    }
    // An 8 % pulse over a weak sine an octave below, at 16 kHz: where the pulse
    // is the pitch, the octave below is placed exactly and offered.
    let rate = 16_000;
    let g = 585.5;
    let samples: Vec<f32> = (0..4800)
        .map(|i| {
            let t = i as f64 / rate as f64;
            let pulse: f64 = (1..)
                .map(|k| k as f64)
                .take_while(|&k| k * g < 0.45 * rate as f64)
                .map(|k| 0.4 * (PI * k * 0.08).sin() / k * (2.0 * PI * k * g * t).sin())
                .sum();
            (pulse + 0.05 * (PI * g * t).sin()) as f32
        })
        .collect();
    let t = Audio::new(vec![samples], rate)
        .unwrap()
        .pitch_track(&PitchOptions::new(235.0, 760.0, 160))
        .unwrap();
    let mut offered = 0;
    for frame in t
        .frames
        .iter()
        .filter(|f| cents(f.frequency_hz.unwrap(), g).abs() < 5.0)
    {
        let a = frame.alternative.expect("the octave below");
        assert!(cents(a.frequency_hz, g / 2.0).abs() < 5.0, "{frame:?}");
        offered += 1;
    }
    assert!(offered > 0, "{:?}", t.frames);
}

#[test]
fn a_period_no_dip_passes_by_the_table_and_rivals_placed_out_of_the_range() {
    // A 2 % B5 pulse from 700 to 1500 Hz, threshold 0.01: no dip's table depth
    // passes, and the repeat lies past the search, yet every frame has the note.
    let f = 987.77;
    let samples: Vec<f32> = (0..9600)
        .map(|i| {
            (1..=20)
                .map(|k| {
                    let k = k as f64;
                    0.1 * (PI * k * 0.02).sin() / k
                        * (2.0 * PI * k * f * i as f64 / RATE as f64).cos()
                })
                .sum::<f64>() as f32
        })
        .collect();
    let strict = PitchOptions {
        threshold: 0.01,
        ..PitchOptions::new(700.0, 1500.0, 480)
    };
    for frame in &mono(samples).pitch_track(&strict).unwrap().frames {
        let p = frame.frequency_hz.expect("voiced");
        assert!(cents(p, f).abs() < 5.0, "{frame:?}");
    }
    // An 8 % pulse over a weak sine an octave below, with the floor just above
    // that octave: placed exactly, the octave below is out of the range, and is
    // not offered at the floor.
    let rate = 16_000;
    let g = 438.54;
    let samples: Vec<f32> = (0..4800)
        .map(|i| {
            let t = i as f64 / rate as f64;
            let pulse: f64 = (1..)
                .map(|k| k as f64)
                .take_while(|&k| k * g < 0.45 * rate as f64)
                .map(|k| 0.4 * (PI * k * 0.08).sin() / k * (2.0 * PI * k * g * t).sin())
                .sum();
            (pulse + 0.05 * (PI * g * t).sin()) as f32
        })
        .collect();
    let t = Audio::new(vec![samples], rate)
        .unwrap()
        .pitch_track(&PitchOptions::new(220.0, 760.0, 160))
        .unwrap();
    for frame in &t.frames {
        if let Some(a) = frame.alternative {
            assert!(cents(a.frequency_hz, 220.0).abs() > 1.0, "{frame:?}");
        }
    }
}

#[test]
fn placed_pitches_rescued_depths_and_a_third_of_the_period() {
    // A 2 % pulse of `n` harmonics at `f` Hz, in cosine phase.
    let pulse = |rate: u32, f: f64, n: usize, i: usize| -> f64 {
        (1..=n)
            .map(|k| {
                let k = k as f64;
                0.1 * (PI * k * 0.02).sin() / k * (2.0 * PI * k * f * i as f64 / rate as f64).cos()
            })
            .sum()
    };
    let f = 987.77;
    // At the default threshold: the pitch is placed exactly, so its repeat is no
    // deeper and offers no octave below.
    let samples: Vec<f32> = (0..9600).map(|i| pulse(RATE, f, 21, i) as f32).collect();
    for frame in &mono(samples)
        .pitch_track(&PitchOptions::new(400.0, 1500.0, 480))
        .unwrap()
        .frames
    {
        let p = frame.frequency_hz.expect("voiced");
        assert!(cents(p, f).abs() < 5.0, "{frame:?}");
        assert_eq!(frame.alternative, None, "{frame:?}");
    }
    // With a threshold no dip passes, even exactly: the frames are unvoiced, and
    // their confidence is their best dip as placed, near 1 for this steady pulse,
    // not its depth by the table (about 0.1 short of that).
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let samples: Vec<f32> = (0..9600)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let noise = (seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
            (pulse(RATE, f, 20, i) + 0.001 * noise) as f32
        })
        .collect();
    let strict = PitchOptions {
        threshold: 0.0001,
        ..PitchOptions::new(700.0, 1500.0, 480)
    };
    for frame in &mono(samples).pitch_track(&strict).unwrap().frames {
        assert_eq!(frame.state, PitchState::Unvoiced, "{frame:?}");
        assert!(frame.confidence > 0.98, "{frame:?}");
    }
    // At 16 kHz and threshold 0.002: neither the period's second nor third
    // repeat, but the period.
    let rate = 16_000;
    let g = 440.367;
    let samples: Vec<f32> = (0..4800).map(|i| pulse(rate, g, 16, i) as f32).collect();
    let strict = PitchOptions {
        threshold: 0.002,
        ..PitchOptions::new(137.0, 660.0, 160)
    };
    for frame in &Audio::new(vec![samples], rate)
        .unwrap()
        .pitch_track(&strict)
        .unwrap()
        .frames
    {
        let p = frame.frequency_hz.expect("voiced");
        assert!(cents(p, g).abs() < 5.0, "{frame:?}");
    }
}

#[test]
fn a_dominant_third_harmonic_is_not_taken_at_a_repeat() {
    // A weak fundamental under a strong third harmonic: repeats of the harmonic
    // pass the default threshold, but they are no period of the sound. Every
    // frame has the fundamental, or the harmonic where it is in the range, and no
    // alternative.
    for f in [130.81, 196.0, 220.0, 261.63, 293.66, 329.63] {
        let t = track(
            tone(0.2, &[(1, 0.17), (3, 0.5)], |_| f),
            PitchOptions::new(100.0, 800.0, 480),
        );
        for frame in &t.frames {
            let p = frame
                .frequency_hz
                .unwrap_or_else(|| panic!("{f}: {frame:?}"));
            assert!(
                cents(p, f).abs() < 5.0 || cents(p, 3.0 * f).abs() < 5.0,
                "{f}: {frame:?}"
            );
            assert_eq!(frame.alternative, None, "{f}: {frame:?}");
        }
    }
}

#[test]
fn a_repeat_sets_the_period_only_where_it_passes() {
    // A weak fundamental under a strong octave: wherever the pitch is, its
    // confidence is 1 minus its depth, below the threshold.
    let t = track(
        tone(0.2, &[(1, 0.135), (2, 0.5)], |_| 130.81),
        PitchOptions::new(100.0, 2000.0, 480),
    );
    for frame in &t.frames {
        let p = frame.frequency_hz.expect("voiced");
        assert!(
            cents(p, 130.81).abs() < 5.0 || cents(p, 261.62).abs() < 5.0,
            "{frame:?}"
        );
        assert!(frame.confidence > 1.0 - 0.15, "{frame:?}");
    }
}

#[test]
fn a_long_repeat_is_not_taken_for_a_whole_number_of_periods() {
    // A high fundamental under a strong third harmonic, over a wide range: every
    // frame has the note or its harmonic, never a deep subharmonic.
    let f = 1108.73;
    let t = track(
        tone(0.2, &[(1, 0.1675), (3, 0.5)], |_| f),
        PitchOptions::new(60.0, 2000.0, 480),
    );
    for frame in &t.frames {
        let p = frame.frequency_hz.expect("voiced");
        assert!(cents(p, f).abs() < 5.0, "{frame:?}");
    }
}

#[test]
fn notes_under_a_dominant_third_harmonic_over_a_wide_range() {
    // Across the range, a weak fundamental under a strong third harmonic gives
    // the note or its harmonic, never a long repeat.
    for f in [65.41, 110.0, 220.0, 440.0, 880.0, 1108.73] {
        let t = track(
            tone(0.2, &[(1, 0.135), (3, 0.5)], |_| f),
            PitchOptions::new(60.0, 2000.0, 480),
        );
        for frame in &t.frames {
            // With the harmonic above the range, a frame may have no pitch, as
            // documented for a strong harmonic above `max_hz`.
            let Some(p) = frame.frequency_hz else {
                assert!(3.0 * f > 2000.0, "{f}: {frame:?}");
                continue;
            };
            assert!(
                cents(p, f).abs() < 5.0 || cents(p, 3.0 * f).abs() < 5.0,
                "{f}: {frame:?}"
            );
        }
    }
}

#[test]
fn a_short_clip_on_an_offset_keeps_its_pitch() {
    // 18 ms of 220 Hz, shorter than a frame from 60 Hz: padded with its mean, so
    // a DC offset is no step.
    for offset in [0.0f32, 0.1] {
        let samples: Vec<f32> = tone(0.018, &[(1, 0.2)], |_| 220.0)
            .iter()
            .map(|s| s + offset)
            .collect();
        let t = track(samples, PitchOptions::new(60.0, 2000.0, 480));
        let p = t.frames[0]
            .frequency_hz
            .unwrap_or_else(|| panic!("{offset}: {:?}", t.frames[0]));
        assert!(cents(p, 220.0).abs() < 5.0, "{offset}: {p}");
    }
}

#[test]
fn a_noisy_note_is_not_taken_at_a_repeat() {
    // A C6 sine in uniform noise at about 3 dB SNR: the frame whose first dip
    // passed near the note is not taken at a third of it (a repeat about as
    // deep as the noise), as it was.
    let f = 1046.5;
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let samples: Vec<f32> = tone(0.5, &[(1, 0.5)], |_| f)
        .iter()
        .map(|s| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let noise = (seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
            s + (0.25 * 2.0 * noise) as f32
        })
        .collect();
    let t = track(samples, PitchOptions::new(60.0, 2000.0, 480));
    for frame in &t.frames {
        if frame.start_frame == 3840 {
            let p = frame.frequency_hz.expect("voiced");
            assert!(cents(p, f / 3.0).abs() > 50.0, "{frame:?}");
        }
    }
}

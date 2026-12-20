//! The multisample sampler (#130): zones, velocity layers, round robin, loops,
//! one-shots, choke groups, text diagnostics and determinism.
#![cfg(feature = "synth")]
use audiobox::synth::{
    FrameNote, FrameScore, Pitch, RenderOptions, RoundRobin, SampleBank, SampleData, Sampler,
    SamplerZone, Score, ScoreLimits, Synth, TempoChange, TempoMap,
};
use audiobox::{Audio, ErrorCode};

const RATE: u32 = 48_000;

fn mono(samples: Vec<f32>, rate: u32) -> SampleData {
    SampleData::new(&Audio::new(vec![samples], rate).unwrap()).unwrap()
}
fn constant(value: f32, frames: usize) -> SampleData {
    mono(vec![value; frames], RATE)
}
fn sine(hz: f64, frames: usize, rate: u32) -> SampleData {
    mono(
        (0..frames)
            .map(|i| (std::f64::consts::TAU * hz * i as f64 / rate as f64).sin() as f32 * 0.5)
            .collect(),
        rate,
    )
}
fn bank(entries: &[(&str, SampleData)]) -> SampleBank {
    let mut bank = SampleBank::new();
    for (name, sample) in entries {
        bank.insert(name, sample.clone()).unwrap();
    }
    bank
}
fn parse(text: &str, bank: &SampleBank) -> Score {
    Score::parse_with(text, &ScoreLimits::default(), bank).unwrap()
}
/// Left channel of a stereo render at the test rate.
fn left(score: &Score) -> Vec<f32> {
    score
        .render_stereo(RATE)
        .unwrap()
        .channel_data(0)
        .unwrap()
        .to_vec()
}
/// Frequency from the rising zero crossings of `samples`.
fn frequency(samples: &[f32], rate: u32) -> f64 {
    let crossings: Vec<usize> = (1..samples.len())
        .filter(|&i| samples[i - 1] <= 0.0 && samples[i] > 0.0)
        .collect();
    let (first, last) = (crossings[0], *crossings.last().unwrap());
    (crossings.len() - 1) as f64 * rate as f64 / (last - first) as f64
}

#[test]
fn the_root_plays_the_recording_sample_for_sample() {
    let recording: Vec<f32> = (0..4800)
        .map(|i| ((i * 37) % 101) as f32 / 101.0 - 0.5)
        .collect();
    let samples = bank(&[("take", mono(recording.clone(), RATE))]);
    // Tempo 60 and a quarter note: one second, held past the recording.
    let score = parse(
        "tempo 60\nsampler s release=0\n  zone sample=take root=c4\nend\nchannel a = @s o4 c4",
        &samples,
    );
    let out = left(&score);
    for (i, (&got, &want)) in out.iter().zip(&recording).enumerate() {
        // Full velocity and volume, the synth's default 0.25 gain, centre pan.
        assert_eq!(got, (want as f64 * 0.25) as f32, "frame {i}");
    }
    assert!(
        out[4800..48_000].iter().all(|&v| v == 0.0),
        "silence after the recording"
    );
}

#[test]
fn notes_transpose_the_recording_by_resampling() {
    let samples = bank(&[
        ("a", sine(440.0, 48_000, RATE)),
        ("slow", sine(440.0, 44_100, 44_100)),
    ]);
    // Within a cent: the measurement itself is good to about 0.2 cents here.
    let cents = |measured: f64, hz: f64| (1200.0 * (measured / hz).log2()).abs();
    for (note, hz) in [
        ("a", 440.0),
        (">a", 880.0),
        ("e", 329.627_6),
        (">e", 659.255_1),
        ("<c", 130.812_8),
        ("f+", 369.994_4),
    ] {
        let score = parse(
            &format!("tempo 60\nsampler s\n zone sample=a root=a4\nend\nchannel x = @s o4 {note}4"),
            &samples,
        );
        let out = left(&score);
        let measured = frequency(&out[4800..24_000], RATE);
        assert!(
            cents(measured, hz) < 1.0,
            "{note}: {measured} Hz, want {hz}"
        );
    }
    // A recording at another rate keeps its pitch, and tune moves it.
    for (tune, hz) in [(0, 440.0), (50, 452.893), (-1200, 220.0)] {
        let score = parse(
            &format!(
                "tempo 60\nsampler s\n zone sample=slow root=a4 tune={tune}\nend\nchannel x = @s o4 a4"
            ),
            &samples,
        );
        let measured = frequency(&left(&score)[4800..24_000], RATE);
        assert!(
            cents(measured, hz) < 1.0,
            "tune {tune}: {measured} Hz from 44.1 kHz, want {hz}"
        );
    }
}

#[test]
fn keys_and_velocities_select_zones() {
    let samples = bank(&[
        ("low", constant(0.2, 9600)),
        ("soft", constant(0.4, 9600)),
        ("loud", constant(0.6, 9600)),
    ]);
    let score = parse(
        "tempo 60
         sampler s
           zone sample=low key=c4
           zone sample=soft key=c5 velocity=0..63
           zone sample=loud key=c5 velocity=64..127
         end
         channel x = @s o4 c4!127 >c4!127 c4!32 d4",
        &samples,
    );
    let out = left(&score);
    // Halfway through each one-second note.
    let at = |second: usize| out[second * RATE as usize + 2400] as f64;
    let level = |value: f64, velocity: f64| value * velocity / 127.0 * 0.25;
    assert!(
        (at(0) - level(0.2, 127.0)).abs() < 1e-6,
        "c4 plays the low zone"
    );
    assert!(
        (at(1) - level(0.6, 127.0)).abs() < 1e-6,
        "loud c5 plays the loud layer"
    );
    assert!(
        (at(2) - level(0.4, 32.0)).abs() < 1e-6,
        "soft c5 plays the soft layer"
    );
    assert_eq!(at(3), 0.0, "d5 is outside every zone and silent");
}

fn round_robin_levels(mode: &str, seed: u32, notes: usize) -> Vec<f64> {
    let samples = bank(&[
        ("one", constant(0.1, 2400)),
        ("two", constant(0.2, 2400)),
        ("three", constant(0.3, 2400)),
    ]);
    let body = "c8 ".repeat(notes);
    let score = parse(
        &format!(
            "tempo 120
             sampler s round-robin={mode} seed={seed}
               zone sample=one key=c4
               zone sample=two key=c4
               zone sample=three key=c4
             end
             channel x = @s o4 {body}"
        ),
        &samples,
    );
    let out = left(&score);
    // An eighth at 120 bpm is 12000 frames; read each note's second frame.
    (0..notes)
        .map(|n| (out[n * 12_000 + 1] as f64 / 0.25 * 10.0).round() / 10.0)
        .collect()
}

#[test]
fn round_robin_cycles_or_draws_from_its_seed() {
    assert_eq!(round_robin_levels("off", 1, 4), [0.1, 0.1, 0.1, 0.1]);
    assert_eq!(round_robin_levels("cycle", 1, 5), [0.1, 0.2, 0.3, 0.1, 0.2]);
    let first = round_robin_levels("random", 7, 24);
    assert_eq!(
        first,
        round_robin_levels("random", 7, 24),
        "a seed always draws the same"
    );
    assert_ne!(
        first,
        round_robin_levels("random", 8, 24),
        "another seed draws others"
    );
    for level in [0.1, 0.2, 0.3] {
        assert!(first.contains(&level), "{level} drawn in {first:?}");
    }
}

/// The largest step between adjacent frames.
fn largest_step(samples: &[f32]) -> f64 {
    samples
        .windows(2)
        .map(|w| (w[1] as f64 - w[0] as f64).abs())
        .fold(0.0, f64::max)
}

#[test]
fn loops_sustain_and_their_crossfade_bounds_the_seam() {
    // 1 kHz at 48 kHz has 48-frame periods; a 990-frame loop ends mid-period.
    let samples = bank(&[("tone", sine(1000.0, 4800, RATE))]);
    let render = |crossfade: u32| {
        let score = parse(
            &format!(
                "tempo 60\nsampler s release=0\n zone sample=tone root=c4 loop=1000..1990 crossfade={crossfade}\nend\nchannel x = @s o4 c4"
            ),
            &samples,
        );
        left(&score)
    };
    let hard = render(0);
    let smooth = render(240);
    // The note is held for a second, ten times the recording: the loop sustains it.
    assert!(smooth[40_000..47_000].iter().any(|&v| v.abs() > 0.1));
    // A 1 kHz sine at 0.5 * 0.25 moves at most 2*pi*1000/48000*0.125 per frame.
    let slope = std::f64::consts::TAU * 1000.0 / RATE as f64 * 0.125;
    assert!(
        largest_step(&smooth) < slope * 1.05,
        "crossfaded seam {}",
        largest_step(&smooth)
    );
    assert!(
        largest_step(&hard) > slope * 2.0,
        "hard seam {}",
        largest_step(&hard)
    );
}

#[test]
fn one_shots_ignore_note_offs_and_play_to_their_end() {
    let samples = bank(&[("hit", constant(0.5, 6000))]);
    let score = parse(
        "tempo 120\nsampler kit one-shot=on\n zone sample=hit key=c4\nend\nchannel x = @kit o4 c32",
        &samples,
    );
    let out = left(&score);
    // A thirty-second at 120 bpm lasts 1500 frames; the hit rings for 6000.
    assert!(out.len() >= 6000, "{} frames rendered", out.len());
    assert!(out[..6000].iter().all(|&v| (v - 0.125).abs() < 1e-6));
    assert!(out[6000..].iter().all(|&v| v == 0.0));
}

#[test]
fn a_choke_group_cuts_the_voices_it_shares() {
    let samples = bank(&[
        ("open", constant(0.4, 48_000)),
        ("closed", constant(0.2, 48_000)),
    ]);
    let score = parse(
        "tempo 120
         sampler hats one-shot=on
           zone sample=open key=c4 cut=1
           zone sample=closed key=d4 cut=1
         end
         channel x = @hats o4 c4 d4",
        &samples,
    );
    let out = left(&score);
    // The closed hat starts at 24000 and silences the open one within 5 ms (240 frames).
    assert!(
        (out[23_999] as f64 - 0.4 * 0.25).abs() < 1e-6,
        "open hat alone"
    );
    assert!(
        (out[24_000 + 240] as f64 - 0.2 * 0.25).abs() < 1e-6,
        "closed hat alone"
    );
    let without = parse(
        "tempo 120
         sampler hats one-shot=on
           zone sample=open key=c4
           zone sample=closed key=d4
         end
         channel x = @hats o4 c4 d4",
        &samples,
    );
    let out = left(&without);
    assert!(
        (out[24_000 + 240] as f64 - 0.6 * 0.25).abs() < 1e-6,
        "no group: both sound"
    );
}

#[test]
fn stereo_recordings_keep_their_sides_and_pan_balances_them() {
    let stereo =
        SampleData::new(&Audio::new(vec![vec![0.5; 4800], vec![-0.25; 4800]], RATE).unwrap())
            .unwrap();
    let samples = bank(&[("wide", stereo)]);
    for (pan, left_gain, right_gain) in [(0, 1.0, 1.0), (50, 0.5, 1.0), (-100, 1.0, 0.0)] {
        let score = parse(
            &format!(
                "tempo 60\nsampler s pan={pan}\n zone sample=wide key=c4\nend\nchannel x = @s o4 c4"
            ),
            &samples,
        );
        let audio = score.render_stereo(RATE).unwrap();
        let (l, r) = (
            audio.channel_data(0).unwrap()[100],
            audio.channel_data(1).unwrap()[100],
        );
        assert!(
            (l as f64 - 0.5 * 0.25 * left_gain).abs() < 1e-6,
            "pan {pan}: left {l}"
        );
        assert!(
            (r as f64 + 0.25 * 0.25 * right_gain).abs() < 1e-6,
            "pan {pan}: right {r}"
        );
    }
}

#[test]
fn chunked_rendering_matches_one_pass_and_repeats_exactly() {
    let samples = bank(&[
        ("tone", sine(330.0, 9000, 44_100)),
        ("hit", constant(0.3, 700)),
    ]);
    let score = parse(
        "tempo 140
         sampler keys voices=4 adsr=5,80,70,120
           zone sample=tone root=e4 loop=2000..8000 crossfade=500
         end
         sampler kit one-shot=on round-robin=random seed=3
           zone sample=hit key=c2
           zone sample=hit key=c2 tune=50 gain=-3.5
         end
         channel a = @keys o4 l8 {c e g} e g >c< b g
         channel b = @kit o2 l16 [c c r c]4",
        &samples,
    );
    let whole = score.render_stereo(RATE).unwrap().to_interleaved();
    assert_eq!(
        whole,
        score.render_stereo(RATE).unwrap().to_interleaved(),
        "same bytes twice"
    );
    let mut synth = Synth::new_stereo(&score, RATE, &RenderOptions::default()).unwrap();
    let mut chunked = Vec::new();
    let mut buffer = [0.0f32; 2 * 37];
    loop {
        let written = synth.fill(&mut buffer);
        chunked.extend_from_slice(&buffer[..written * 2]);
        if written < 37 {
            break;
        }
    }
    assert_eq!(chunked, whole);
}

#[test]
fn prepared_frame_scores_play_samplers() {
    let samples = bank(&[("hit", constant(0.5, 480))]);
    let score = parse(
        "sampler s one-shot=on\n zone sample=hit key=c4\nend",
        &samples,
    );
    let frames = FrameScore {
        instruments: score.instruments().iter().map(|(_, i)| i.clone()).collect(),
        tracks: vec![vec![FrameNote {
            on: 100,
            off: 110,
            pitch: Pitch::C4,
            instrument: 0,
            volume: 15,
            velocity: 127,
        }]],
        end_frame: 200,
    };
    let map = TempoMap::new(
        RATE,
        48,
        &[TempoChange {
            tick: 0,
            bpm: 120.0,
        }],
    )
    .unwrap();
    let mut synth = Synth::from_frames_stereo(&frames, &map, &RenderOptions::default()).unwrap();
    let mut out = vec![0.0f32; 2 * 1000];
    let written = synth.fill(&mut out);
    assert!(written >= 580);
    assert!(out[..200].iter().all(|&v| v == 0.0));
    assert!(
        out[2 * 100..2 * 580]
            .iter()
            .all(|&v| (v - 0.125).abs() < 1e-6)
    );
}

#[test]
fn programmatic_samplers_match_their_text() {
    let take = constant(0.25, 1000);
    let samples = bank(&[("take", take.clone())]);
    let text = parse(
        "sampler s voices=4 round-robin=cycle\n zone sample=take keys=c3..b4 root=a3 velocity=1..127 gain=-6 pan=20 cut=2\nend",
        &samples,
    );
    let mut zone = SamplerZone::new(take, Pitch::from_name('a', 0, 3).unwrap());
    zone.low = Pitch::from_name('c', 0, 3).unwrap();
    zone.high = Pitch::from_name('b', 0, 4).unwrap();
    zone.velocity = (1, 127);
    zone.gain_tenths_db = -60;
    zone.pan = 20;
    zone.cut = 2;
    let sampler = Sampler {
        voices: 4,
        round_robin: RoundRobin::Cycle,
        ..Sampler::new(vec![zone])
    };
    assert_eq!(
        text.instruments()[0].1,
        audiobox::synth::Instrument::sampler(sampler)
    );
}

#[test]
fn sample_data_compares_by_content() {
    let a = constant(0.5, 64);
    let b = constant(0.5, 64);
    assert_eq!(a, b);
    let hash = |s: &SampleData| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        s.hash(&mut h);
        h.finish()
    };
    assert_eq!(hash(&a), hash(&b));
    assert_ne!(a, constant(0.5, 65));
    assert_ne!(a, mono(vec![0.5; 64], 44_100));
    assert_eq!(a.to_audio().unwrap().frames(), 64);
}

#[test]
fn banks_check_names_and_duplicates() {
    let mut bank = SampleBank::new();
    bank.insert("grand-c4.v3", constant(0.1, 8)).unwrap();
    assert_eq!(
        bank.insert("grand-c4.v3", constant(0.1, 8))
            .unwrap_err()
            .code,
        ErrorCode::InvalidArgument
    );
    for bad in ["", "with space", "naïve", &"x".repeat(65)] {
        assert!(bank.insert(bad, constant(0.1, 8)).is_err(), "{bad:?}");
    }
    assert_eq!(bank.names().collect::<Vec<_>>(), ["grand-c4.v3"]);
    let surround = Audio::new(vec![vec![0.0; 8]; 3], RATE).unwrap();
    assert!(SampleData::new(&surround).is_err(), "only mono and stereo");
}

#[test]
fn text_errors_point_at_their_cause() {
    let samples = bank(&[("take", constant(0.1, 1000))]);
    let cases: &[(&str, usize, usize, ErrorCode)] = &[
        (
            "sampler s\n zone sample=nope\nend",
            2,
            14,
            ErrorCode::InvalidArgument,
        ),
        ("sampler s\n zone root=c4\nend", 2, 2, ErrorCode::Syntax),
        (
            "sampler s\n zone sample=take keys=c5..c4\nend",
            2,
            19,
            ErrorCode::InvalidArgument,
        ),
        (
            "sampler s\n zone sample=take keys=h4..c5\nend",
            2,
            24,
            ErrorCode::Syntax,
        ),
        (
            "sampler s\n zone sample=take key=c4 keys=c4..c5\nend",
            2,
            26,
            ErrorCode::Syntax,
        ),
        (
            "sampler s\n zone sample=take loop=10..2000\nend",
            2,
            24,
            ErrorCode::InvalidArgument,
        ),
        (
            "sampler s\n zone sample=take crossfade=10\nend",
            2,
            19,
            ErrorCode::Syntax,
        ),
        (
            "sampler s\n zone sample=take end=2000\nend",
            2,
            23,
            ErrorCode::InvalidArgument,
        ),
        (
            "sampler s\n zone sample=take start=500 end=400\nend",
            2,
            25,
            ErrorCode::InvalidArgument,
        ),
        (
            "sampler s\n zone sample=take loop=10..20 crossfade=11\nend",
            2,
            41,
            ErrorCode::InvalidArgument,
        ),
        // The blend would read frames before the zone's start.
        (
            "sampler s\n zone sample=take start=8 loop=10..20 crossfade=3\nend",
            2,
            49,
            ErrorCode::InvalidArgument,
        ),
        (
            "sampler s one-shot=on\n zone sample=take loop=10..20\nend",
            2,
            19,
            ErrorCode::InvalidArgument,
        ),
        (
            "sampler s\n zone sample=take gain=-6.25\nend",
            2,
            24,
            ErrorCode::Syntax,
        ),
        (
            "sampler s\n zone sample=take gain=-70\nend",
            2,
            24,
            ErrorCode::InvalidArgument,
        ),
        (
            "sampler s\n zone sample=take colour=3\nend",
            2,
            19,
            ErrorCode::Syntax,
        ),
        (
            "sampler s voices=40\n zone sample=take\nend",
            1,
            18,
            ErrorCode::InvalidArgument,
        ),
        ("sampler s\n zone sample=take", 1, 1, ErrorCode::Syntax),
        ("sampler s\nend", 1, 1, ErrorCode::InvalidArgument),
        ("zone sample=take", 1, 1, ErrorCode::Syntax),
        ("sampler s\n op 1 level=99\nend", 2, 2, ErrorCode::Syntax),
    ];
    for &(text, line, column, code) in cases {
        let e = Score::parse_with(text, &ScoreLimits::default(), &samples).unwrap_err();
        assert_eq!(
            (e.line, e.column, e.code),
            (line, column, code),
            "{text:?}: {e}"
        );
    }
    let e = Score::parse("sampler s\n zone sample=take\nend").unwrap_err();
    assert!(e.message.contains("Score::parse_with"), "{e}");
}

#[test]
fn zone_and_bank_limits_fail_with_stable_errors() {
    let samples = bank(&[("take", constant(0.1, 16))]);
    let zones = "  zone sample=take\n".repeat(audiobox::synth::MAX_SAMPLER_ZONES + 1);
    let e = Score::parse_with(
        &format!("sampler s\n{zones}end"),
        &ScoreLimits::default(),
        &samples,
    )
    .unwrap_err();
    let line = audiobox::synth::MAX_SAMPLER_ZONES + 2;
    assert_eq!(
        (e.line, e.column, e.code),
        (line, 3, ErrorCode::LimitExceeded),
        "{e}"
    );

    let one = constant(0.1, 1);
    let mut full = SampleBank::new();
    for i in 0..audiobox::synth::MAX_BANK_SAMPLES {
        full.insert(&format!("s{i}"), one.clone()).unwrap();
    }
    let e = full.insert("one-more", one).unwrap_err();
    assert_eq!(e.code, ErrorCode::LimitExceeded);
}

fn fnv(samples: &[f32]) -> u64 {
    samples
        .iter()
        .flat_map(|s| s.to_bits().to_le_bytes())
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3)
        })
}

#[test]
fn renders_are_pinned_by_a_checksum() {
    // Recordings built with integer arithmetic, so they are equal on every platform:
    // a stereo sawtooth at 44.1 kHz and a seeded, decaying noise burst. The loops are
    // no multiple of the sawtooth's 100 frames, so the jump and the blend both count.
    let saw: Vec<f32> = (0..20_000)
        .map(|i| ((i % 100) as f32 / 50.0 - 1.0) * 0.4)
        .collect();
    let right: Vec<f32> = saw.iter().map(|v| -v * 0.5).collect();
    let mut seed = 0x2545_f491_u32;
    let noise: Vec<f32> = (0..3000)
        .map(|i| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0) * (1.0 - i as f32 / 3000.0)
        })
        .collect();
    let mut samples = SampleBank::new();
    samples
        .insert(
            "saw",
            SampleData::new(&Audio::new(vec![saw, right], 44_100).unwrap()).unwrap(),
        )
        .unwrap();
    samples.insert("burst", mono(noise, RATE)).unwrap();
    let score = parse(
        "tempo 132
         sampler keys voices=4 adsr=8,120,60,150 pan=-30
           zone sample=saw root=a3 keys=c2..b3 velocity=0..90 gain=-2.5
           zone sample=saw root=a3 keys=c2..b3 velocity=91..127 tune=7 loop=4000..17037 crossfade=1500
           zone sample=saw root=a4 keys=c4..c6 start=200 end=19000 loop=6000..18041 crossfade=3000 pan=40
         end
         sampler kit one-shot=on round-robin=random seed=11 voices=6
           zone sample=burst key=c2 cut=1
           zone sample=burst key=c2 tune=-80 gain=-4 cut=1
           zone sample=burst key=d2 tune=300 end=1200
         end
         sampler hats one-shot=on round-robin=cycle
           zone sample=burst key=f#2 tune=1200 end=900 cut=2
           zone sample=burst key=f#2 tune=1100 end=700 cut=2
         end
         channel a = @keys l8 o3 {c e g}!100 e!60 g >c!120< b2 {d f a}4!80
         channel b = @kit o2 l16 [c c!70 d c r c d d]4
         channel c = @hats o2 l16 [f+ f+ f+!60 f+]8",
        &samples,
    );
    let audio = score.render_stereo(RATE).unwrap();
    let interleaved = audio.to_interleaved();
    let peak = interleaved.iter().fold(0.0f32, |p, v| p.max(v.abs()));
    assert!(peak > 0.05 && peak < 1.0, "peak {peak}");
    assert_eq!(audio.frames(), 174_545);
    // Linux, Windows and WebAssembly (CI's webassembly job) must agree.
    assert_eq!(fnv(&interleaved), 15_533_243_524_272_865_831);
}

/// A 100-frame period built from integers, so equal phases give equal samples.
fn periodic(frames: usize) -> SampleData {
    mono(
        (0..frames)
            .map(|i| ((i % 100) as f32 - 49.5) / 400.0 + if i % 100 < 30 { 0.1 } else { 0.0 })
            .collect(),
        RATE,
    )
}

#[test]
fn a_loop_from_the_first_frame_reads_like_one_further_in() {
    // Both loops cover whole periods, so after each jump the filter must read the
    // same frames: the loop's end, not what lies before its start.
    let samples = bank(&[("wave", periodic(20_400))]);
    let render = |loop_points: &str| {
        left(&parse(
            &format!(
                "tempo 60\nsampler s release=0\n zone sample=wave root=c4 loop={loop_points}\nend\nchannel x = @s o4 c+2 g2"
            ),
            &samples,
        ))
    };
    let from_zero = render("0..10000");
    assert_eq!(from_zero, render("100..10100"));
    assert!(from_zero.iter().any(|v| v.abs() > 0.005));
}

#[test]
fn a_loop_shorter_than_the_filter_repeats_exactly() {
    // The 16-tap filter spans a 5-frame loop several times over; it must read the same
    // frames as from a recording with the loop written out.
    let attack: Vec<f32> = (0..40)
        .map(|i| (i * 7919 % 101) as f32 / 101.0 - 0.5)
        .collect();
    let mut written = attack.clone();
    while written.len() < 60_000 {
        written.extend_from_within(35..40);
    }
    let samples = bank(&[
        ("looped", mono(attack, RATE)),
        ("written", mono(written, RATE)),
    ]);
    let render = |zone: &str| {
        left(&parse(
            &format!(
                "tempo 120\nsampler s release=0\n zone root=c4 sample={zone}\nend\nchannel x = @s o4 c4 g4 o3 d4"
            ),
            &samples,
        ))
    };
    let looped = render("looped loop=35..40");
    assert_eq!(looped, render("written"));
    assert!(looped[60_000..70_000].iter().any(|v| v.abs() > 0.005));
}

#[test]
fn a_crossfade_keeps_the_level_of_matching_material() {
    // Equal gain: blending a loop end with identical material changes nothing.
    let samples = bank(&[("wave", periodic(20_400))]);
    let render = |crossfade: u32| {
        left(&parse(
            &format!(
                "tempo 60\nsampler s release=0\n zone sample=wave root=c4 loop=3000..13000 crossfade={crossfade}\nend\nchannel x = @s o4 c1"
            ),
            &samples,
        ))
    };
    assert_eq!(render(2400), render(0));
}

#[test]
fn keys_read_score_sharps_and_reject_signed_octaves() {
    let samples = bank(&[("take", constant(0.5, 100))]);
    let low = |key: &str| {
        let score = parse(
            &format!("sampler s\n zone sample=take key={key}\nend"),
            &samples,
        );
        score.instruments()[0].1.sampler.as_ref().unwrap().zones[0]
            .low
            .midi()
    };
    assert_eq!(low("f+2"), 42);
    assert_eq!(low("f#2"), 42);
    assert_eq!(low("eb3"), 51);
    assert_eq!(low("b3"), 59);
    assert_eq!(low("bb3"), 58);
    for bad in ["c-1", "f+-2", "c10", "h4"] {
        let text = format!("sampler s\n zone sample=take key={bad}\nend");
        assert!(
            Score::parse_with(&text, &ScoreLimits::default(), &samples).is_err(),
            "{bad}"
        );
    }
}

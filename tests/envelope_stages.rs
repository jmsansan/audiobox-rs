//! Multi-stage amplitude envelopes (#73): `env=ms:level,...` runs up to eight
//! linear stages from the voice's level, holds the last level and releases from
//! wherever note-off finds it.
#![cfg(feature = "synth")]

use audiobox::ErrorCode;
use audiobox::synth::*;

/// One sample per millisecond, so stage lengths read as sample counts.
const RATE: u32 = 1000;

/// The rendered magnitude: a naive square wave at full gain is the envelope.
fn levels(score: &str) -> Vec<f64> {
    let score = Score::parse(score).unwrap();
    let options = RenderOptions {
        aliasing: Aliasing::Naive,
        gain: 1.0,
        ..Default::default()
    };
    let audio = score.render_with(RATE, &options).unwrap();
    let samples = audio.channel_data(0).unwrap();
    samples.iter().map(|s| s.abs() as f64).collect()
}

/// A delayed attack, a two-stage decay and a 300 ms release.
const SHAPE: &str = "env=200:0,30:100,80:60,400:30 release=300";

fn close(s: &[f64], i: usize, level: f64) {
    assert!(
        (s[i] - level).abs() < 1e-6,
        "sample {i}: {} != {level}",
        s[i]
    );
}

/// Every step inside `range` moves by `slope`.
fn slope(s: &[f64], range: std::ops::Range<usize>, slope: f64) {
    for i in range {
        let step = s[i + 1] - s[i];
        assert!(
            (step - slope).abs() < 1e-6,
            "step at {i}: {step} != {slope}"
        );
    }
}

#[test]
fn a_held_note_runs_every_stage_then_holds_and_releases() {
    // A one-second quarter note at tempo 60.
    let s = levels(&format!(
        "tempo 60\ninstrument x wave=pulse {SHAPE}\nchannel a=@x o2 c4"
    ));
    // The delay: from silence to silence over 200 ms.
    assert!(s[..201].iter().all(|&v| v == 0.0));
    // The attack reaches full level 30 ms later.
    close(&s, 215, 0.5);
    slope(&s, 200..229, 1.0 / 30.0);
    close(&s, 230, 1.0);
    // Two decays: to 60% over 80 ms, then to 30% over 400 ms.
    close(&s, 270, 0.8);
    slope(&s, 230..309, -0.4 / 80.0);
    close(&s, 310, 0.6);
    close(&s, 510, 0.45);
    slope(&s, 310..709, -0.3 / 400.0);
    // The last stage's level holds until note-off at one second.
    assert!(s[710..1000].iter().all(|&v| (v - 0.3).abs() < 1e-6));
    // The release falls from 30% to silence over 300 ms, and the render ends.
    close(&s, 1150, 0.15);
    slope(&s, 1000..1299, -0.3 / 300.0);
    assert_eq!(s.len(), 1300);
}

#[test]
fn an_early_note_off_releases_from_the_level_reached() {
    // A 250 ms quarter note at tempo 240, cut 20 ms into the first decay.
    let s = levels(&format!(
        "tempo 240\ninstrument x wave=pulse {SHAPE}\nchannel a=@x o2 c4"
    ));
    // Note-off releases from the last level rendered, at sample 249.
    let reached = 1.0 - 0.4 * 19.0 / 80.0;
    close(&s, 249, reached);
    close(&s, 250, reached);
    close(&s, 400, reached / 2.0);
    slope(&s, 250..549, -reached / 300.0);
    // The release lasts its full length from any level.
    assert_eq!(s.len(), 550);
}

#[test]
fn a_new_note_starts_the_first_stage_from_the_current_level() {
    // Two one-second notes: the second's delay ramps from the held 30% to 0.
    let s = levels(&format!(
        "tempo 60\ninstrument x wave=pulse {SHAPE}\nchannel a=@x c4 c4"
    ));
    close(&s, 999, 0.3);
    close(&s, 1000, 0.3);
    close(&s, 1100, 0.15);
    slope(&s, 1000..1199, -0.3 / 200.0);
    close(&s, 1200, 0.0);
    close(&s, 1230, 1.0);
    // A legato note continues the stages without restarting them: two tied
    // notes of one pitch render as one held note.
    let legato = levels(&format!(
        "tempo 60\ninstrument x wave=saw voices=1 legato=on {SHAPE}\nchannel a=@x q8 c4 c4"
    ));
    let held = levels(&format!(
        "tempo 60\ninstrument x wave=saw voices=1 legato=on {SHAPE}\nchannel a=@x q8 c2"
    ));
    assert_eq!(legato.len(), held.len());
    let worst = legato
        .iter()
        .zip(&held)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f64::max);
    assert!(worst < 1e-6, "{worst}");
}

#[test]
fn a_note_after_an_instant_release_starts_from_silence() {
    // The first note's release of 0 cuts it at full level; after the rest the
    // second note attacks from silence again.
    let s =
        levels("tempo 60\ninstrument x wave=pulse env=100:100 release=0\nchannel a=@x c4 r4 c4");
    close(&s, 999, 1.0);
    assert!(s[1000..2000].iter().all(|&v| v == 0.0));
    close(&s, 2000, 0.0);
    close(&s, 2050, 0.5);
    // An explicit sign is accepted on positive values.
    assert_eq!(
        s,
        levels("tempo 60\ninstrument x wave=pulse env=+100:+100 release=0\nchannel a=@x c4 r4 c4")
    );
    // An ADSR note after a staged note's instant release attacks from silence.
    let s = levels(
        "tempo 60\ninstrument a wave=pulse env=100:100 release=0\ninstrument b wave=pulse adsr=100,0,100,0\nchannel x=@a c4 r4 @b c4",
    );
    close(&s, 999, 1.0);
    close(&s, 2000, 0.0);
    close(&s, 2050, 0.5);
    // So does a staged note after an ADSR note's instant release on the channel.
    let s = levels(
        "tempo 60\ninstrument a wave=pulse adsr=0,0,100,0\ninstrument b wave=pulse env=100:100\nchannel x=@a c4 r4 @b c4",
    );
    close(&s, 999, 1.0);
    close(&s, 2000, 0.0);
    close(&s, 2050, 0.5);
    // And an ADSR note after an ADSR note's instant release (#188).
    let s = levels("tempo 60\ninstrument x wave=pulse adsr=100,0,100,0\nchannel a=@x c4 r4 c4");
    close(&s, 999, 1.0);
    assert!(s[1000..2000].iter().all(|&v| v == 0.0));
    close(&s, 2000, 0.0);
    close(&s, 2050, 0.5);
    // Notes without a gap continue from the level they reach.
    let s = levels("tempo 60\ninstrument x wave=pulse adsr=100,0,100,0\nchannel a=@x c8 c8");
    close(&s, 500, 1.0);
}

#[test]
fn periodic_loops_repeat_stolen_stage_voices_exactly() {
    // Long releases on a two-voice pool, stolen in turn by the note each lap plays.
    let score = Score::parse(
        "tempo 120\ninstrument x wave=saw voices=2 env=5:100,50:70,800:20 release=900\nchannel a=@x q4 {c e}4 L g8",
    )
    .unwrap();
    let frames = |ticks: u64| {
        (ticks * RATE as u64 * 60 / (score.tempo() as u64 * score.ticks_per_quarter() as u64))
            as usize
    };
    let intro = frames(score.loop_tick().unwrap());
    let body = frames(score.length_ticks()) - intro;
    let render = |periodic_loops| {
        let options = RenderOptions {
            loops: Some(3),
            periodic_loops,
            ..Default::default()
        };
        score
            .render_with(RATE, &options)
            .unwrap()
            .channel_data(0)
            .unwrap()
            .to_vec()
    };
    let lap = |s: &[f32], n: usize| s[intro + n * body..intro + (n + 1) * body].to_vec();
    let (free, periodic) = (render(false), render(true));
    assert_ne!(lap(&free, 1), lap(&free, 2), "the stages carry across laps");
    assert!(lap(&periodic, 1).iter().any(|s| s.abs() > 1e-3));
    assert_eq!(lap(&periodic, 1), lap(&periodic, 2));
    assert_eq!(lap(&periodic, 1), lap(&periodic, 3));
}

#[test]
fn zero_length_stages_jump() {
    let s = levels("tempo 60\ninstrument x wave=pulse env=0:100,0:50,100:0\nchannel a=@x c4");
    close(&s, 0, 0.5);
    close(&s, 50, 0.25);
    // Ending at zero makes a one-shot that stays silent while held.
    assert!(s[100..1000].iter().all(|&v| v == 0.0));
    // A one-stage envelope of 0 ms holds its level from the first sample.
    let s = levels("tempo 60\ninstrument x wave=pulse env=0:70\nchannel a=@x c4");
    assert!(s[..1000].iter().all(|&v| (v - 0.7).abs() < 1e-6));
    assert_eq!(s.len(), 1000);
}

#[test]
fn two_stages_reproduce_an_adsr() {
    let stages =
        levels("tempo 60\ninstrument x wave=pulse env=10:100,20:50 release=30\nchannel a=@x c4 c8");
    let adsr = levels("tempo 60\ninstrument x wave=pulse adsr=10,20,50,30\nchannel a=@x c4 c8");
    assert_eq!(stages.len(), adsr.len());
    let worst = stages
        .iter()
        .zip(&adsr)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f64::max);
    assert!(worst < 1e-6, "{worst}");
}

#[test]
fn every_source_with_an_amplitude_envelope_takes_stages() {
    for source in [
        "wave=triangle",
        "wave=noise",
        "wave=saw voices=3",
        "wave=saw unison=3 detune=10 filter=lowpass cutoff=2000",
        "wavetable=0123456789abcdef",
        "quantize=ntsc-pulse macro-volume=15,7 macro-volume-loop=0",
    ] {
        let s = levels(&format!(
            "tempo 60\ninstrument x {source} env=100:0,100:100,200:20 release=100\nchannel a=@x o2 c4"
        ));
        let peak = |r: std::ops::Range<usize>| s[r].iter().fold(0.0f64, |m, &v| m.max(v));
        assert!(peak(0..90) < 1e-3, "{source}: delayed");
        assert!(peak(150..250) > 0.1, "{source}: attacks");
        assert!(peak(600..1000) < peak(150..250), "{source}: decays");
        assert!(s.len() <= 1100, "{source}: releases");
    }
}

#[test]
fn chunked_rendering_matches_offline() {
    let score = Score::parse(&format!(
        "tempo 150\ninstrument x wave=saw voices=2 {SHAPE}\nchannel a=@x l8 {{c e}} g r c4 L [d f]2"
    ))
    .unwrap();
    let options = RenderOptions {
        loops: Some(2),
        ..Default::default()
    };
    let offline = score.render_with(RATE, &options).unwrap();
    let offline = offline.channel_data(0).unwrap();
    let mut synth = Synth::new(&score, RATE, &options).unwrap();
    let mut chunked = vec![0.0; offline.len() + 50];
    let mut written = 0;
    for chunk in chunked.chunks_mut(37) {
        written += synth.fill(chunk);
    }
    assert_eq!(written, offline.len());
    assert_eq!(&chunked[..written], offline);
}

#[test]
fn invalid_stage_plans_are_rejected() {
    let stage = |ms, level| EnvelopeStage { ms, level };
    for stages in [
        vec![],
        vec![stage(10, 100); 9],
        vec![stage(60_001, 100)],
        vec![stage(10, 101)],
    ] {
        let error = EnvelopeStages::new(&stages).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{stages:?}");
    }
    let eight = EnvelopeStages::new(&[stage(60_000, 100); MAX_ENVELOPE_STAGES]).unwrap();
    assert_eq!(eight.stages().len(), 8);
    for (text, code) in [
        ("env=", ErrorCode::Syntax),
        ("env=10-100", ErrorCode::Syntax),
        ("env=10:100,", ErrorCode::Syntax),
        ("env=10:256", ErrorCode::InvalidArgument),
        ("env=-1:50", ErrorCode::InvalidArgument),
        ("env=99999999999:50", ErrorCode::InvalidArgument),
        ("env=9223372036854775808999:50", ErrorCode::InvalidArgument),
        ("env=-0:50", ErrorCode::InvalidArgument),
        ("env=+:50", ErrorCode::Syntax),
        ("env=10:x", ErrorCode::Syntax),
        ("env=10:101", ErrorCode::InvalidArgument),
        (
            "env=1:1,1:1,1:1,1:1,1:1,1:1,1:1,1:1,1:1",
            ErrorCode::InvalidArgument,
        ),
        ("env=10:100 adsr=5,0,100,10", ErrorCode::InvalidArgument),
        ("env=10:100 adsr=0,0,90,10", ErrorCode::InvalidArgument),
        ("drum=kick env=10:100", ErrorCode::InvalidArgument),
        ("pluck=on env=10:100", ErrorCode::InvalidArgument),
    ] {
        let error = Score::parse(&format!("instrument x {text}\nchannel a=@x c")).unwrap_err();
        assert_eq!(error.code, code, "{text}: {error}");
    }
    // The ADSR release alone may accompany stages.
    Score::parse("instrument x env=10:100 adsr=0,0,100,10\nchannel a=@x c").unwrap();
    // FM voices keep their operator envelopes.
    let mut fm = Instrument::fm(Fm::default());
    fm.stages = Some(EnvelopeStages::new(&[stage(10, 100)]).unwrap());
    assert!(fm.validate().is_err());
}

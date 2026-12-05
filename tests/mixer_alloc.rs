//! Checks that rendering allocates nothing, so it can run on an audio thread.
#![cfg(feature = "mixer")]
use audiobox::mixer::effects::*;
use audiobox::mixer::*;
use audiobox::stream::Decoder;
use audiobox::{Audio, AudioFormat, FadeCurve, encode};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static FREES: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    // Only the rendering thread counts: the test harness allocates on its own threads.
    static COUNTING: Cell<bool> = const { Cell::new(false) };
}
fn counting() -> bool {
    COUNTING.try_with(Cell::get).unwrap_or(false)
}
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if counting() {
            ALLOCATIONS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if counting() {
            ALLOCATIONS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if counting() {
            FREES.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if counting() {
            ALLOCATIONS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.realloc(ptr, layout, size) }
    }
}
#[global_allocator]
static GLOBAL: Counting = Counting;

fn tone(frames: usize, rate: u32, hz: f32) -> Vec<f32> {
    (0..frames)
        .map(|i| (i as f32 * hz / rate as f32 * std::f32::consts::TAU).sin() * 0.3)
        .collect()
}

#[test]
fn rendering_allocates_and_frees_nothing() {
    let (mut mixer, mut handle) = Mixer::new(MixerConfig {
        max_voices: 3,
        limiter: Some(MasterLimiter {
            lookahead_ms: 3.0,
            ..MasterLimiter::default()
        }),
        buses: vec!["music".into(), "effects".into()],
        ..MixerConfig::default()
    })
    .unwrap();
    let music = handle.bus("music").unwrap();
    let effects = handle.bus("effects").unwrap();
    handle
        .set_effects(
            music,
            &[
                Effect::LowPass { cutoff_hz: 8000.0 },
                Effect::Compressor(Compressor::ducking(effects)),
                Effect::Delay(Delay::default()),
                Effect::Reverb(Reverb::default()),
                Effect::Chorus(Chorus::default()),
                Effect::Flanger(Flanger::default()),
                Effect::Phaser(Phaser::default()),
                Effect::Bitcrusher(Bitcrusher::default()),
                Effect::Saturation(Saturation::default()),
                Effect::Saturation(Saturation {
                    oversample: 4,
                    ..Saturation::default()
                }),
                Effect::Resonant(ResonantFilter {
                    q: 8.0,
                    ..ResonantFilter::default()
                }),
                Effect::Eq(EqBand {
                    gain_db: 6.0,
                    ..EqBand::default()
                }),
                Effect::Gate(Gate {
                    sidechain: Some(effects),
                    ..Gate::default()
                }),
                Effect::Ensemble(Ensemble::default()),
            ],
        )
        .unwrap();
    handle
        .set_effects(effects, &[Effect::HighPass { cutoff_hz: 60.0 }])
        .unwrap();
    handle
        .at(10_001)
        .set_effect(
            music,
            0,
            Effect::LowPass { cutoff_hz: 800.0 },
            Fade::linear(0.05),
        )
        .unwrap();
    handle
        .at(10_001)
        .set_effect(
            music,
            10,
            Effect::Resonant(ResonantFilter {
                cutoff_hz: 12_000.0,
                q: 0.5,
                ..ResonantFilter::default()
            }),
            Fade::linear(0.05),
        )
        .unwrap();
    handle
        .at(10_001)
        .set_effect(
            music,
            11,
            Effect::Eq(EqBand {
                frequency_hz: 150.0,
                q: 4.0,
                gain_db: -18.0,
                ..EqBand::default()
            }),
            Fade::linear(0.05),
        )
        .unwrap();
    handle
        .at(10_001)
        .set_effect(
            music,
            12,
            Effect::Gate(Gate {
                threshold_db: -20.0,
                sidechain: Some(effects),
                ..Gate::default()
            }),
            Fade::linear(0.05),
        )
        .unwrap();
    handle
        .at(20_003)
        .set_effects(effects, &[Effect::Delay(Delay::default())])
        .unwrap();
    handle.at(40_005).set_effects(effects, &[]).unwrap();
    handle
        .at(21_009)
        .set_effect(
            music,
            4,
            Effect::Chorus(Chorus {
                rate: ModulationRate::Beats {
                    beats: 2.0,
                    bpm: 120.0,
                },
                ..Default::default()
            }),
            Fade::linear(0.1),
        )
        .unwrap();
    handle
        .at(22_011)
        .set_effect(
            music,
            7,
            Effect::Bitcrusher(Bitcrusher {
                bits: 5.5,
                ..Default::default()
            }),
            Fade::linear(0.1),
        )
        .unwrap();
    let flac = encode(
        &Audio::new(vec![tone(20_000, 44_100, 330.0)], 44_100).unwrap(),
        AudioFormat::Flac,
    )
    .unwrap();
    let mp3: &'static [u8] = include_bytes!("fixtures/lame-stereo.mp3");
    let blip = Arc::new(Audio::new(vec![tone(3000, 22_050, 880.0)], 22_050).unwrap());
    let same_rate = Arc::new(
        Audio::new(
            vec![tone(2000, 48_000, 440.0), tone(2000, 48_000, 660.0)],
            48_000,
        )
        .unwrap(),
    );

    let song = handle
        .play(
            Decoder::new(mp3).unwrap(),
            &Play {
                bus: music,
                looping: Loop::Whole,
                priority: 255,
                ..Play::default()
            },
        )
        .unwrap();
    handle
        .play(
            Decoder::new(flac).unwrap(),
            &Play {
                bus: music,
                looping: Loop::Region {
                    start: 1000,
                    end: 15_000,
                },
                ..Play::default()
            },
        )
        .unwrap();
    #[cfg(feature = "synth")]
    {
        use audiobox::synth::{RenderOptions, Score, Synth};
        let score: Score = "instrument p wave=pulse vibrato=20,100\nchannel a = @p o5 L [c e g]4"
            .parse()
            .unwrap();
        let synth = Synth::new(
            &score,
            48_000,
            &RenderOptions {
                loops: None,
                ..Default::default()
            },
        )
        .unwrap();
        handle
            .play(
                synth,
                &Play {
                    bus: music,
                    ..Play::default()
                },
            )
            .unwrap();
    }
    // Effects that start, steal, fade, pan and end while counting.
    for i in 0..12u64 {
        let sound = if i % 2 == 0 {
            blip.clone()
        } else {
            same_rate.clone()
        };
        let id = handle
            .at(i * 3000)
            .play(
                sound,
                &Play {
                    bus: effects,
                    pan: -0.8,
                    fade_in: Fade::linear(0.01),
                    instances: Some(
                        Instances::new(i % 2)
                            .max(2)
                            .policy(OverLimit::StopQuietest)
                            .min_gap(0.01),
                    ),
                    variation: Variation {
                        pitch: 1.0,
                        gain_db: 2.0,
                    },
                    ..Play::default()
                },
            )
            .unwrap();
        handle
            .at(i * 3000 + 500)
            .set_pan(id, 0.8, Fade::new(0.02, FadeCurve::EqualPower))
            .unwrap();
        handle
            .at(i * 3000 + 700)
            .set_gain(id, 0.5, Fade::linear(0.01))
            .unwrap();
        handle
            .at(i * 3000 + 800)
            .set_pitch(id, 3.0, Fade::linear(0.02))
            .unwrap();
        handle
            .at(i * 3000 + 1200)
            .set_rate(id, 1.5, Fade::NONE)
            .unwrap();
        handle
            .at(i * 3000 + 1400)
            .pause(id, Fade::linear(0.005))
            .unwrap();
        handle.at(i * 3000 + 1700).resume(id, Fade::NONE).unwrap();
        handle
            .at(i * 3000 + 300)
            .set_position(id, [0.5, 0.2], Fade::linear(0.016))
            .unwrap();
        if i % 3 == 0 {
            handle
                .at(i * 3000 + 900)
                .stop(id, Fade::linear(0.005))
                .unwrap();
        }
    }
    handle
        .at(20_000)
        .set_bus_gain(music, 0.4, Fade::linear(0.5))
        .unwrap();
    handle
        .at(30_000)
        .set_bus_gain(BusId::MASTER, 0.8, Fade::linear(0.1))
        .unwrap();
    handle.at(60_000).stop(song, Fade::linear(0.2)).unwrap();
    handle
        .at(40_000)
        .pause_bus(music, Fade::linear(0.05))
        .unwrap();
    handle
        .at(50_000)
        .resume_bus(music, Fade::linear(0.05))
        .unwrap();

    let mut buffer = vec![0.0f32; 2 * 480];
    let (mut surround, mut spatial_handle) = Mixer::new(MixerConfig {
        channels: 8,
        limiter: Some(MasterLimiter {
            lookahead_ms: 2.0,
            ..Default::default()
        }),
        ..Default::default()
    })
    .unwrap();
    spatial_handle
        .set_effects(
            BusId::MASTER,
            &[
                Effect::LowPass { cutoff_hz: 6000.0 },
                Effect::Compressor(Compressor::default()),
                Effect::Delay(Delay::default()),
                Effect::Reverb(Reverb::default()),
                Effect::Chorus(Chorus::default()),
                Effect::Flanger(Flanger::default()),
                Effect::Phaser(Phaser::default()),
                Effect::Bitcrusher(Bitcrusher::default()),
                Effect::Saturation(Saturation::default()),
            ],
        )
        .unwrap();
    let id = spatial_handle
        .play(
            same_rate.clone(),
            &Play {
                looping: Loop::Whole,
                emitter: Some(Emitter {
                    position: [1.0, 2.0, -3.0],
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .unwrap();
    spatial_handle
        .at(100)
        .set_emitter(
            id,
            Emitter {
                position: [-1.0, 0.0, 2.0],
                velocity: [0.0, 0.0, 30.0],
                ..Default::default()
            },
            Fade::linear(0.1),
        )
        .unwrap();
    spatial_handle
        .at(200)
        .set_listener(
            Listener {
                forward: [1.0, 0.0, 0.0],
                ..Default::default()
            },
            Fade::linear(0.1),
        )
        .unwrap();
    spatial_handle.at(300).pause(id, Fade::NONE).unwrap();
    spatial_handle.at(500).resume(id, Fade::NONE).unwrap();
    let mut surround_buffer = vec![0.0; 8 * 480];
    let mut loudest = 0.0f32;
    COUNTING.set(true);
    for _ in 0..200 {
        mixer.render(&mut buffer);
        surround.render(&mut surround_buffer);
        loudest = buffer.iter().fold(loudest, |m, s| m.max(s.abs()));
    }
    COUNTING.set(false);
    effects_reclamation_stays_off_audio();
    assert_eq!(ALLOCATIONS.load(Ordering::SeqCst), 0, "rendering allocated");
    assert_eq!(FREES.load(Ordering::SeqCst), 0, "rendering freed memory");
    // Finished voices came back to the handle, which frees them here.
    let events: Vec<_> = std::iter::from_fn(|| handle.poll_event()).collect();
    // Every scheduled slot update applied, so its ramp ran while counting.
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, MixerEvent::EffectsRejected(..))),
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(e, MixerEvent::Stolen(_))),
        "{events:?}"
    );
    assert!(events.contains(&MixerEvent::Ended(song)));
    assert!(loudest > 0.1);
}

fn effects_reclamation_stays_off_audio() {
    let (mut mixer, mut handle) = Mixer::new(MixerConfig {
        queue: 2,
        ..Default::default()
    })
    .unwrap();
    let chain = [
        Effect::Delay(Delay::default()),
        Effect::Reverb(Reverb::default()),
        Effect::Chorus(Chorus::default()),
        Effect::Flanger(Flanger::default()),
        Effect::Phaser(Phaser::default()),
    ];
    handle.set_effects(BusId::MASTER, &chain).unwrap();
    handle.set_effects(BusId::MASTER, &chain).unwrap();
    let mut buffer = [0.0; 512];
    COUNTING.set(true);
    mixer.render(&mut buffer);
    for _ in 0..10 {
        mixer.render(&mut buffer);
    }
    COUNTING.set(false);
    // Unpolled owning edits exhaust their credits, even though commands are empty.
    assert!(handle.set_effects(BusId::MASTER, &[]).is_err());
    assert!(matches!(
        handle.poll_event(),
        Some(MixerEvent::EffectsApplied(..))
    ));
    handle.set_effects(BusId::MASTER, &[]).unwrap();
    // Reclamation receiver disappears with an edit pending and a return unpolled.
    drop(handle);
    COUNTING.set(true);
    for _ in 0..10 {
        mixer.render(&mut buffer);
    }
    COUNTING.set(false);
    // Mixer and its retained storage are destroyed with counting disabled.
}

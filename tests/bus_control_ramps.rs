//! Continuous bus pan and send gain (#119): `set_bus_pan` and `set_send_gain` ramp
//! inside the prepared routing graph, without replacing it.
#![cfg(feature = "mixer")]
use audiobox::mixer::*;
use audiobox::{Audio, ErrorCode, FadeCurve};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::f64::consts::FRAC_PI_2;
use std::sync::Arc;

struct Count;
thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}
fn note() {
    if ENABLED.try_with(Cell::get).unwrap_or(false) {
        ALLOCS.with(|a| a.set(a.get() + 1));
    }
}
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note();
        unsafe { System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        note();
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        note();
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        note();
        unsafe { System.realloc(p, l, n) }
    }
}
#[global_allocator]
static GLOBAL: Count = Count;

/// A stereo or mono mixer at 1 kHz, so a fade of 0.1 s is 100 frames.
fn setup(channels: usize) -> (Mixer, MixerHandle) {
    Mixer::new(MixerConfig {
        sample_rate: 1000,
        channels,
        queue: 64,
        buses: vec!["a".into(), "b".into()],
        limiter: None,
        ..Default::default()
    })
    .unwrap()
}
/// A looping constant 1 on `bus`.
fn play_dc(h: &mut MixerHandle, bus: BusId) {
    let audio = Arc::new(Audio::new(vec![vec![1.0; 64]; h.channels()], h.sample_rate()).unwrap());
    h.play(
        audio,
        &Play {
            bus,
            looping: Loop::Whole,
            ..Default::default()
        },
    )
    .unwrap();
}
/// Renders `frames` in blocks of `block`, asserting the render allocates and frees nothing.
fn render(m: &mut Mixer, frames: usize, block: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * m.channels()];
    for chunk in out.chunks_mut(block * m.channels()) {
        ALLOCS.with(|a| a.set(0));
        ENABLED.with(|e| e.set(true));
        m.render(chunk);
        ENABLED.with(|e| e.set(false));
        assert_eq!(ALLOCS.with(Cell::get), 0, "render allocated");
    }
    out
}
fn events(h: &mut MixerHandle) -> Vec<MixerEvent> {
    std::iter::from_fn(|| h.poll_event()).collect()
}
fn send(destination: BusId, gain: f32, position: SendPosition) -> BusSend {
    BusSend {
        destination,
        gain,
        position,
    }
}
/// The documented fade curves: a rising ramp follows the curve and a falling one
/// mirrors it.
fn ramp(from: f64, to: f64, t: f64, curve: FadeCurve) -> f64 {
    let shape = |t: f64| match curve {
        FadeCurve::Linear => t,
        FadeCurve::EqualPower => (t * FRAC_PI_2).sin(),
        FadeCurve::Exponential => t * t,
    };
    if to >= from {
        from + (to - from) * shape(t)
    } else {
        to + (from - to) * shape(1.0 - t)
    }
}
fn close(actual: f32, expected: f64, what: &str) {
    assert!(
        (actual as f64 - expected).abs() < 2e-6,
        "{what}: {actual} != {expected}"
    );
}

/// Bus `a` plays a constant 1 with no main output and one post-fader send to the
/// master, whose gain is what the master hears.
fn send_scene(h: &mut MixerHandle) -> BusId {
    let a = h.bus("a").unwrap();
    h.set_routing(&[BusRouting {
        output: None,
        sends: vec![send(BusId::MASTER, 0.5, SendPosition::PostFader)],
        ..BusRouting::new(a)
    }])
    .unwrap();
    play_dc(h, a);
    a
}

#[test]
fn send_gain_follows_each_curve_and_retargets_from_the_value_reached() {
    for curve in [
        FadeCurve::Linear,
        FadeCurve::EqualPower,
        FadeCurve::Exponential,
    ] {
        let (mut m, mut h) = setup(2);
        let a = send_scene(&mut h);
        let master = BusId::MASTER;
        h.at(100)
            .set_send_gain(a, master, 1.0, Fade::new(0.1, curve))
            .unwrap();
        // Halfway up, a fall to silence starts from the value reached.
        h.at(150)
            .set_send_gain(a, master, 0.0, Fade::new(0.1, curve))
            .unwrap();
        let out = render(&mut m, 300, 64);
        let at150 = ramp(0.5, 1.0, 0.5, curve);
        for (f, frame) in out.chunks_exact(2).enumerate() {
            let expected = match f {
                0..100 => 0.5,
                100..150 => ramp(0.5, 1.0, (f - 100) as f64 / 100.0, curve),
                150..250 => ramp(at150, 0.0, (f - 150) as f64 / 100.0, curve),
                _ => 0.0,
            };
            for &sample in frame {
                close(sample, expected, &format!("{curve:?} frame {f}"));
            }
        }
        assert_eq!(out[2 * 99], 0.5, "unchanged before the ramp");
        assert_eq!(out[2 * 260], 0.0, "exactly at the target after it");
        assert_eq!(events(&mut h).len(), 1, "only RoutingApplied: {curve:?}");
    }
}

#[test]
fn bus_pan_ramps_the_linear_balance_on_the_post_fader_output() {
    let (mut m, mut h) = setup(2);
    let a = h.bus("a").unwrap();
    h.set_routing(&[BusRouting::new(a)]).unwrap();
    play_dc(&mut h, a);
    h.at(10).set_bus_pan(a, 1.0, Fade::linear(0.1)).unwrap();
    h.at(200).set_bus_pan(a, -1.0, Fade::NONE).unwrap();
    // Equal frames apply in submission order: the second command wins.
    h.at(300).set_bus_pan(a, 1.0, Fade::NONE).unwrap();
    h.at(300).set_bus_pan(a, -0.5, Fade::NONE).unwrap();
    let out = render(&mut m, 320, 7);
    for (f, frame) in out.chunks_exact(2).enumerate() {
        let pan = match f {
            0..10 => 0.0,
            10..110 => (f - 10) as f64 / 100.0,
            110..200 => 1.0,
            200..300 => -1.0,
            _ => -0.5,
        };
        close(frame[0], 1.0 - pan.max(0.0), &format!("left {f}"));
        close(frame[1], 1.0 + pan.min(0.0), &format!("right {f}"));
    }
}

#[test]
fn pre_fader_sends_keep_their_tap_while_their_gain_and_the_bus_pan_ramp() {
    let (mut m, mut h) = setup(2);
    let (a, b) = (h.bus("a").unwrap(), h.bus("b").unwrap());
    // `a` feeds `b` pre-fader, so neither a's gain nor its pan reaches `b`.
    h.set_routing(&[BusRouting {
        output: None,
        sends: vec![send(b, 1.0, SendPosition::PreFader)],
        ..BusRouting::new(a)
    }])
    .unwrap();
    h.set_bus_gain(a, 0.25, Fade::NONE).unwrap();
    play_dc(&mut h, a);
    h.at(0).set_bus_pan(a, 1.0, Fade::linear(0.05)).unwrap();
    h.at(0).set_send_gain(a, b, 0.0, Fade::linear(0.1)).unwrap();
    let out = render(&mut m, 120, 13);
    for (f, frame) in out.chunks_exact(2).enumerate() {
        let gain = ramp(1.0, 0.0, (f as f64 / 100.0).min(1.0), FadeCurve::Linear);
        close(frame[0], gain, &format!("left {f}"));
        close(frame[1], gain, &format!("right {f}"));
    }
}

#[test]
fn renders_are_identical_in_any_block_size() {
    let scene = |block: usize| {
        let (mut m, mut h) = setup(2);
        let (a, b) = (h.bus("a").unwrap(), h.bus("b").unwrap());
        h.set_routing(&[
            BusRouting {
                sends: vec![send(b, 0.3, SendPosition::PostFader)],
                pan: -0.25,
                ..BusRouting::new(a)
            },
            BusRouting {
                pan: 0.5,
                ..BusRouting::new(b)
            },
        ])
        .unwrap();
        play_dc(&mut h, a);
        h.at(17)
            .set_send_gain(a, b, 1.5, Fade::new(0.083, FadeCurve::EqualPower))
            .unwrap();
        h.at(40)
            .set_bus_pan(b, -1.0, Fade::new(0.131, FadeCurve::Exponential))
            .unwrap();
        h.at(61).set_bus_pan(a, 0.75, Fade::linear(0.02)).unwrap();
        render(&mut m, 400, block)
    };
    let whole = scene(400);
    for block in [1, 7, 64, 333] {
        assert_eq!(scene(block), whole, "block {block}");
    }
}

#[test]
fn set_routing_installs_constants_and_ends_ramps_in_progress() {
    let (mut m, mut h) = setup(2);
    let a = send_scene(&mut h);
    h.at(0)
        .set_send_gain(a, BusId::MASTER, 1.0, Fade::linear(0.1))
        .unwrap();
    h.at(50)
        .set_routing(&[BusRouting {
            output: None,
            sends: vec![send(BusId::MASTER, 0.2, SendPosition::PostFader)],
            ..BusRouting::new(a)
        }])
        .unwrap();
    let out = render(&mut m, 120, 32);
    close(out[2 * 49], 0.5 + 0.5 * 0.49, "ramping before the edit");
    for f in 50..120 {
        assert_eq!(out[2 * f], 0.2, "frame {f}");
    }
}

#[test]
fn invalid_commands_fail_before_enqueue_and_missing_routes_are_refused_on_application() {
    let (mut m, mut h) = setup(2);
    let (a, b) = (h.bus("a").unwrap(), h.bus("b").unwrap());
    // A bus of a larger mixer does not exist on this one.
    let unknown = Mixer::new(MixerConfig {
        buses: vec!["a".into(), "b".into(), "c".into()],
        ..Default::default()
    })
    .unwrap()
    .1
    .bus("c")
    .unwrap();
    for (pan, bus) in [
        (0.0, BusId::MASTER),
        (0.0, unknown),
        (1.5, a),
        (-1.01, a),
        (f32::NAN, a),
    ] {
        let e = h.set_bus_pan(bus, pan, Fade::NONE).unwrap_err();
        assert_eq!(e.code, ErrorCode::InvalidArgument, "{pan} {bus:?}");
    }
    for (bus, destination, gain) in [
        (BusId::MASTER, a, 1.0),
        (unknown, a, 1.0),
        (a, unknown, 1.0),
        (a, a, 1.0),
        (a, b, -0.1),
        (a, b, f32::INFINITY),
    ] {
        let e = h
            .set_send_gain(bus, destination, gain, Fade::NONE)
            .unwrap_err();
        assert_eq!(
            e.code,
            ErrorCode::InvalidArgument,
            "{bus:?} {destination:?}"
        );
    }
    let (_mono_mixer, mut mono) = setup(1);
    let a1 = mono.bus("a").unwrap();
    assert!(mono.set_bus_pan(a1, 0.5, Fade::NONE).is_err());
    assert!(mono.set_bus_pan(a1, 0.0, Fade::NONE).is_ok());

    // Valid commands that find no graph, or no such send, change nothing.
    play_dc(&mut h, a);
    h.set_bus_pan(a, 1.0, Fade::NONE).unwrap();
    h.set_send_gain(a, b, 1.0, Fade::NONE).unwrap();
    let flat = render(&mut m, 4, 4);
    assert!(flat.iter().all(|&s| s == 1.0), "{flat:?}");
    let rejected = MixerEvent::RoutingControlRejected(a, ErrorCode::InvalidArgument);
    assert_eq!(events(&mut h), [rejected, rejected]);
    h.set_routing(&[BusRouting::new(a)]).unwrap();
    // The main output to the master is not a send.
    h.set_send_gain(a, BusId::MASTER, 0.0, Fade::NONE).unwrap();
    h.set_send_gain(a, b, 0.0, Fade::NONE).unwrap();
    let routed = render(&mut m, 4, 4);
    assert!(routed.iter().all(|&s| s == 1.0), "{routed:?}");
    let events = events(&mut h);
    assert!(matches!(events[0], MixerEvent::RoutingApplied(..)));
    assert_eq!(events[1..], [rejected, rejected]);
}

#[test]
fn commands_due_on_the_same_frame_apply_in_submission_order_whether_now_or_at() {
    for now_last in [true, false] {
        let (mut m, mut h) = setup(2);
        let a = h.bus("a").unwrap();
        h.set_routing(&[BusRouting::new(a)]).unwrap();
        play_dc(&mut h, a);
        render(&mut m, 10, 10);
        // Frame 5 has passed: both commands are due at the next render's start.
        if now_last {
            h.at(5).set_bus_pan(a, 1.0, Fade::NONE).unwrap();
            h.now().set_bus_pan(a, -1.0, Fade::NONE).unwrap();
        } else {
            h.now().set_bus_pan(a, -1.0, Fade::NONE).unwrap();
            h.at(10).set_bus_pan(a, 1.0, Fade::NONE).unwrap();
        }
        let out = render(&mut m, 1, 1);
        let expected = if now_last { [1.0, 0.0] } else { [0.0, 1.0] };
        assert_eq!(out, expected, "now() submitted last: {now_last}");
    }
    // A graph and a control on its new send, both due at once, in that order.
    let (mut m, mut h) = setup(2);
    let a = h.bus("a").unwrap();
    play_dc(&mut h, a);
    h.at(0)
        .set_routing(&[BusRouting {
            output: None,
            sends: vec![send(BusId::MASTER, 1.0, SendPosition::PostFader)],
            ..BusRouting::new(a)
        }])
        .unwrap();
    h.now()
        .set_send_gain(a, BusId::MASTER, 0.25, Fade::NONE)
        .unwrap();
    assert_eq!(render(&mut m, 1, 1), [0.25, 0.25]);
    assert!(matches!(
        events(&mut h)[..],
        [MixerEvent::RoutingApplied(..)]
    ));
}

#[test]
fn an_accepted_command_is_never_left_waiting_for_room() {
    let (mut m, mut h) = Mixer::new(MixerConfig {
        sample_rate: 1000,
        queue: 4,
        buses: vec!["a".into()],
        ..Default::default()
    })
    .unwrap();
    let a = h.bus("a").unwrap();
    h.set_routing(&[BusRouting::new(a)]).unwrap();
    for frame in [100, 200, 300] {
        h.at(frame).set_bus_pan(a, 0.5, Fade::NONE).unwrap();
    }
    // The routing edit and three future controls fill the queue of four.
    let full = h.now().set_bus_pan(a, 1.0, Fade::NONE).unwrap_err();
    assert_eq!(full.code, ErrorCode::LimitExceeded);
    render(&mut m, 150, 50);
    // The edit and the control at 100 applied, freeing two places.
    h.now().set_bus_pan(a, 1.0, Fade::NONE).unwrap();
    h.at(400).set_bus_pan(a, 1.0, Fade::NONE).unwrap();
    assert!(h.now().set_bus_pan(a, 1.0, Fade::NONE).is_err());
    render(&mut m, 300, 300);
    for _ in 0..4 {
        h.at(1000).set_bus_pan(a, 0.0, Fade::NONE).unwrap();
    }
}

#[test]
fn routing_controls_never_reselect_virtual_voices() {
    // One physical slot and two voices whose scores cross at frame 34, inside the
    // quantum from 32 to 64: reselecting at a command's frame would let the
    // louder voice in before the quantum ends.
    let scene = |command: u8| {
        let (mut m, mut h) = Mixer::new(MixerConfig {
            sample_rate: 1000,
            channels: 2,
            max_voices: 1,
            virtual_voices: Some(VirtualVoices {
                capacity: 4,
                threshold: 0.0,
            }),
            buses: vec!["a".into(), "b".into()],
            limiter: None,
            ..Default::default()
        })
        .unwrap();
        let (a, b) = (h.bus("a").unwrap(), h.bus("b").unwrap());
        h.set_routing(&[BusRouting::new(a)]).unwrap();
        for (level, fading) in [(1.0f32, true), (0.5, false)] {
            let audio = Arc::new(Audio::new(vec![vec![level; 64]; 2], 1000).unwrap());
            let id = h
                .play(
                    audio,
                    &Play {
                        bus: a,
                        looping: Loop::Whole,
                        ..Default::default()
                    },
                )
                .unwrap();
            if fading {
                h.set_gain(id, 0.0, Fade::linear(0.068)).unwrap();
            }
        }
        match command {
            // An accepted pan that changes nothing.
            1 => h.at(35).set_bus_pan(a, 0.0, Fade::NONE).unwrap(),
            // A send that does not exist: refused when it applies.
            2 => h.at(35).set_send_gain(a, b, 1.0, Fade::NONE).unwrap(),
            _ => {}
        }
        render(&mut m, 200, 200)
    };
    let quiet = scene(0);
    assert_ne!(quiet[2 * 33], quiet[2 * 100], "the selection changes");
    assert_eq!(scene(1), quiet, "accepted no-op");
    assert_eq!(scene(2), quiet, "rejected");
}

#[test]
fn a_dropped_mixer_is_reported_before_a_full_queue() {
    let (m, mut h) = Mixer::new(MixerConfig {
        queue: 2,
        buses: vec!["a".into()],
        ..Default::default()
    })
    .unwrap();
    let a = h.bus("a").unwrap();
    h.at(100).set_bus_pan(a, 0.0, Fade::NONE).unwrap();
    h.at(100).set_bus_pan(a, 0.0, Fade::NONE).unwrap();
    let full = h.now().set_bus_pan(a, 0.0, Fade::NONE).unwrap_err();
    assert_eq!(full.code, ErrorCode::LimitExceeded);
    drop(m);
    let dropped = h.now().set_bus_pan(a, 0.0, Fade::NONE).unwrap_err();
    assert_eq!(dropped.code, ErrorCode::InvalidArgument);
}

#[test]
fn ramps_run_on_the_mixer_clock_through_a_pause_and_on_solo_disabled_sends() {
    let (mut m, mut h) = setup(2);
    let a = send_scene(&mut h);
    h.at(0)
        .set_send_gain(a, BusId::MASTER, 1.0, Fade::linear(0.1))
        .unwrap();
    h.at(20).pause_bus(a, Fade::NONE).unwrap();
    h.at(60).resume_bus(a, Fade::NONE).unwrap();
    let out = render(&mut m, 120, 9);
    for (f, frame) in out.chunks_exact(2).enumerate() {
        let expected = if (20..60).contains(&f) {
            0.0
        } else {
            ramp(0.5, 1.0, (f as f64 / 100.0).min(1.0), FadeCurve::Linear)
        };
        close(frame[0], expected, &format!("frame {f}"));
    }

    // `b` is soloed, so a's send to the master is disabled: ramping it neither
    // sounds nor is refused, and it applies once the solo ends.
    let (mut m, mut h) = setup(2);
    let (a, b) = (h.bus("a").unwrap(), h.bus("b").unwrap());
    let routes = |solo: bool| {
        [
            BusRouting {
                output: None,
                sends: vec![send(BusId::MASTER, 0.5, SendPosition::PostFader)],
                ..BusRouting::new(a)
            },
            BusRouting {
                solo,
                ..BusRouting::new(b)
            },
        ]
    };
    h.set_routing(&routes(true)).unwrap();
    play_dc(&mut h, a);
    h.at(10)
        .set_send_gain(a, BusId::MASTER, 0.75, Fade::linear(0.01))
        .unwrap();
    let out = render(&mut m, 50, 50);
    assert!(out.iter().all(|&s| s == 0.0));
    assert!(matches!(
        events(&mut h)[..],
        [MixerEvent::RoutingApplied(..)]
    ));
    // A new graph installs its own constant send gain.
    h.set_routing(&routes(false)).unwrap();
    assert_eq!(render(&mut m, 1, 1), [0.5, 0.5]);
}

#[test]
fn inserts_and_sidechain_keys_see_the_ramped_pan_identically_in_any_block() {
    use audiobox::mixer::effects::{Compressor, Delay, Effect, EffectTime};
    let scene = |block: usize| {
        let (mut m, mut h) = setup(2);
        let (a, b) = (h.bus("a").unwrap(), h.bus("b").unwrap());
        h.set_routing(&[BusRouting {
            sends: vec![send(b, 0.5, SendPosition::PostFader)],
            ..BusRouting::new(a)
        }])
        .unwrap();
        h.set_effects(
            a,
            &[Effect::Delay(Delay {
                time: EffectTime::Seconds(0.013),
                max_seconds: 0.05,
                feedback: 0.6,
                mix: 0.5,
            })],
        )
        .unwrap();
        // b's compressor is keyed by a's post-pan output.
        h.set_effects(
            b,
            &[Effect::Compressor(Compressor {
                threshold_db: -30.0,
                ratio: 8.0,
                attack_ms: 1.0,
                release_ms: 20.0,
                makeup_db: 0.0,
                depth: 1.0,
                sidechain: Some(a),
            })],
        )
        .unwrap();
        // A left-only impulse train into a.
        let mut left = vec![0.0f32; 50];
        left[0] = 1.0;
        let audio = Arc::new(Audio::new(vec![left, vec![0.0; 50]], 1000).unwrap());
        h.play(
            audio,
            &Play {
                bus: a,
                looping: Loop::Whole,
                ..Default::default()
            },
        )
        .unwrap();
        h.at(30)
            .set_bus_pan(a, 0.8, Fade::new(0.2, FadeCurve::EqualPower))
            .unwrap();
        h.at(120)
            .set_send_gain(a, b, 2.0, Fade::new(0.15, FadeCurve::Exponential))
            .unwrap();
        render(&mut m, 500, block)
    };
    let whole = scene(500);
    assert!(whole.iter().any(|&s| s != 0.0));
    for block in [1, 7, 64, 333] {
        assert_eq!(scene(block), whole, "block {block}");
    }
}

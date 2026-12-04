//! Passive bus taps (#120): `Mixer::render_with_taps` captures pre- and
//! post-fader bus signals over the rendered frames without changing the output.
#![cfg(feature = "mixer")]
use audiobox::mixer::effects::*;
use audiobox::mixer::*;
use audiobox::{Audio, ErrorCode, FadeCurve};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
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

const FRAMES: usize = 1500;

thread_local! {
    /// The Virtual scene's inaudible voice, last created on this thread.
    static QUIET: Cell<Option<VoiceId>> = const { Cell::new(None) };
}

#[derive(Clone, Copy, Debug)]
enum Path {
    /// No effects and no routing graph.
    Plain,
    /// Inserts with a sidechain key and saturation, flat routing.
    Effects,
    /// A routing graph with a delayed group, a pre-fader return, mute and solo.
    Routing,
    /// The routing graph with virtual voices, which split segments on a quantum.
    Virtual,
}
const PATHS: [Path; 4] = [Path::Plain, Path::Effects, Path::Routing, Path::Virtual];
fn routed(path: Path) -> bool {
    matches!(path, Path::Routing | Path::Virtual)
}

/// A stereo 1 kHz mixer with buses a, b, group and echo, playing a looping
/// impulse train on a and a looping ramp on b, with gain and pause fades.
fn scene(path: Path) -> (Mixer, MixerHandle) {
    // A -12 dB ceiling, which the mix exceeds.
    let limiter = MasterLimiter {
        ceiling_db: -12.0,
        ..Default::default()
    };
    scene_with(path, Some(limiter), true)
}
/// The scene with a given limiter and, before the solo, b muted or not.
fn scene_with(path: Path, limiter: Option<MasterLimiter>, mute: bool) -> (Mixer, MixerHandle) {
    let (mixer, mut h) = Mixer::new(MixerConfig {
        sample_rate: 1000,
        channels: 2,
        queue: 64,
        buses: vec!["a".into(), "b".into(), "group".into(), "echo".into()],
        limiter,
        virtual_voices: matches!(path, Path::Virtual).then(VirtualVoices::default),
        ..Default::default()
    })
    .unwrap();
    let [a, b, group, echo] = ["a", "b", "group", "echo"].map(|n| h.bus(n).unwrap());
    let mut impulses = vec![0.0f32; 50];
    impulses[0] = 1.0;
    let ramp: Vec<f32> = (0..64).map(|i| i as f32 / 64.0 - 0.5).collect();
    for (bus, samples) in [(a, impulses), (b, ramp)] {
        let audio = Arc::new(Audio::new(vec![samples.clone(), samples], 1000).unwrap());
        let play = Play {
            bus,
            looping: Loop::Whole,
            ..Default::default()
        };
        h.play(audio, &play).unwrap();
    }
    if let Path::Virtual = path {
        // A voice below the audibility threshold, which advances without mixing.
        let audio = Arc::new(Audio::new(vec![vec![1.0; 64]; 2], 1000).unwrap());
        let quiet = Play {
            bus: group,
            gain: 1e-6,
            looping: Loop::Whole,
            ..Default::default()
        };
        let id = h.play(audio, &quiet).unwrap();
        QUIET.with(|q| q.set(Some(id)));
    }
    if !matches!(path, Path::Plain) {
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
        h.set_effects(
            b,
            &[
                Effect::Compressor(Compressor {
                    threshold_db: -30.0,
                    ratio: 8.0,
                    attack_ms: 1.0,
                    release_ms: 20.0,
                    sidechain: Some(a),
                    ..Default::default()
                }),
                Effect::Saturation(Saturation::default()),
            ],
        )
        .unwrap();
    }
    if routed(path) {
        // A delay on the group, whose tail rings on after the solo leaves it out.
        h.set_effects(
            group,
            &[Effect::Delay(Delay {
                time: EffectTime::Seconds(0.007),
                max_seconds: 0.05,
                feedback: 0.7,
                mix: 0.5,
            })],
        )
        .unwrap();
        let send = |destination, gain, position| BusSend {
            destination,
            gain,
            position,
        };
        h.set_routing(&[
            BusRouting {
                output: Some(group),
                sends: vec![send(echo, 0.5, SendPosition::PreFader)],
                pan: -0.4,
                ..BusRouting::new(a)
            },
            BusRouting {
                output: Some(group),
                muted: mute,
                ..BusRouting::new(b)
            },
        ])
        .unwrap();
        // From frame 900, echo is soloed: a reaches master only through the echo
        // return, and b, on no path through echo, is left out.
        h.at(900)
            .set_routing(&[
                BusRouting {
                    output: Some(group),
                    sends: vec![send(echo, 0.5, SendPosition::PreFader)],
                    ..BusRouting::new(a)
                },
                BusRouting {
                    output: Some(group),
                    muted: true,
                    ..BusRouting::new(b)
                },
                BusRouting {
                    solo: true,
                    ..BusRouting::new(echo)
                },
            ])
            .unwrap();
    }
    h.at(200)
        .set_bus_gain(a, 0.25, Fade::new(0.3, FadeCurve::EqualPower))
        .unwrap();
    h.at(300)
        .set_bus_gain(BusId::MASTER, 0.5, Fade::new(0.2, FadeCurve::Linear))
        .unwrap();
    h.at(600)
        .pause_bus(b, Fade::new(0.1, FadeCurve::Linear))
        .unwrap();
    h.at(800)
        .resume_bus(b, Fade::new(0.05, FadeCurve::Linear))
        .unwrap();
    (mixer, h)
}

const BUSES: [&str; 5] = ["master", "a", "b", "group", "echo"];
const POINTS: [TapPoint; 2] = [TapPoint::PreFader, TapPoint::PostFader];

fn bus(h: &MixerHandle, name: &str) -> BusId {
    if name == "master" {
        BusId::MASTER
    } else {
        h.bus(name).unwrap()
    }
}

/// Renders `FRAMES` in blocks of `block` with every bus tapped at both points,
/// asserting no render allocates: the output and the ten taps.
fn render_tapped(path: Path, block: usize) -> (Vec<f32>, Vec<Vec<f32>>) {
    tapped(scene(path), path, block)
}
/// The routing scene's taps with b left unmuted.
fn render_tapped_unmuted() -> Vec<Vec<f32>> {
    tapped(scene_with(Path::Routing, None, false), Path::Routing, 100).1
}
fn tapped((mut m, h): (Mixer, MixerHandle), path: Path, block: usize) -> (Vec<f32>, Vec<Vec<f32>>) {
    let ids: Vec<BusId> = BUSES.iter().map(|n| bus(&h, n)).collect();
    let mut out = vec![0.0; FRAMES * 2];
    let mut taps = vec![vec![0.0; FRAMES * 2]; ids.len() * POINTS.len()];
    let mut chunks: Vec<_> = taps.iter_mut().map(|t| t.chunks_mut(block * 2)).collect();
    let mut views: Vec<Tap> = Vec::with_capacity(taps_len(&ids));
    for chunk in out.chunks_mut(block * 2) {
        views.clear();
        for (i, chunks) in chunks.iter_mut().enumerate() {
            views.push(Tap {
                bus: ids[i / POINTS.len()],
                point: POINTS[i % POINTS.len()],
                out: chunks.next().unwrap(),
            });
        }
        ALLOCS.with(|a| a.set(0));
        ENABLED.with(|e| e.set(true));
        m.render_with_taps(chunk, &mut views).unwrap();
        ENABLED.with(|e| e.set(false));
        assert_eq!(ALLOCS.with(Cell::get), 0, "{path:?}: render allocated");
    }
    drop(views);
    drop(chunks);
    if let Path::Virtual = path {
        let quiet = QUIET.with(Cell::get).unwrap();
        let state = h.voice_status(quiet).unwrap().state;
        assert_eq!(state, VoiceState::Virtual, "the quiet voice is virtual");
    }
    (out, taps)
}
fn taps_len(ids: &[BusId]) -> usize {
    ids.len() * POINTS.len()
}
fn tap<'a>(taps: &'a [Vec<f32>], name: &str, point: TapPoint) -> &'a [f32] {
    let b = BUSES.iter().position(|&n| n == name).unwrap();
    let p = POINTS.iter().position(|&q| q == point).unwrap();
    &taps[b * POINTS.len() + p]
}
fn render_plain(path: Path, block: usize) -> Vec<f32> {
    let (mut m, _h) = scene(path);
    let mut out = vec![0.0; FRAMES * 2];
    for chunk in out.chunks_mut(block * 2) {
        m.render(chunk);
    }
    out
}
fn loud(samples: &[f32]) -> bool {
    samples.iter().any(|s| s.abs() > 1e-3)
}
/// Sample bits, so that +0.0 and -0.0 differ.
fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|s| s.to_bits()).collect()
}

#[test]
fn taps_leave_the_output_unchanged_and_ignore_the_block_size() {
    for path in PATHS {
        let (out, taps) = render_tapped(path, 37);
        assert!(loud(&out), "{path:?}");
        // 1500 frames in one call cross the mixer's internal 256-frame block.
        for block in [37, 256, FRAMES] {
            let (tapped_out, tapped_taps) = render_tapped(path, block);
            let plain = render_plain(path, block);
            assert_eq!(bits(&tapped_out), bits(&plain), "{path:?}: output");
            assert_eq!(bits(&tapped_out), bits(&out), "{path:?}: {block}");
            for (i, (t, u)) in taps.iter().zip(&tapped_taps).enumerate() {
                assert_eq!(bits(t), bits(u), "{path:?}: tap {i} in blocks of {block}");
            }
        }
        // Every bus is heard at both points somewhere, pause fades included.
        for (i, t) in taps.iter().enumerate() {
            let named = i / POINTS.len();
            let unused = matches!(path, Path::Plain | Path::Effects) && named >= 3;
            assert_eq!(loud(t), !unused, "{path:?}: tap {i}");
        }
    }
}

#[test]
fn taps_follow_the_documented_placement() {
    for path in PATHS {
        let (_out, taps) = render_tapped(path, 64);
        let (pre, post) = (
            tap(&taps, "a", TapPoint::PreFader),
            tap(&taps, "a", TapPoint::PostFader),
        );
        // Before the gain ramp, a is at unity gain (and centered off the graph).
        if routed(path) {
            // Pan -0.4 keeps the left channel and scales the right by 0.6.
            for f in 0..200 {
                assert_eq!(post[2 * f], pre[2 * f], "{path:?}: {f}");
                let right = (pre[2 * f + 1] as f64 * (1.0 + (-0.4f32) as f64)) as f32;
                assert_eq!(post[2 * f + 1], right, "{path:?}: {f}");
            }
        } else {
            assert_eq!(pre[..400], post[..400], "{path:?}");
        }
        // After the ramp a sits at a quarter of its pre-fader signal.
        for f in 500..900 {
            let quarter = (pre[2 * f] as f64 * 0.25) as f32;
            assert_eq!(post[2 * f], quarter, "{path:?}: {f}");
        }
        // The master's post-fader tap is the mix at half its pre-fader signal.
        let (mpre, mpost) = (
            tap(&taps, "master", TapPoint::PreFader),
            tap(&taps, "master", TapPoint::PostFader),
        );
        for (f, (&p, &q)) in mpre.iter().zip(mpost).enumerate().skip(1000) {
            assert_eq!(q, (p as f64 * 0.5) as f32, "{path:?}: {f}");
        }
        // b is paused from 700 until its resume at 800.
        let b = tap(&taps, "b", TapPoint::PreFader);
        assert!(b[1400..1600].iter().all(|&s| s == 0.0), "{path:?}");
        assert!(loud(&b[1200..1400]) && loud(&b[1600..1800]), "{path:?}");
        // At unity gain and centered, b's pre-fader tap carries the pause fades
        // its post-fader tap does.
        let b_post = tap(&taps, "b", TapPoint::PostFader);
        assert_eq!(bits(b), bits(b_post), "{path:?}");
        if routed(path) {
            // Echo, without inserts, receives only a's pre-fader send at 0.5.
            let echo = tap(&taps, "echo", TapPoint::PreFader);
            let sent: Vec<f32> = pre.iter().map(|&s| (s as f64 * 0.5) as f32).collect();
            assert_eq!(echo, &sent[..], "{path:?}");
            assert!(loud(echo), "{path:?}");
        }
    }
}

#[test]
fn the_master_tap_is_the_output_before_the_limiter() {
    for path in PATHS {
        let (mut m, _h) = scene(path);
        let mut out = vec![0.0; FRAMES * 2];
        let mut master = vec![0.0; FRAMES * 2];
        let mut taps = [Tap {
            bus: BusId::MASTER,
            point: TapPoint::PostFader,
            out: &mut master,
        }];
        m.render_with_taps(&mut out, &mut taps).unwrap();
        // The same scene without a limiter renders exactly the master tap.
        let (mut unlimited, _h) = scene_with(path, None, true);
        let mut free = vec![0.0; FRAMES * 2];
        unlimited.render(&mut free);
        assert_eq!(bits(&master), bits(&free), "{path:?}");
        // The impulses peak above the ceiling, so the limited output differs.
        let peak = master.iter().fold(0.0f32, |p, s| p.max(s.abs()));
        assert!(peak > 0.3, "{path:?}: {peak}");
        assert_ne!(out, master, "{path:?}");
    }
}

#[test]
fn mute_gates_the_routes_and_solo_the_inputs() {
    let (_out, taps) = render_tapped(Path::Routing, 100);
    let unmuted = render_tapped_unmuted();
    let before = |t: &[f32]| t[..2 * 600].to_vec();
    // Muted b still captures its own signal, exactly as when unmuted, but it no
    // longer reaches the group.
    let b = before(tap(&taps, "b", TapPoint::PostFader));
    assert!(loud(&b));
    assert_eq!(b, before(tap(&unmuted, "b", TapPoint::PostFader)));
    let group = before(tap(&taps, "group", TapPoint::PreFader));
    assert_ne!(group, before(tap(&unmuted, "group", TapPoint::PreFader)));
    assert!(loud(&group));
    // Soloed echo leaves the group out and b, on no path through it, discards its
    // input; a, upstream of echo, and echo itself are captured.
    // The group's delay still rings from frame 900, but its taps are silent.
    let after = |t: &[f32]| t[2 * 900..2 * FRAMES].to_vec();
    for point in POINTS {
        for name in ["group", "b"] {
            let silent = after(tap(&taps, name, point));
            assert!(silent.iter().all(|&s| s == 0.0), "{name} {point:?}");
        }
    }
    assert!(loud(&after(tap(&taps, "a", TapPoint::PostFader))));
    assert!(loud(&after(tap(&taps, "echo", TapPoint::PostFader))));
}

#[test]
fn invalid_taps_render_nothing() {
    let (mut m, h) = scene(Path::Plain);
    let a = h.bus("a").unwrap();
    let (other, other_handle) = Mixer::new(MixerConfig {
        buses: (0..8).map(|i| i.to_string()).collect(),
        ..Default::default()
    })
    .unwrap();
    let foreign = other_handle.bus("7").unwrap();
    drop((other, other_handle));
    let mut out = vec![0.0; 64];
    let mut short = vec![0.0; 62];
    let mut fine = vec![7.0; 64];
    for (bus, len) in [(a, 62), (foreign, 64)] {
        let mut buffer = if len == 62 {
            short.clone()
        } else {
            fine.clone()
        };
        let mut taps = [Tap {
            bus,
            point: TapPoint::PostFader,
            out: &mut buffer,
        }];
        let error = m.render_with_taps(&mut out, &mut taps).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert_eq!(m.frame(), 0);
    }
    // A valid tap is overwritten from its start, silence included.
    let mut taps = [Tap {
        bus: a,
        point: TapPoint::PreFader,
        out: &mut fine,
    }];
    m.render_with_taps(&mut out, &mut taps).unwrap();
    assert_eq!(m.frame(), 32);
    assert!(fine.iter().all(|&s| s != 7.0));
    short.clear();
}

//! Multiband compression and mid/side stages (#135).
#![cfg(feature = "mixer")]
use audiobox::mixer::effects::*;
use audiobox::mixer::*;
use audiobox::{Audio, ErrorCode, FadeCurve};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::f64::consts::TAU;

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

const RATE: u32 = 48_000;

fn mixer(channels: usize) -> (Mixer, MixerHandle) {
    Mixer::new(MixerConfig {
        sample_rate: RATE,
        channels,
        limiter: None,
        ..Default::default()
    })
    .unwrap()
}
/// Renders `data` (one vector per channel) through master `effects`, in blocks
/// of `block` frames, asserting no render allocates. Interleaved output.
fn render(effects: &[Effect], data: &[Vec<f32>], block: usize) -> Vec<f32> {
    let (mut m, mut h) = mixer(data.len());
    h.set_effects(BusId::MASTER, effects).unwrap();
    h.play(Audio::new(data.to_vec(), RATE).unwrap(), &Play::default())
        .unwrap();
    let mut out = vec![0.0f32; data[0].len() * data.len()];
    for chunk in out.chunks_mut(block * data.len()) {
        ALLOCS.with(|a| a.set(0));
        ENABLED.with(|e| e.set(true));
        m.render(chunk);
        ENABLED.with(|e| e.set(false));
        assert_eq!(ALLOCS.with(Cell::get), 0, "render allocated");
    }
    out
}
fn sine(hz: f64, amplitude: f64, frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|i| (amplitude * (TAU * hz * i as f64 / RATE as f64).sin()) as f32)
        .collect()
}
/// Amplitude of the `hz` component over the second half of `samples`.
fn amplitude(samples: &[f32], hz: f64) -> f64 {
    let start = samples.len() / 2;
    let (mut s, mut c) = (0.0, 0.0);
    for (i, &v) in samples.iter().enumerate().skip(start) {
        let phase = TAU * hz * i as f64 / RATE as f64;
        s += v as f64 * phase.sin();
        c += v as f64 * phase.cos();
    }
    (s * s + c * c).sqrt() * 2.0 / (samples.len() - start) as f64
}
fn db(gain: f64) -> f64 {
    20.0 * gain.log10()
}
/// Gain in dB of master `effects` on a mono sine at `hz`.
fn gain_db(effects: &[Effect], hz: f64) -> f64 {
    let input = sine(hz, 0.25, RATE as usize);
    db(amplitude(&render(effects, &[input], 512), hz) / 0.25)
}
fn channel(interleaved: &[f32], c: usize) -> Vec<f32> {
    interleaved.iter().skip(c).step_by(2).copied().collect()
}
fn noise(frames: usize, seed: u32) -> Vec<f32> {
    let mut state = seed;
    (0..frames)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state as f64 / u32::MAX as f64 - 0.5) as f32 * 0.6
        })
        .collect()
}
fn multiband(bands: u8, crossovers_hz: [f32; 3], band: [Band; 4]) -> Effect {
    Effect::Multiband(Multiband {
        bands,
        crossovers_hz,
        band,
    })
}
fn gain(gain_db: f32) -> Band {
    Band {
        gain_db,
        ..Band::default()
    }
}

#[test]
fn neutral_bands_sum_to_a_flat_magnitude() {
    let neutral = [Band::default(); 4];
    for (bands, crossovers) in [
        (2, [1000.0, 0.0, 0.0]),
        (3, [200.0, 2000.0, 0.0]),
        (4, [120.0, 900.0, 6000.0]),
    ] {
        let effect = multiband(bands, crossovers, neutral);
        for hz in [
            30.0, 100.0, 119.0, 120.0, 200.0, 450.0, 900.0, 1000.0, 2000.0, 3000.0, 6000.0, 9000.0,
            16_000.0,
        ] {
            let g = gain_db(&[effect], hz);
            assert!(g.abs() < 0.01, "{bands} bands at {hz} Hz: {g} dB");
        }
    }
}

#[test]
fn band_gains_shape_the_spectrum_with_linkwitz_riley_slopes() {
    let effect = multiband(
        3,
        [200.0, 2000.0, 0.0],
        [gain(6.0), gain(0.0), gain(-6.0), Band::default()],
    );
    // Far from the crossovers each band's gain applies alone.
    assert!((gain_db(&[effect], 30.0) - 6.0).abs() < 0.05);
    assert!(gain_db(&[effect], 630.0).abs() < 0.2);
    assert!((gain_db(&[effect], 16_000.0) + 6.0).abs() < 0.05);
    // A single boosted band of a two-band split: -6 dB at the crossover in each
    // band, so the gains sum in amplitude there: (2 + 1) / 2.
    let low = multiband(
        2,
        [1000.0, 0.0, 0.0],
        [gain(6.0206), gain(0.0), gain(0.0), gain(0.0)],
    );
    let at = gain_db(&[low], 1000.0);
    assert!((at - db(1.5)).abs() < 0.05, "{at}");
    // Fourth-order slope: an octave above, the low band is 1/(1 + 2^4) of itself.
    let only = multiband(
        2,
        [1000.0, 0.0, 0.0],
        [gain(0.0), gain(-24.0), gain(0.0), gain(0.0)],
    );
    let octave = 10f64.powf(gain_db(&[only], 2000.0) / 20.0);
    let expected = 1.0 / 17.0 + 16.0 / 17.0 * 10f64.powf(-24.0 / 20.0);
    assert!((octave - expected).abs() < 0.01, "{octave} vs {expected}");
}

#[test]
fn each_band_compresses_only_its_own_signal() {
    // A loud 60 Hz tone and a quiet 6 kHz tone; only the low band compresses.
    let frames = RATE as usize;
    let low = sine(60.0, 0.5, frames);
    let high = sine(6000.0, 0.05, frames);
    let mix: Vec<f32> = low.iter().zip(&high).map(|(a, b)| a + b).collect();
    let squeeze = Band {
        threshold_db: -20.0,
        ratio: 4.0,
        attack_ms: 0.0,
        release_ms: 2000.0,
        gain_db: 0.0,
    };
    let effect = multiband(
        2,
        [500.0, 0.0, 0.0],
        [squeeze, Band::default(), Band::default(), Band::default()],
    );
    let out = render(&[effect], &[mix], 256);
    // The low band's peak holds the gain at the design value for that peak: the
    // band's 60 Hz level is 1 / (1 + (60/500)^4) of the tone.
    let peak = 0.5 / (1.0 + (60.0f64 / 500.0).powi(4));
    let threshold = 10f64.powf(-20.0 / 20.0);
    let reduction = (threshold / peak).powf(1.0 - 1.0 / 4.0);
    let expected = 0.5 * reduction;
    let got = amplitude(&out, 60.0);
    assert!((db(got) - db(expected)).abs() < 0.2, "{got} vs {expected}");
    // The quiet high band passes untouched.
    let high_out = amplitude(&out, 6000.0);
    assert!((db(high_out) - db(0.05)).abs() < 0.1, "{high_out}");
}

#[test]
fn mid_side_round_trips_and_width_scales_the_side() {
    let frames = 4096;
    let (l, r) = (noise(frames, 1), noise(frames, 2));
    let input = [l.clone(), r.clone()];
    let trip = render(
        &[
            Effect::MidSide(MidSide::Encode),
            Effect::MidSide(MidSide::Decode),
        ],
        &input,
        512,
    );
    for i in 0..frames {
        assert!((trip[2 * i] - l[i]).abs() <= 1e-7, "{i}");
        assert!((trip[2 * i + 1] - r[i]).abs() <= 1e-7, "{i}");
    }
    let encoded = render(&[Effect::MidSide(MidSide::Encode)], &input, 512);
    for i in 0..frames {
        let mid = ((l[i] as f64 + r[i] as f64) * 0.5) as f32;
        let side = ((l[i] as f64 - r[i] as f64) * 0.5) as f32;
        assert_eq!((encoded[2 * i], encoded[2 * i + 1]), (mid, side));
    }
    for width in [0.0f32, 1.0, 2.0, 3.5] {
        let out = render(&[Effect::Width { width }], &input, 512);
        for i in 0..frames {
            let (ol, or) = (out[2 * i] as f64, out[2 * i + 1] as f64);
            let (il, ir) = (l[i] as f64, r[i] as f64);
            assert!(((ol + or) - (il + ir)).abs() < 1e-6, "mid kept at {width}");
            let side = (ol - or) - width as f64 * (il - ir);
            assert!(side.abs() < 1e-6, "side scaled by {width}");
        }
    }
}

#[test]
fn a_channel_stage_limits_effects_to_mid_or_side() {
    let frames = RATE as usize;
    // Mid: a 1 kHz tone. Side: a 50 Hz tone (bass that should be mono).
    let mid = sine(1000.0, 0.3, frames);
    let side = sine(50.0, 0.2, frames);
    let l: Vec<f32> = mid.iter().zip(&side).map(|(m, s)| m + s).collect();
    let r: Vec<f32> = mid.iter().zip(&side).map(|(m, s)| m - s).collect();
    let chain = [
        Effect::MidSide(MidSide::Encode),
        Effect::Channels(Channels::Side),
        Effect::Resonant(ResonantFilter {
            mode: ResonantMode::HighPass,
            slope: FilterSlope::Db24,
            cutoff_hz: 200.0,
            q: std::f32::consts::FRAC_1_SQRT_2,
        }),
        Effect::Channels(Channels::All),
        Effect::MidSide(MidSide::Decode),
    ];
    let out = render(&chain, &[l.clone(), r.clone()], 300);
    let (ol, or) = (channel(&out, 0), channel(&out, 1));
    let out_mid: Vec<f32> = ol.iter().zip(&or).map(|(a, b)| (a + b) * 0.5).collect();
    let out_side: Vec<f32> = ol.iter().zip(&or).map(|(a, b)| (a - b) * 0.5).collect();
    // The mid passes exactly (within f32 rounding); the side bass is removed.
    let worst = out_mid
        .iter()
        .zip(&mid)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(worst < 1e-6, "{worst}");
    assert!(amplitude(&out_side, 50.0) < 0.2 * 0.02);
    // A compressor scoped to the mid hears only the mid: a loud side does not
    // pump it, and the side passes unchanged.
    let loud_side: Vec<f32> = sine(80.0, 0.9, frames);
    let quiet_mid = sine(1000.0, 0.05, frames);
    let l: Vec<f32> = quiet_mid
        .iter()
        .zip(&loud_side)
        .map(|(m, s)| m + s)
        .collect();
    let r: Vec<f32> = quiet_mid
        .iter()
        .zip(&loud_side)
        .map(|(m, s)| m - s)
        .collect();
    let chain = [
        Effect::MidSide(MidSide::Encode),
        Effect::Channels(Channels::Mid),
        Effect::Compressor(Compressor {
            threshold_db: -20.0,
            ratio: 10.0,
            attack_ms: 0.0,
            ..Default::default()
        }),
    ];
    let out = render(&chain, &[l, r], 300);
    assert!((db(amplitude(&channel(&out, 0), 1000.0)) - db(0.05)).abs() < 0.01);
    let side = channel(&out, 1);
    let worst = side
        .iter()
        .zip(&loud_side)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(worst < 1e-6, "side changed by {worst}");
}

#[test]
fn chunked_and_ramped_processing_matches_one_block() {
    let frames = 6000;
    let input = [noise(frames, 3), noise(frames, 4)];
    // `edits`: bit 0 schedules the multiband ramp at 1000, bit 1 the width ramp
    // at 2000.
    let scene = |block: usize, edits: u8| {
        let (mut m, mut h) = mixer(2);
        let squeeze = Band {
            threshold_db: -24.0,
            ratio: 3.0,
            attack_ms: 2.0,
            release_ms: 40.0,
            gain_db: 2.0,
        };
        let bands = Multiband {
            bands: 4,
            crossovers_hz: [150.0, 1200.0, 7000.0],
            band: [squeeze; 4],
        };
        h.set_effects(
            BusId::MASTER,
            &[
                Effect::Multiband(bands),
                Effect::MidSide(MidSide::Encode),
                Effect::Channels(Channels::Side),
                Effect::Gate(Gate::default()),
                Effect::Channels(Channels::All),
                Effect::MidSide(MidSide::Decode),
                Effect::Width { width: 1.0 },
            ],
        )
        .unwrap();
        h.play(Audio::new(input.to_vec(), RATE).unwrap(), &Play::default())
            .unwrap();
        // Crossovers and band gains move, and the width widens.
        let moved = Multiband {
            crossovers_hz: [300.0, 2500.0, 9000.0],
            band: [Band {
                gain_db: -4.0,
                ..squeeze
            }; 4],
            ..bands
        };
        if edits & 1 != 0 {
            h.at(1000)
                .set_effect(
                    BusId::MASTER,
                    0,
                    Effect::Multiband(moved),
                    Fade::new(0.05, FadeCurve::EqualPower),
                )
                .unwrap();
        }
        if edits & 2 != 0 {
            h.at(2000)
                .set_effect(
                    BusId::MASTER,
                    6,
                    Effect::Width { width: 2.5 },
                    Fade::new(0.02, FadeCurve::Linear),
                )
                .unwrap();
        }
        let mut out = vec![0.0f32; frames * 2];
        for chunk in out.chunks_mut(block * 2) {
            m.render(chunk);
        }
        out
    };
    let whole = scene(frames, 3);
    assert!(whole.iter().any(|s| s.abs() > 1e-3));
    // Each edit takes effect after its frame, and not before; a fade starts from
    // its current value on that frame.
    let still = scene(frames, 0);
    let multiband_only = scene(frames, 1);
    let width_only = scene(frames, 2);
    // The first differing interleaved sample lies within a few frames after
    // the edit's frame.
    let onset = |a: &[f32], b: &[f32]| a.iter().zip(b).position(|(x, y)| x != y);
    let near = |found: Option<usize>, frame: usize| {
        found.is_some_and(|i| (2 * frame..2 * frame + 20).contains(&i))
    };
    assert!(
        near(onset(&multiband_only, &still), 1000),
        "{:?}",
        onset(&multiband_only, &still)
    );
    assert!(
        near(onset(&width_only, &still), 2000),
        "{:?}",
        onset(&width_only, &still)
    );
    assert!(
        near(onset(&whole, &multiband_only), 2000),
        "{:?}",
        onset(&whole, &multiband_only)
    );
    for block in [37, 256] {
        let chunked = scene(block, 3);
        let bits = |s: &[f32]| s.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&chunked), bits(&whole), "blocks of {block}");
    }
}

#[test]
fn invalid_settings_are_rejected() {
    let (_m, mut stereo) = mixer(2);
    let neutral = [Band::default(); 4];
    for effect in [
        multiband(1, [1000.0, 0.0, 0.0], neutral),
        multiband(5, [100.0, 1000.0, 5000.0], neutral),
        multiband(3, [2000.0, 200.0, 0.0], neutral),
        multiband(3, [200.0, 200.0, 0.0], neutral),
        multiband(2, [19.0, 0.0, 0.0], neutral),
        multiband(2, [30_000.0, 0.0, 0.0], neutral),
        multiband(2, [f32::NAN, 0.0, 0.0], neutral),
        multiband(
            2,
            [1000.0, 0.0, 0.0],
            [Band {
                ratio: 0.5,
                ..Band::default()
            }; 4],
        ),
        multiband(2, [1000.0, 0.0, 0.0], [gain(25.0); 4]),
        Effect::Width { width: 4.5 },
        Effect::Width { width: -0.1 },
    ] {
        let error = stereo.set_effects(BusId::MASTER, &[effect]).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{effect:?}");
    }
    // Unused crossovers and bands are ignored.
    stereo
        .set_effects(
            BusId::MASTER,
            &[multiband(
                2,
                [1000.0, -5.0, f32::NAN],
                [Band::default(), Band::default(), gain(99.0), gain(99.0)],
            )],
        )
        .unwrap();
    // Mid/side, channel and width stages need stereo; multiband takes any layout.
    let (_m, mut mono) = mixer(1);
    for effect in [
        Effect::MidSide(MidSide::Encode),
        Effect::Channels(Channels::Side),
        Effect::Width { width: 1.0 },
    ] {
        let error = mono.set_effects(BusId::MASTER, &[effect]).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{effect:?}");
    }
    mono.set_effects(BusId::MASTER, &[multiband(2, [500.0, 0.0, 0.0], neutral)])
        .unwrap();
}

#[test]
fn structural_parameter_edits_are_rejected_when_they_apply() {
    let (mut m, mut h) = mixer(2);
    h.set_effects(
        BusId::MASTER,
        &[
            multiband(2, [500.0, 0.0, 0.0], [Band::default(); 4]),
            Effect::MidSide(MidSide::Encode),
            Effect::Channels(Channels::Mid),
        ],
    )
    .unwrap();
    let mut out = vec![0.0; 256];
    m.render(&mut out);
    let changes = [
        (0, multiband(3, [500.0, 5000.0, 0.0], [Band::default(); 4])),
        (1, Effect::MidSide(MidSide::Decode)),
        (2, Effect::Channels(Channels::Side)),
    ];
    for (slot, effect) in changes {
        h.set_effect(BusId::MASTER, slot, effect, Fade::default())
            .unwrap();
        m.render(&mut out);
        let events: Vec<_> = std::iter::from_fn(|| h.poll_event()).collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, MixerEvent::EffectsRejected(..))),
            "slot {slot}: {events:?}"
        );
    }
    // The same structure with other values applies.
    h.set_effect(
        BusId::MASTER,
        0,
        multiband(2, [800.0, 0.0, 0.0], [gain(3.0); 4]),
        Fade::default(),
    )
    .unwrap();
    m.render(&mut out);
    let events: Vec<_> = std::iter::from_fn(|| h.poll_event()).collect();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, MixerEvent::EffectsRejected(..))),
        "{events:?}"
    );
}

#[test]
fn band_gains_attack_and_release_with_their_time_constants() {
    // A DC step into the low band of a 4 kHz split: 0.5 for 200 ms, then 0.05.
    let step = 48 * 200;
    let mut input = vec![0.5f32; step];
    input.extend(std::iter::repeat_n(0.05f32, step));
    let band = Band {
        threshold_db: -20.0,
        ratio: 100.0,
        attack_ms: 10.0,
        release_ms: 50.0,
        gain_db: 0.0,
    };
    let effect = multiband(
        2,
        [4000.0, 0.0, 0.0],
        [band, Band::default(), Band::default(), Band::default()],
    );
    let out = render(&[effect], &[input], 256);
    let threshold = 10f64.powf(-1.0);
    let target = (threshold / 0.5).powf(1.0 - 1.0 / 100.0);
    // Two attack time constants after the step, the gain is e^-2 of the way from
    // unity to its target.
    let attack = target + (1.0 - target) * (-2.0f64).exp();
    let got = out[48 * 20] as f64 / 0.5;
    assert!((got - attack).abs() < 0.02 * attack, "{got} vs {attack}");
    // Settled, then one release time constant after the drop below the threshold.
    let settled = out[step - 1] as f64 / 0.5;
    assert!((settled - target).abs() < 1e-3, "{settled} vs {target}");
    let release = 1.0 - (1.0 - target) * (-1.0f64).exp();
    let got = out[step + 48 * 50] as f64 / 0.05;
    assert!((got - release).abs() < 0.02 * release, "{got} vs {release}");
}

#[test]
fn a_channel_scope_limits_an_external_key_too() {
    // The program bus carries a quiet mid; the key bus a loud right channel only.
    let (mut m, mut h) = Mixer::new(MixerConfig {
        sample_rate: RATE,
        channels: 2,
        limiter: None,
        buses: vec!["program".into(), "key".into()],
        ..Default::default()
    })
    .unwrap();
    let (program, key) = (h.bus("program").unwrap(), h.bus("key").unwrap());
    let frames = RATE as usize / 2;
    let tone = sine(1000.0, 0.05, frames);
    let keyed = |sidechain_scope: Channels| {
        [
            Effect::MidSide(MidSide::Encode),
            Effect::Channels(sidechain_scope),
            Effect::Compressor(Compressor {
                threshold_db: -30.0,
                ratio: 20.0,
                attack_ms: 0.0,
                sidechain: Some(key),
                ..Default::default()
            }),
        ]
    };
    h.set_effects(program, &keyed(Channels::Mid)).unwrap();
    let play = |h: &mut MixerHandle, data: Vec<Vec<f32>>, bus| {
        let audio = Audio::new(data, RATE).unwrap();
        h.play(
            audio,
            &Play {
                bus,
                ..Play::default()
            },
        )
        .unwrap();
    };
    play(&mut h, vec![tone.clone(), tone.clone()], program);
    play(
        &mut h,
        vec![vec![0.0; frames], sine(200.0, 0.9, frames)],
        key,
    );
    let capture = |m: &mut Mixer| {
        let mut out = vec![0.0f32; frames * 2];
        let mut stem = vec![0.0f32; frames * 2];
        let mut taps = [Tap {
            bus: program,
            point: TapPoint::PreFader,
            out: &mut stem,
        }];
        m.render_with_taps(&mut out, &mut taps).unwrap();
        stem
    };
    // Scoped to the mid, the compressor hears the key's silent left channel.
    let mid = channel(&capture(&mut m), 0);
    assert!((db(amplitude(&mid, 1000.0)) - db(0.05)).abs() < 0.01);
    // Scoped to the side, it hears the loud right channel; the side is silent, so
    // the reduction shows on a second run with a side signal.
    let (mut m, mut h) = Mixer::new(MixerConfig {
        sample_rate: RATE,
        channels: 2,
        limiter: None,
        buses: vec!["program".into(), "key".into()],
        ..Default::default()
    })
    .unwrap();
    h.set_effects(program, &keyed(Channels::Side)).unwrap();
    let silent = vec![0.0; frames];
    play(
        &mut h,
        vec![tone.clone(), tone.iter().map(|s| -s).collect()],
        program,
    );
    play(&mut h, vec![silent, sine(200.0, 0.9, frames)], key);
    let side = channel(&capture(&mut m), 1);
    assert!(db(amplitude(&side, 1000.0)) < db(0.05) - 10.0);
}

#[test]
fn width_is_refused_inside_a_mid_side_section() {
    let (_m, mut h) = mixer(2);
    let inside = [
        Effect::MidSide(MidSide::Encode),
        Effect::Width { width: 0.0 },
        Effect::MidSide(MidSide::Decode),
    ];
    let error = h.set_effects(BusId::MASTER, &inside).unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidArgument);
    // Before an encode or after a decode it is accepted.
    h.set_effects(
        BusId::MASTER,
        &[
            Effect::Width { width: 2.0 },
            Effect::MidSide(MidSide::Encode),
            Effect::MidSide(MidSide::Decode),
            Effect::Width { width: 0.5 },
        ],
    )
    .unwrap();
}

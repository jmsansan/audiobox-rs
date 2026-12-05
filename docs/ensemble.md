# Ensemble

`Effect::Ensemble` (#132) is the three-phase chorus of the string machines: the
shimmer that turns a plain divide-down pad into a section. It works on any bus.

```rust
use audiobox::mixer::effects::{Effect, Ensemble, ModulationRate};

let ensemble = Effect::Ensemble(Ensemble {
    slow_rate: ModulationRate::Hertz(0.6),
    slow_depth_ms: 2.0,
    fast_rate: ModulationRate::Hertz(6.0),
    fast_depth_ms: 0.25,
    delay_ms: 8.0,
    mix: 0.6,
});
```

## Design

Each channel reads three taps from one delay line. Tap k's delay is

    delay + slow_depth · sin(slow phase + k/3) + fast_depth · sin(fast phase + k/3)

so the taps are a third of a cycle apart on both modulators, and the wet signal
is their average. A single modulated tap wobbles in pitch. Three taps a third of
a cycle apart cancel each other's first and second sidebands: for a sine at f,
with a modulation of rate r and depth D, only the carrier, at J0(2π f D), and
the sidebands at f ± 3r, 6r, … remain. With both modulators active, a
sideband at f + m·r_slow + n·r_fast survives where m + n is a multiple of three,
mixed terms such as f + r_fast − r_slow included; the tests check each
modulator alone. The pitch stays steady while the taps'
moving phases beat into a dense, animated tone. The slow sweep gives the broad
movement, and the fast one the vibrato-like shimmer.

The right channel's taps run a sixth of a cycle further on, between the left
channel's, so the two sides decorrelate into width. A mono bus uses the left
channel's taps.

| Field | Default | Range |
| --- | --- | --- |
| `slow_rate` | 0.6 Hz | 0..=20 Hz, or beats |
| `slow_depth_ms` | 2.0 | ≥ 0 |
| `fast_rate` | 6 Hz | 0..=20 Hz, or beats |
| `fast_depth_ms` | 0.25 | ≥ 0 |
| `delay_ms` | 8.0 | delay ± both depths within 1 sample..=40 ms |
| `mix` | 0.6 | 0..=1, linear dry/wet |

There is no feedback and no latency on the dry path. Reads interpolate
linearly. Every field ramps with `set_effect`. The rates keep their phase, as
for the chorus, flanger and phaser. During a nonlinear ramp, each delay is
clamped to the prepared 40 ms buffer. The buffer is allocated when the chain is
installed, and nothing is allocated while rendering.

## Tests

`tests/ensemble.rs` checks:
- **Rates and depths:** each modulator alone gives the predicted Bessel
  amplitudes. The carrier matches J0 within 0.01 and the sidebands at f ± 3r
  match J3 within 0.005, while the sidebands at f ± r and f ± 2r cancel. A
  mutation spacing the taps a quarter cycle apart fails this.
- **Tap average:** on a ramp, the three taps average exactly to the centre
  delay.
- **Channels and mix:** the channels differ, mix 0 is the dry input exactly,
  and mono matches the left channel.
- **Click bound and ramps:** the output never steps further than the input
  scaled by the fastest read-head speed. Ramps between extreme settings stay
  finite.
- **Errors and hash:** stable errors for out-of-range settings. Renders are the
  same in any block size, with a pinned hash.

`tests/mixer_alloc.rs` includes it in the no-allocation render.

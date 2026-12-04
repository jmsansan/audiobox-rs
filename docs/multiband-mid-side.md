# Multiband compression and mid/side

Two additions to bus effect chains (#135): `Effect::Multiband`, a two- to
four-band compressor, and the stereo stages `Effect::MidSide`, `Effect::Channels`
and `Effect::Width`. They use the existing effect model: install them with
`set_effects`, automate them with `set_effect`, render them offline or live with
the mixer.

## Multiband compressor

```rust
use audiobox::mixer::effects::{Band, Effect, Multiband};

let master = Effect::Multiband(Multiband {
    bands: 3,
    crossovers_hz: [150.0, 4000.0, 0.0], // the third is unused with three bands
    band: [
        Band { threshold_db: -26.0, ratio: 4.0, attack_ms: 15.0, release_ms: 150.0, gain_db: 1.0 },
        Band::default(), // neutral: ratio 1, 0 dB
        Band { threshold_db: -30.0, ratio: 3.0, attack_ms: 2.0, release_ms: 60.0, gain_db: 0.0 },
        Band::default(),
    ],
});
```

**Crossovers.** Each split is a fourth-order Linkwitz-Riley pair (24 dB/octave,
-6 dB at the crossover, minimum phase), two cascaded Butterworth state-variable
sections per side. The low part of each split becomes a band and the high part
is split again. Each lower band then passes the second-order all-pass of every
split above it (the response a Linkwitz-Riley pair sums to), so all bands share
one phase response and **sum to a flat magnitude**. With every band neutral and
the crossovers fixed, the output is the input through that all-pass cascade:
flat within 0.01 dB at every frequency (tested from 30 Hz to 16 kHz for two,
three and four bands), with its phase turning around each crossover. It is not
sample-identical to the input, which is the documented cost of minimum-phase
crossovers. While a crossover ramps, the filters are time-varying and the
guarantee does not hold: a fast sweep across decades can briefly raise the
output (a 1 kHz to 20 Hz jump right after an impulse adds about 12 dB of energy,
a 1 ms ramp about 2 dB), so move crossovers slowly or only between passages.
Filter states below -480 dB are flushed to zero, so silence never decays into
subnormal numbers. Linear-phase
crossovers, which would need look-ahead latency, are not provided.

**Bands.** Each band runs the `Compressor` law on its own signal: the detector
is the band's linked peak (the louder channel), and above `threshold_db`
`1 - 1/ratio` of the excess is removed, smoothed by exponential attack and
release time constants (63.2% after one). One gain applies to every channel of
the band, followed by `gain_db`. Ratio 1 never compresses; a band switched to
ratio 1 while reducing moves back to unity with its release time constant
(63.2% of the way after one), or at once with a release of 0.

**Ranges.** 2 to `MAX_BANDS` (4) bands. The `bands - 1` crossovers must be
strictly ascending, from `MIN_CROSSOVER_HZ` (20 Hz) to 0.45 × the sample rate;
unused crossovers and bands are ignored, even when invalid. Per band: threshold
-96..=0 dBFS, ratio 1..=100, attack and release 0..=5000 ms, gain -24..=24 dB.
Any channel layout is accepted. Invalid settings return `InvalidArgument` from
`set_effects` or `set_effect`.

**Automation.** Every crossover and band parameter ramps with `set_effect`. The
coefficients follow the ramps sample by sample, and the filter states carry
through. Crossovers that are ascending at both ends of a fade stay ascending
throughout, since every lane follows the same curve. The number of bands is
structural: a `set_effect` that changes it is refused when it applies, with
`MixerEvent::EffectsRejected`, like a change of filter shape.

## Mid/side

```rust
use audiobox::mixer::effects::{Channels, Effect, FilterSlope, MidSide, ResonantFilter, ResonantMode};

// Keep the bass in the centre: high-pass the side only.
let chain = [
    Effect::MidSide(MidSide::Encode),
    Effect::Channels(Channels::Side),
    Effect::Resonant(ResonantFilter {
        mode: ResonantMode::HighPass,
        slope: FilterSlope::Db24,
        cutoff_hz: 150.0,
        q: std::f32::consts::FRAC_1_SQRT_2,
    }),
    Effect::Channels(Channels::All),
    Effect::MidSide(MidSide::Decode),
];
```

- `MidSide::Encode` turns left/right into mid `(L + R) / 2` (first channel) and
  side `(L - R) / 2` (second channel); `MidSide::Decode` returns `M + S`,
  `M - S`. Encoding then decoding returns the input within `f32` precision
  (1e-7 on full-scale noise).
- `Channels::Mid` or `Channels::Side` limits the effects after it to one channel,
  until the next `Channels` stage or the end of the chain; `Channels::All`
  restores both. After an encode they select mid and side, otherwise left and
  right. The other channel passes unchanged, and compressor, gate and multiband
  detectors hear only the selected channel; an external sidechain key is read
  from its selected channel too. Mid/side stages and width ignore the scope. Any
  supported effect can be scoped this way.
- `Width { width }` scales the side by `width` (0..=4) and keeps the mid: 0 is
  mono, 1 unchanged, 2 doubles the side. It ramps with `set_effect`. It works on
  left/right input: a chain that places it between an encode and a decode is
  refused with `InvalidArgument` (to change the side's level there, scope a
  gain-changing effect to the side instead). The check covers one chain: a bus
  whose chain ends encoded passes mid and side to its destination, where `Width`
  would still treat them as left and right, so decode before routing to a bus
  with `Width`.

These stages need a stereo mixer (`InvalidArgument` otherwise) and keep no state.
`MidSide` and `Channels` do not ramp; a `set_effect` changing their mode is
refused when it applies. A chain can end encoded; the bus then carries mid and
side to its destination.

## Cost

Each slot can now hold up to 32 automatable lanes (a four-band compressor uses
23). Other effects evaluate the same 8 lanes per frame as before; the only
per-frame work they gain is a check of the channel scope, and the masking of
one channel when a `Channels` stage selects it. The wider slot adds memory to
each installed effect and to each queued `set_effect` command.

`examples/multiband_mid_side.rs` renders listening fixtures (`flat`,
`multiband`, `mono-bass`, `width`) and measures the render cost of a stereo
48 kHz loop in 512-frame blocks. On the development machine (Ryzen 7 1700X,
2026-12-04), as seconds of rendering per second of audio:

| Chain | Static | Ramping |
| --- | --- | --- |
| None | 0.0009 | 0.0009 |
| Multiband, 2 bands | 0.014 | 0.042 |
| Multiband, 3 bands | 0.011 | 0.050 |
| Multiband, 4 bands | 0.013 | 0.063 |
| Mid/side bass chain | 0.005 | - |

"Ramping" moves every lane at once: all crossovers and the threshold, ratio,
attack, release and gain of every band, over 4 s. A multiband compressor costs
about 1.5% of a core while its settings hold and up to about 6% while all of
them ramp (coefficients and conversions are recomputed per sample then).
Rendering allocates nothing; the state is prepared when the chain is installed.

## Tests

`tests/multiband_mid_side.rs` checks the flat neutral sum, band gains away from
the crossovers, the -6 dB crossover point and the fourth-order slope, per-band
gain reduction against the compressor design on a two-tone signal (the quiet
band untouched), mid/side round trips and encoding values, width against its
formula, side-only filtering with the mid untouched, a mid-scoped compressor
deaf to a loud side, block-size invariance with crossover, band and width
ramps (and that the ramps take effect from their frame), attack and release
time constants on a DC step, a scoped external key, width refused inside an
encoded section, validation, refused structural edits and allocation-free
rendering.

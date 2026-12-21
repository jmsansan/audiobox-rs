# Resonant bus filters

`Effect::Resonant(ResonantFilter)` (#129) adds resonant low-, high- and band-pass
filters to bus effect chains, at 12 or 24 dB/octave. The first-order `LowPass` and
`HighPass` effects are unchanged.

## Design

Each filter is built from topology-preserving (trapezoidal) state-variable
sections in Andrew Simper's form: one section for `FilterSlope::Db12`, two in
series for `Db24`. The structure keeps its two integrator states, not past outputs,
so the cutoff and `q` can change on every sample without the instability or
energy jumps of a direct-form biquad whose coefficients move.

Every response is the bilinear transform of the analogue sections, prewarped so
the cutoff lands exactly where it is set:

| Mode | One section, `w` = prewarped frequency / cutoff |
| --- | --- |
| Low-pass | `1 / (1 - w² + j·w/Q)` |
| High-pass | `w² / (1 - w² + j·w/Q)` |
| Band-pass | `(j·w/Q) / (1 - w² + j·w/Q)`, unity at the centre |

At 24 dB a low- or high-pass uses the fourth-order Butterworth pair: the first
section keeps Q 0.5412 and the second takes `q` × 1.8478. At either slope the gain
at the cutoff is therefore exactly `q`:

| `q` | Gain at the cutoff | Peak, 12 dB | Peak, 24 dB |
| --- | --- | --- | --- |
| 0.7071 | -3.01 dB | none (Butterworth) | none (Butterworth) |
| 1 | 0 dB | +1.25 dB at 0.71 × cutoff | +1.36 dB at 0.83 × cutoff |
| 2 | +6.02 dB | +6.30 dB at 0.94 × cutoff | +6.34 dB at 0.96 × cutoff |
| 8 | +18.06 dB | +18.08 dB | +18.08 dB |
| 20 | +26.02 dB | +26.02 dB | +26.02 dB |

A band-pass uses `q` for each section, so at 24 dB its skirts fall at 12 dB/octave
and it is narrower than the 12 dB one at the same `q`; both keep 0 dB at the centre.

Ranges: cutoff 10 Hz to 0.45 × the mixer rate, `q` 0.5 to 20. Validation refuses
values outside them; during a ramp the evaluated values are clamped to them, since
a nonlinear fade curve can cross a bound between valid endpoints.

## Automation, reset, bypass and tails

- Cutoff and `q` follow `MixerHandle::set_effect` ramps like every other effect
  parameter. Coefficients are recomputed on each sample where either changes
  (a tangent and a few multiplications); a static filter computes them once.
- Whenever the coefficients change, the integrator states are rebuilt from the
  integrators' last outputs, so those outputs carry on where they were. Kept as
  they are, the trapezoidal states also hold `g` times each integrator's input,
  several times the signal near Nyquist, which a jump from a high cutoff to a low
  one would release.
- The band-pass is normalized at its input: each section filters `k·x` and outputs
  its band, the same response as `k` times the band of `x`, but with states near
  the input's size at any `q`. On a settled tone at the centre, a change of `q`
  therefore neither releases stored resonance nor drops the level while a
  narrower band builds up; off the centre it can release some (see below).
- The high-pass reads `k·v1`. When its damping grows (`q` falls), the band is
  scaled by the ratio of the old damping to the new, so the resonance a high `q`
  stored is not released through the larger `k`; a falling damping needs nothing.
- These rules avoid the bursts a naive retune causes, but no state mapping is
  right at every frequency, so changes faster than the filter's own response
  still release some stored energy, as an analog filter whose capacitors keep
  their charge would. The reference below is the largest steady gain at the tone
  sampled at 201 evenly spaced points of the linearly interpolated parameter path
  (for an instant jump too), at least unity; the true maximum between samples can
  be slightly higher (1.057 against a sampled 1.046 in the 50 ms case). A settled tone through cutoff, `q`
  and combined ramps and jumps, every mode and slope, tones from 10 Hz to
  21.6 kHz, at 48 kHz with linear ramps (`ramp_grid_report`, ignored by
  default), peaks at worst at:

  | Change | Worst | Case |
  | --- | --- | --- |
  | instant | 2.37× | 24 dB high-pass 15 kHz to 10 Hz at `q` 0.5, 15 kHz tone |
  | 20 frames | 2.45× | 24 dB high-pass 980 Hz to 10 Hz at `q` 0.5, 1 kHz tone |
  | 100 frames | 2.26× | 24 dB high-pass 500 Hz to 10 Hz at `q` 0.5, 500 Hz tone |
  | 2400 frames (50 ms) | 2.09× | 24 dB high-pass 21.6 kHz at `q` 20 to 10 Hz at `q` 0.5, 500 Hz tone |

  The largest come from a high-pass sweeping down past a tone it was attenuating:
  its integrators hold that tone's low-frequency share, which the slower filter
  then releases. Sweeps over a narrower range, or slower, stay lower (a 50 ms
  sweep of a 24 dB high-pass from 100 Hz to 10 Hz under a 50 Hz tone peaks at
  1.63×). `tests/resonant_filters.rs` keeps the worst cases and the review's
  scenarios at 2.6 times the reference, and checks, through the ramp, that a
  band-pass keeps at least 90% of its level at its centre when its `q` changes.
  For clean automation, ramp over tens of milliseconds; to change a sound at
  once, crossfade two buses.
- Mode and slope are structural: they are prepared with the chain. A `set_effect`
  that changes either is refused with `MixerEvent::EffectsRejected`, and the slot
  keeps its settings.
- Parameter updates keep the section states. Installing or replacing a chain
  (`set_effects`) starts every section at rest; there is no separate bypass, so to
  bypass, install the chain without the filter, faded if the jump would be heard.
- The filter's tail continues after the bus's voices end, as for every effect, and
  freezes while the bus is paused. It adds no latency.

## Measurements

`tests/resonant_filters.rs` checks:

- steady-sine gain against the designed response above at 44.1, 48 and 96 kHz, for
  every mode and slope, at cutoffs 200 Hz, 1 kHz and 5 kHz with `q` 0.7071, 4 and
  0.5, from two octaves below to two above the cutoff: within 0.05 dB;
- Butterworth -3.01 dB at the cutoff within 0.05 dB; one octave of stop band falls
  12 or 24 dB within 0.6 dB, measured where the bilinear warp is small; band-pass
  centres at 0 dB within 0.02 dB for `q` 0.5, 2 and 12;
- resonance peaks at `q` 2, 8 and 20, at the designed peak frequency: within
  0.1 dB of the design;
- full-range sweeps (10 Hz to 0.45 × the rate, `q` from 20 to 0.5 and back) every
  2000 frames on stereo noise, at 44.1 and 96 kHz: finite, peak below 8, largest
  sample step below 4, and identical whole or in chunks of 1, 37 and 480 frames;
- a deterministic fixture hash, validation of every bound, and the refusal of mode
  and slope changes.

`tests/mixer_alloc.rs` installs a 24 dB filter at `q` 8 and sweeps it while
rendering without allocation.

## Cost

`examples/resonant_filters.rs` measures a whole stereo render at 48 kHz (one
playing voice plus the filter) in `report.csv`. On the development machine a
render costs about 0.3% of a core with a static filter and about 0.9% while the
cutoff sweeps, where coefficients are recomputed and states rebuilt each sample. Both slopes cost
about the same; the second section is a few multiplications.

## Listening fixtures

`cargo run --release --example resonant_filters --features mixer,synth` writes to
`target/resonant-filters` a synthwave loop (saw bass, unison pad, kick and hat)
through:

- `lowpass-24.wav`: a 24 dB low-pass build from 200 Hz to 12 kHz over 8 s, `q` 6;
- `lowpass-12.wav`: the same build at 12 dB, brighter at the start;
- `bandpass.wav`: a 12 dB band-pass at `q` 4 sweeping from 4 kHz down to 300 Hz
  and back (quieter, since it keeps only one band);
- `highpass-24.wav`: a 24 dB high-pass rising from 20 Hz to 2 kHz, `q` 2.

## Owner listening record

| Date | Material | Finding |
| --- | --- | --- |
| 2026-12-21 | the fixtures above | approved for release ("suenan muy bien"). |

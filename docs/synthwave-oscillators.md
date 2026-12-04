# Synthwave oscillators

Three additions to synthwave voices (#121): a continuous pulse width with its own
LFO, a second oscillator, and a sub-oscillator. They cover the patches the
genre leans on, such as a pulse pad with a moving width, a saw layered with a
square, a square an octave down for weight, or a sub under a bass, inside one
voice with one envelope and one filter. Existing scores render the same bytes.

```text
instrument pad  wave=pulse unison=3 detune=10 spread=70 pw=50 lfo-pw=400,35
instrument lead wave=saw osc2=pulse osc2-pitch=7 osc2-detune=6 osc2-level=60
instrument bass wave=saw voices=1 sub=1 sub-level=60 filter=lowpass cutoff=900
```

The typed equivalents are the `Synthwave` fields `pulse_width`,
`pulse_width_lfo`, `osc2: Option<SecondOscillator>` and
`sub: Option<SubOscillator>`.

## Pulse width

`pw` (5..=95 percent) sets the width of **every pulse oscillator of the voice**:
the first oscillator when `wave=pulse`, and the second when `osc2=pulse`. It
replaces their duty; without `pw` each keeps its own duty. `lfo-pw` takes the
usual `millihertz,depth` or `beats,numerator,denominator,depth`, with a depth of
0..=45 percentage points around the width (or around each duty when `pw` is
unset). Either needs a pulse oscillator, or the instrument is refused with
`InvalidArgument`.

The modulated width is clamped to 5..=95% (`MIN_PULSE_WIDTH`,
`MAX_PULSE_WIDTH`). Near 0% or 100% a pulse thins to a click train and then to
silence, so the clamp keeps the wave audible at any depth.

**Band-limiting.** Pulses use PolyBLEP edges, as before, with the same policy:
aliasing is strongly reduced, not removed. When the width moves, the falling
edge moves through the phase. An edge that crossed the phase while moving, or
crossed it backwards, would get a correction for the wrong speed or none,
leaving a partial or unsmoothed step (a click). A moving pulse therefore never
moves its width near the edge: the width **holds while the falling edge is
within two phase increments of the phase**. Elsewhere it moves towards its
target by at most half of both increments around the sample (the one that led
to it and the next), which cannot bring the edge into the correction zone or
across the phase. Every crossing happens at a fixed width at the phase's own
speed, so both edges are corrected with the exact increments around them,
through width and pitch jumps alike. (Fixed-duty oscillators keep their existing
single-increment edges, and their bytes.)

The cost is a small lag. The width pauses for about four samples per period and
moves at most half an increment per sample, so a fast, deep sweep on a low note
is slowed: at 48 kHz a C1 pulse needs about 55 ms to cross the full 5 to 95%
range. Above a quarter of the sample rate the hold zone covers the whole period
and the width holds. A constant width at a constant pitch gives the same
samples as the fixed duty: `pw=25` renders the bytes of `duty=25`.

The unit tests in `src/synth/wave.rs` feed the oscillator random widths every
sample with random pitch jumps, plus width steps across the whole range, sweeps
into and out of the clamp, glides and vibrato. They check that the output stays
within ±1, that no adjacent-sample change exceeds a smoothed edge's 1.5 (an
unsmoothed full-scale step is 2), and that every corrected sample lies next to
an edge of the naive pulse. That last check uses increments up to 0.02 turns
per sample, where the edges are several samples apart (an interval that crosses
both edges legitimately corrects a sample without a sign change). It starts
from the second sample: like every oscillator, the first sample treats the
phase as already moving at the current increment, so it may carry the lobe of
an edge just before the start.

## Second oscillator

`osc2=pulse|saw|triangle` adds an oscillator to **each unison layer**:

| Key | Range | Default |
| --- | --- | --- |
| `osc2-pitch` | -24..=24 semitones | -12 |
| `osc2-detune` | -100..=100 cents | 0 |
| `osc2-level` | 0..=100 percent of the first | 100 |

It takes the layer's unison detune and stereo position, follows glide, the
pitch LFO and pitch controls with the first oscillator, and is mixed with it
before the voice filter. Each layer's sum is normalized by the unison count, as
before, so the second oscillator adds level: a full-level second oscillator can
double the peak. It starts a quarter turn after the first, so an identical
layer at offset 0 thickens rather than simply doubling. Level 0 renders the
first oscillator's exact bytes.

## Sub-oscillator

`sub=1|2` adds one square (50%) oscillator per voice, one or two octaves below
the note, with `sub-level` 0..=100 percent (default 50). It is centred, takes no
unison detune or spread, is not divided by the unison count, and is added before
the filter. Pulse width does not apply to it. Level 0 renders the voice's exact
bytes without it.

## Controls

Four synth controls move these settings on held notes, like the existing
cutoff and LFO-depth controls:

| Control | Name | Range | Needs |
| --- | --- | --- | --- |
| `ControlParameter::PulseWidth` | `pulse-width` | 5..=95 | `pw` |
| `ControlParameter::PulseWidthLfoDepth` | `pulse-width-lfo-depth` | 0..=45 | `lfo-pw` |
| `ControlParameter::Osc2Level` | `osc2-level` | 0..=100 | `osc2` |
| `ControlParameter::SubLevel` | `sub-level` | 0..=100 | `sub` |

A pulse-width control moves like the LFO (held near the edge, slew-limited
elsewhere), so a stepped width glides over a few samples instead of stepping
unsmoothed.

## Cost

Per sample, a voice runs one extra oscillator per unison layer for `osc2`, and
one for `sub`. The width costs a clamp and a comparison per pulse oscillator.
Nothing is allocated per sample. `examples/synthwave_oscillators.rs` renders the
listening fixtures (`pulse-fixed`, `pulse-pwm`, `saw-square`, `octave-weight`,
`sub-bass`) and reports their cost. On the development machine (Ryzen 7 1700X,
2026-12-04), for stereo at 48 kHz, in seconds of rendering per second of audio:

| Fixture | Patch | Cost |
| --- | --- | --- |
| `pulse-fixed` | 4 voices × 3 unison pulse, filter | 0.035 |
| `pulse-pwm` | the same with `lfo-pw` | 0.043 |
| `saw-square` | mono saw + pulse `osc2`, filter | 0.015 |
| `octave-weight` | mono pulse + saw `osc2`, filter | 0.013 |
| `sub-bass` | mono saw, with and without `sub` | 0.006 |

## Tests

`tests/synthwave_oscillators.rs` checks:
- harmonic ratios against the |sin(πnw)|/n law for widths from 10 to 50%;
- that fixed widths render the bytes of the fixed duties;
- full-depth width sweeps at 8, 48 and 96 kHz on low, middle and high notes: finite, no louder than a plain pulse, and with no sample step larger than a plain pulse's band-limited edges (this test catches an unlimited slew);
- that the sweep's width never thins to silence;
- the second oscillator's frequency and level at several offsets, and the sub's octave, level and odd-only harmonics, within 3%;
- the width applied to a pulse second oscillator;
- that level 0 renders the bytes without them;
- controls that reproduce a plainer patch exactly, their base values, and their refusal when the part is missing or out of range;
- stable errors for every new key;
- a cross-platform pinned hash of a patch using everything.

# Parametric bus EQ

`Effect::Eq(EqBand)` (#70) is one parametric equalizer band in a bus effect chain:
a peaking bell (`EqShape::Peaking`) or a low or high shelf (`LowShelf`,
`HighShelf`). A multi-band EQ is several bands in one chain, so a bus holds at most
`MAX_EFFECTS` (16) of them, and they can sit anywhere among the other effects.

## Design

The responses are the audio-EQ-cookbook (Robert Bristow-Johnson) ones that
`Audio::filter` already applies offline with `FilterType::Peaking`, `Lowshelf` and
`Highshelf`, with the same meaning of frequency, `q` and gain:

- a bell has `gain_db` at `frequency_hz` and returns to 0 dB on both sides; `q` sets
  its bandwidth, and boosts and cuts of the same size and `q` mirror each other;
- a shelf has `gain_db` beyond `frequency_hz` (below it for a low shelf, above for a
  high shelf), half of it in dB at `frequency_hz`, and 0 dB on the other side; `q`
  sets the steepness of the transition, 0.7071 being the steepest without overshoot
  and 1 the highest accepted.

Instead of the cookbook's direct-form biquad, each band runs one
topology-preserving state-variable section (Andrew Simper's form) and mixes its
input, band and low outputs. The transfer function is the same, but the structure
keeps integrator states rather than past outputs, so frequency, `q` and gain can
move every sample and the filter stays stable. Two rules keep those moves from
bursting:

- Whenever the coefficients change, the integrator states are rebuilt from the
  integrators' last outputs, so those outputs carry on where they were. Kept as
  they are, the trapezoidal states also hold `g` times each integrator's input,
  several times the signal near Nyquist, and a jump from a high to a low
  frequency would release it.
- When the damping grows (`q` falls, or a bell's gain falls), the energy a high
  `q` stored at resonance would leave through the larger damping as a burst, about
  150 times the input for a fast ramp from 18 to 0.1 on a +24 dB bell. The band
  output (and for a bell the low one too, which resonates with it) is scaled by
  the ratio of the old damping to the new, shedding that energy; a falling damping
  needs nothing. A shelf's low output carries its plateau and is left alone.

A shelf's poles move with its gain, to the frequency divided (low shelf) or
multiplied (high shelf) by the square root of the half-gain amplitude, so a gain
ramp sweeps a resonance past what it has stored. That is why a shelf's `q` stops
at 1: at 2 such a ramp already reaches 1.9 times the band's largest gain. A bell's
poles keep their frequency, but their sharpness follows the gain: the section's
`q` is the bell's `q` times the half-gain amplitude `10^(gain_db/40)`.

These rules prevent bursts, not every transient. No state mapping is right at
every frequency, so changes faster than the band's own response time still
behave like an analog EQ whose capacitors keep their charge. For a bell that time
is about `q · 10^(gain_db/40) / (π·f)`: at 50 Hz and `q` 18, 456 ms at +24 dB and
29 ms at -24 dB. A sweep or gain jump can briefly overshoot the reference by up
to about 2.2 times (see Measurements). A bell whose `q` rises
builds its narrower resonance over that time, so its boost or cut takes hold
gradually: a 100-frame ramp of a 50 Hz bell from `q` 0.1 to 18 leaves a boost at
about 10% of its new level, or a cut leaking about 13 times its new level, for the
first cycle after the ramp. For clean automation, ramp over tens of milliseconds.

The bilinear prewarp and the dB-to-amplitude conversion use constant-coefficient
series local to the filters, accurate to 1e-13 and 1e-14, which keeps per-sample
ramps cheap and every result deterministic.

Ranges: frequency 10 Hz to 0.45 × the mixer rate, `q` 0.1 to 18 for a bell and
0.1 to 1 for a shelf, gain -24 to +24 dB. Validation refuses values outside them; during a ramp the evaluated values
are clamped to them, since a nonlinear fade curve can cross a bound between valid
endpoints. A band at 0 dB passes its input unchanged, bit for bit.

## Automation, reset and bypass

- Frequency, `q` and gain follow `MixerHandle::set_effect` ramps like every other
  effect parameter. Coefficients are recomputed on each sample where any of them
  changes; a static band computes them once.
- The shape is structural, prepared with the chain. A `set_effect` that changes it
  is refused with `MixerEvent::EffectsRejected`, and the slot keeps its settings.
- Parameter updates keep the band's state. Installing or replacing a chain
  (`set_effects`) starts every band at rest. To bypass a band without a structural
  edit, ramp its gain to 0 dB, which is then exactly transparent.
- A band adds no latency. Its short tail continues after the bus's voices end and
  freezes while the bus is paused, as for every effect.

## Measurements

`tests/parametric_eq.rs` checks:

- steady-sine gain against the cookbook magnitude at 44.1, 48 and 96 kHz, for every
  shape, at 100 Hz, 1 kHz, 2.5 kHz and 6 kHz with `q` from 0.3 to 18 and gains from
  -24 to +24 dB, from two octaves below to two above: within 0.05 dB;
- bell centres at their gain within 0.02 dB for `q` 0.5, 2 and 10; shelves at half
  their gain at the corner within 0.02 dB, at their full gain within 0.1 dB well
  into the plateau (30 Hz for a 500 Hz low shelf, 20 kHz for a 4 kHz high shelf)
  and at 0 dB on the other side within 0.05 dB (10 kHz and 100 Hz);
- static bands against `Audio::filter` on noise at 44.1 and 48 kHz, at 250 Hz
  (`q` 0.7071, +6 dB), 3 kHz (`q` 5 for a bell, 1 for a shelf, -15 dB) and 12 kHz (`q` 0.4, +18 dB): every
  sample within 1e-5. The two are different computations of the same response, so
  extreme settings differ more: the review measured about 4.5e-5 on a 0.1 sine
  through a +24 dB bell at `q` 18 and 10 Hz at 192 kHz;
- a settled tone through gain, `q` and combined frequency ramps and jumps, among
  them the review's scenarios, against a reference: the larger of the steady gain
  at the tone sampled at 201 evenly spaced points of the linearly interpolated
  parameter path (for an instant jump too) and the plateau or peak of the larger gain
  setting. `ramp_grid_report` (ignored by default) runs about 4,000 such cases,
  every shape with tones from 9.5 Hz to 21 kHz, at 48 kHz with linear ramps.
  The worst, all for a `q` 1 high shelf sweeping from 4 kHz at 0 dB to 10 Hz at
  +24 dB, are 2.18 times the reference for an instant jump (4 kHz tone), 1.88
  over 20 frames and 1.85 over 100 (1 kHz tone), and 1.69 over 2400 frames,
  50 ms (300 Hz tone); the review's bass case, 200 Hz to 10 Hz under an 80 Hz
  tone over 50 ms, peaks at 1.55. The tests keep these cases at 2.25 times the
  reference;
- fast (100-frame) and slow (3000-frame) ramps of frequency, `q` and gain between
  their bounds on two bands, with every fade curve, at 44.1 and 96 kHz: finite,
  below the input peak times both bands' largest gains (twice, for overshoot), and
  identical whole or in chunks of 1, 37 and 480 frames;
- 0 dB transparency, a deterministic fixture hash, validation of every bound, and
  the refusal of shape and effect-type changes.

`tests/mixer_alloc.rs` installs a band and ramps it while rendering without
allocation.

## Cost

`examples/parametric_eq.rs` measures a stereo render at 48 kHz (one playing voice
and 0, 1, 4, 8 or 16 bands) and writes `report.csv`. On the development machine
each band costs about 0.2% of a core when static and about 0.75% while it ramps,
where the coefficients are recomputed and the states rebuilt each sample; 16 bands
ramping together cost
about 12%. Ramps are short in practice, so the static figure is the usual one.

## Listening fixtures

`cargo run --release --example parametric_eq --features mixer,synth` writes to
`target/parametric-eq` a synthwave loop:

- `flat.wav`: without EQ;
- `shaped.wav`: a gentle four-band mix EQ (low shelf +4 dB at 90 Hz, bell -5 dB at
  350 Hz, bell +3 dB at 3 kHz, high shelf +3 dB at 9 kHz);
- `telephone.wav`: the same bands ramping over 6 s to a narrow "telephone" band
  (shelves at -24 dB, bells boosting 1.2 and 2.2 kHz) and back, to hear the ramps.

## Owner listening record

| Date | Material | Finding |
| --- | --- | --- |
| 2026-12-21 | the fixtures above | approved for release ("suenan muy bien"). |

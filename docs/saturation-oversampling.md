# Oversampled saturation (#71)

`mixer::effects::Saturation` applies the cubic curve `v - v³/3` (±2/3 beyond ±1).
Driven hard, it creates harmonics far above Nyquist; at the bus rate they fold back
as inharmonic tones, most audible on high notes. `oversample: 2` or `4` runs the
curve at that multiple of the rate instead. The default, 1, is unchanged.

## Method

- **Filters.** One low-pass, used both to interpolate (after zero-stuffing, by
  polyphase branches) and to decimate: `factor × 40 + 1` taps, a windowed sinc cut
  at the bus Nyquist, Blackman–Harris window, normalized to unity gain at DC. It is
  linear-phase, so the round trip delays by exactly 40 frames at either factor:
  0.91 ms at 44.1 kHz, 0.83 ms at 48 kHz, 0.42 ms at 96 kHz.
- **Alignment.** The dry path is delayed by the same 40 frames, so every `mix` is
  phase-aligned and the effect's latency does not depend on it.
  `Saturation::latency_frames` and `SATURATION_OVERSAMPLE_LATENCY` report it, for
  aligning other buses or offline exports. Without oversampling the latency is zero.
- **Preparation.** Coefficients and buffers are built when the chain is installed;
  processing allocates nothing. Drive, output and mix ramp as before. The factor is
  structural: an update that changes it is refused (`EffectsRejected`), as a larger
  delay capacity is.
- **Determinism.** Coefficients use the crate's own `sin`/`cos` series; processing
  is sequential arithmetic, so the output is the same on every host and does not
  depend on block size (pinned in `tests/saturation_oversampling.rs`).

## Alias reduction

A sine at amplitude 0.5 through 18 dB of drive (deep into the hard region), 48 kHz,
one second after 0.1 s of settling. With an integer frequency every harmonic falls
on a DFT bin; the alias share is the power that is neither DC nor an in-band
harmonic, relative to the total.

| Input | 1× | 2× | 4× |
| --- | --- | --- | --- |
| 2,999 Hz | −22.8 dB | −48.9 dB | −64.3 dB |
| 7,001 Hz | −14.0 dB | −27.5 dB | −49.7 dB |
| 11,003 Hz | −8.9 dB | −18.3 dB | −50.2 dB |

At 2× the harmonics between 1.5× and 2.5× the bus rate still fold into the band, so
the gain is modest for bright, hard-driven high notes; 4× removes most of it. Gentle
drive produces fewer high harmonics and benefits more from 2×. The result is not
alias-free: harmonics beyond the oversampled Nyquist still fold, attenuated by the
decimation filter, and the filter's transition band (0.4–0.6 of the bus rate)
passes some folding near the top of the band.

**Transfer.** Small signals follow the curve within 2·10⁻⁴ after the latency; the
filters ring slightly before it at an abrupt onset (below 10⁻³ for a 200 Hz sine).
Extreme input stays finite; fully wet at `output_db: 0` it stays below 1.5 in
magnitude at any drive (output gain and the dry path scale that), and output is
silent again within 82 frames after the input ends.

## Cost

Seconds of computing per second of mono audio, release build, one desktop core, the
whole mixer included (`cargo run --release --example saturation_oversampling
--features mixer,synth`):

| Material | Rate | 1× | 2× | 4× |
| --- | --- | --- | --- | --- |
| sine sweep | 44.1 kHz | 0.009 | 0.015 | 0.020 |
| sine sweep | 48 kHz | 0.011 | 0.015 | 0.021 |
| sine sweep | 96 kHz | 0.019 | 0.030 | 0.043 |
| plucked guitar | 48 kHz | 0.009 | 0.017 | 0.022 |

So 4× adds about 1% of a core per channel at 48 kHz.

## Listening fixtures

The example writes `sweep-{1,2,4}x.wav` (100 Hz to 12 kHz over 6 s) and
`guitar-{1,2,4}x.wav` (the plucked-string phrase of the guitar study) at 48 kHz to
`target/saturation-oversampling`, each rendered through the delayed end and the
filters' tail (the 2× and 4× files start 40 frames later than the 1× ones). On the 1× sweep the folded tones fall while the
sweep rises; at 4× they are gone.

## Owner listening record

| Date | Material | Finding |
| --- | --- | --- |
| 2026-12-04 | the fixtures above | approved for release ("suena todo bien"). |

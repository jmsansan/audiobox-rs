# Bus gate and expander

`Effect::Gate(Gate)` (#123) is a noise gate and downward expander for a bus chain
slot. It is keyed from its own input, or, like the compressor, from another named
bus's output: the gated-reverb snare, a pad chopped by a hi-hat pattern, a tail cut
on the beat.

## Design

- **Detector.** The linked peak of the key (the louder channel) drives one
  detector shared by every channel. It rises at once and falls with a 10 ms time
  constant (`GATE_DETECTOR_FALL_MS`), so a gate opens on a transient's first sample.
  Between peaks it falls about 4.3 dB over a 100 Hz half-cycle and 11 dB at 40 Hz.
  The default hysteresis (6 dB) and hold (20 ms) ride over such gaps; with both at
  zero, a key near the threshold can close the gate between its peaks, and keys
  below 100 Hz need more of either.
  The detector does not fall under -200 dBFS, so a silent key reads as that level:
  a closed expander settles at `(ratio - 1) · (-200 - closing level)` dB, never
  below `range_db`. The closing level is at least -120 dBFS, so any ratio of 2 or
  more reaches a -80 dB floor at every setting; a ratio near 1 barely expands, as
  its curve says.
- **Gate.** The gate opens when the detector rises above `threshold_db`, and stays
  open while it is at or above `threshold_db - hysteresis_db`. Once it falls under
  that closing level, the gate holds open for `hold_ms`, then closes. Hysteresis
  keeps a signal hovering near the threshold from chattering.
- **Expander.** While closed, the target gain is that of a downward expander below
  the closing level: `ratio - 1` dB of reduction for each dB the detector is under
  it, never below `range_db`. `ratio` 100 behaves as a hard gate, a lower ratio
  as a gentle expander that keeps some room, and `ratio` 1 leaves the signal
  unchanged. Under the knee where the slope meets the floor, the gain is the floor
  without computing a logarithm.
- **Ballistics.** The applied gain moves towards its target with exponential time
  constants (63.2% of the way after one): `attack_ms` while it rises, `release_ms`
  while it falls. Zero is instantaneous, and an instantaneous jump is an
  intentional click. The first frame of a newly installed gate starts at its
  target, so a silent key starts closed without a fade.

Ranges: threshold -96 to 0 dBFS, hysteresis 0 to 24 dB, range -96 to 0 dB, ratio 1
to 100, attack 0 to 500 ms, hold and release 0 to 5000 ms. Validation refuses
non-finite values and values outside them; during a ramp the evaluated values are
clamped to them. Defaults: -40 dBFS, 6 dB, -80 dB, 100, 0.5 ms, 20 ms, 60 ms.

## Keying, automation and tails

- `sidechain: None` detects the gate's own input in the chain; `Some(bus)` detects
  that bus's output after its effects, gain and pause fade, as for the compressor.
  A key bus routed with `BusRouting { output: None, .. }` and no sends is heard only
  by the detector, not in the mix; a send from it would still be audible.
- Every numeric setting follows `MixerHandle::set_effect` ramps. Levels derived
  from the settings are cached and recomputed only on the samples where a setting
  changes.
- A `set_effect` may change the sidechain bus, as for the compressor: the key
  switches when the update starts, while the numeric settings ramp. Updates keep
  the detector, hold and gain state; installing or replacing a chain
  (`set_effects`) starts the gate fresh.
- The gate adds no latency. Its gain applies to the bus's tail like any other
  effect, and freezes while the bus is paused.

## Measurements

`tests/gate.rs` checks:

- the timing: open on the first frame above the threshold; closing on the frame
  computed from the detector's 10 ms fall to the closing level plus the hold; at
  exactly the floor once the detector passes the expander's knee;
- the attack and release as exponential time constants within 1e-6, including
  the release on a sustained key where the expander slope and then the floor
  drive the target;
- the expander curve against the design within 0.01 dB, at ratios 1.5, 2 and 4
  and levels from 2 to 50 dB under the threshold, and `ratio` 1 as exactly
  transparent;
- a reverb tail keyed by a separate bus: open while the key plays, closing within
  40 frames of the designed close (the gain starts just under unity, so the first
  differing `f32` comes a few frames late), and reducing the tail by more than
  80 dB; identical rendered whole or in chunks of 1, 37 and 480 frames;
- every parameter jumping between its bounds every 250 frames with 1-frame fades:
  finite, never louder than the input, each gain step within the 1 ms
  time constant's limit, and identical in chunks;
- all seven controls ramping together, over 2000 frames with linear fades and
  then 4000 with exponential ones, against a frame-by-frame model of the design
  within 1e-6 over 40,000 frames; each control's fade changes the output, since
  jumping any one of them to its endpoints instead moves the model by more than
  1e-3; an equal-power threshold ramp to -96 dB opening on the
  computed frame, and a retarget during that fade preventing it;
- a key bus with no output opening the gate unheard, and, once the key has been
  silent, a ratio-2 expander at its -80 dB floor and a ratio-1.001 one at its
  curve's gain for -200 dBFS;
- a deterministic fixture hash and the validation of every bound.

`tests/mixer_alloc.rs` installs a keyed gate and ramps its threshold while
rendering without allocation.

## Cost

`examples/gate.rs` measures a stereo render at 48 kHz (one pad voice and 0, 1, 4
or 8 gates) and writes `report.csv`. On the development machine each gate costs
about 0.3% of a core when static and about 1% while its threshold ramps, when
the cached levels are recomputed every sample.

## Listening fixtures

`cargo run --release --example gate --features mixer,synth` writes to `target/gate`:

- `snare-open.wav`: a drum loop whose snare sends post-fader to a 2.5 s reverb;
- `snare-gated.wav`: the same, the reverb gated by the dry snare (180 ms hold,
  25 ms release): the 1980s gated-reverb snare;
- `pad-open.wav`: a five-voice unison saw pad;
- `pad-keyed.wav`: the pad gated (range -30 dB) by a sixteenth-note hi-hat
  pattern on a bus with no output, chopping it in rhythm.

The fixtures are scaled by 2.5 (about +8 dB) for comfortable listening.

## Owner listening record

| Date | Material | Finding |
| --- | --- | --- |
| 2026-12-21 | the fixtures above | approved for release ("suenan muy bien"). |

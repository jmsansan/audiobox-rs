# Hard sync and the ladder filter

Two additions to synthwave voices (#127). Hard sync, with pitch modulation for
the second oscillator, gives the sweeping sync lead. The ladder filter is a
four-pole low-pass with saturating feedback, for squelchy basses and screaming
resonance. Both are opt-in. Existing scores render the same bytes.

```text
instrument lead wave=saw osc2=saw osc2-pitch=0 osc2-sync=on osc2-env=2400 osc2-adsr=0,450,0,200
instrument pad  wave=pulse osc2=pulse osc2-pitch=7 osc2-sync=on lfo-osc2=300,900
instrument bass wave=saw filter=ladder cutoff=180 resonance=600 drive=50 filter-env=3600 filter-adsr=0,180,0,80
```

## Hard sync

`osc2-sync=on|off` makes the first oscillator of each unison layer restart its
second oscillator's cycle at every one of its own. The voice then repeats at
the note's pitch whatever the second oscillator's pitch. That pitch shapes the
timbre instead, as a formant-like peak that moves when the pitch moves.

The second oscillator's pitch can move on its own:

| Key | Range | Meaning |
| --- | --- | --- |
| `osc2-env` | -4800..=4800 cents | peak offset of its pitch envelope (0: off) |
| `osc2-adsr` | `attack,decay,sustain,release` | that envelope, in the units and bounds of `adsr` |
| `lfo-osc2` | `millihertz,depth` or `beats,num,den,depth` | an LFO on its pitch alone, depth 0..=2400 cents |

These work without sync too, as a pitch envelope or vibrato on the second
oscillator alone. A synced pulse takes the voice's set width (`pw`, or its
control) but not the width LFO. A width change takes effect at the next reset,
the start of a cycle, so it never moves an edge across the phase (which would
step the wave without a correction).

The typed equivalents are the `SecondOscillator` fields `sync`, `envelope`,
`envelope_cents` and `lfo`.

**Band-limiting.** A sync reset is a jump at a point inside the sample interval.
The first oscillator reports where its phase wrapped (`after`, the fraction of
the interval after the wrap). A synced oscillator does not reuse the
free-running oscillator's edge corrections, which assume the phase runs on.
Instead it walks the interval's own trajectory. Every position (the edges, the
reset point, the restarted phase) is a 32.32 fixed-point phase, so which side of
an edge a reset falls on is decided exactly and the same way for the lobes and
the next sample:
- **Before the reset:** the slave's own edges (a saw's wrap, a pulse's two
  edges) and corners (a triangle's) are found on its free path up to the
  reset. An edge exactly at the reset is left to the reset.
- **At the reset:** the jump in value back to the cycle's start and, for a
  triangle, the change of slope. The value before is taken as the limit from
  below, so an edge the reset coincides with is counted once, and an edge the
  reset pre-empts (a pulse reset just as it would fall) not at all. When the
  phase has not moved before the reset (a reset at the sample itself, or a
  stopped slave), the value before is the sample's own. With naive aliasing, a
  reset at the sample itself sounds the restarted cycle at once.
- **After the reset:** the edges of the restarted phase within the rest of the
  interval.

Each step gets PolyBLEP lobes and each corner PolyBLAMP lobes, the first on
this sample and the second carried to the next. Both lobes use the interval's
own increment, so a pitch change between samples cannot leave half a
correction. A stopped slave (zero increment) has no edges of its own. A reset
then jumps it from its current value (a pulse sitting on its falling edge is
low) to the cycle's start, with a corrected step.

Between the note's harmonics only aliasing remains. The unit test in
`src/synth/wave.rs` measures that floor against naive resets. It is about 600
times lower on a synced saw or square, as for a plain PolyBLEP saw, and about
700 times lower on a triangle; the test requires 100. Other tests cover a slave
at the master's own frequency (the same samples as without sync), a pulse reset
exactly as it would fall (it stays high), a stopped slave, and random pitch and
width every sample. As elsewhere, aliasing is strongly reduced, not removed.

## Ladder filter

`filter=ladder` is a 24 dB/octave low-pass. It uses four trapezoidal one-pole
stages with zero-delay feedback, the loop solved and then saturated (Zavalishin,
*The Art of VA Filter Design*, ch. 5). It takes the usual `cutoff`, `keytrack`,
`filter-env` and `filter-adsr`, the cutoff LFO and the cutoff control:
- **Cutoff.** For small signals, the gain at the cutoff is -12 dB without
  resonance (each stage gives -3 dB). Above it, the slope approaches 24 dB per octave, against 12 for
  `lowpass`.
- **Resonance.** `resonance` keeps its Q range, 50..=1000 for Q 0.5..=10. Q maps
  linearly to a loop feedback of 0..=4.4. The loop self-oscillates above 4
  (from Q ≈ 9.1) and rings as a sine at the cutoff. The saturation bounds that
  tone instead of letting it grow.
- **Passband.** The input is raised by 1 + feedback, so the bass keeps unity
  small-signal gain as the resonance rises. An uncompensated ladder thins out instead. For
  small signals and feedback k below 4, the gain at the cutoff is
  (1 + k) / (4 - k). Louder signals saturate, which lowers both the bass and
  the peak.
- **Drive.** `drive` (0..=100, ladder only) adds 0 to 24 dB of input gain before
  the loop's saturation, and the output is scaled back by the same gain. Quiet
  input passes as without drive; loud input is compressed and gains harmonics.
  More drive is therefore denser, not louder. A nonzero `drive` on another
  filter mode is refused with `InvalidArgument`.

The ResonanceQ control applies to the ladder through the same mapping. The
saturation is `2·tanh(x/2)` using the crate's deterministic `exp`, so renders
stay byte-identical across hosts.

## Controls

| Control | Name | Range | Needs |
| --- | --- | --- | --- |
| `ControlParameter::Osc2PitchCents` | `osc2-pitch-cents` | -4800..=4800 | `osc2` |
| `ControlParameter::Osc2LfoDepth` | `osc2-lfo-depth` | 0..=2400 | `lfo-osc2` |

The pitch control adds to the envelope and LFO. Its base value is 0.

## Cost

Sync costs a branch and a few multiplies per reset. A pitch-modulated second
oscillator recomputes its ratio each sample. The ladder costs four one-pole
stages and one `exp` per channel and sample, about twice the two-pole filter.
Nothing is allocated per sample.

`examples/sync_ladder.rs` renders the listening fixtures and reports their cost.
On the development machine (Ryzen 7 1700X, 2026-12-04), for stereo at 48 kHz, in
seconds of rendering per second of audio:

| Fixture | Patch | Cost |
| --- | --- | --- |
| `sync-sweep` | mono synced saw, pitch envelope | 0.011 |
| `sync-lfo` | 4 voices × 2 unison synced pulse, LFO | 0.068 |
| `ladder-bass` | mono 2-unison saw, ladder with drive | 0.027 |
| `lowpass-bass` | the same through `lowpass` | 0.012 |
| `ladder-scream` | mono saw, self-oscillating ladder | 0.024 |

`ladder-bass` peaks lower than `lowpass-bass` (0.12 against 0.46). The
two-pole filter's resonant peak passes in full, while the ladder's saturation
holds its peak down.

## Tests

`tests/sync_ladder.rs` checks:
- **Sync:** the second oscillator's own pitch vanishes and the note's harmonics
  rise, for saw, pulse and triangle.
- **Pitch modulation:** the envelope at full sustain sounds as the fixed
  interval; a decay returns it; negative offsets go down; the LFO spreads the
  pitch.
- **Controls:** they reproduce a plainer patch's bytes, have their base values,
  and are refused when the part is missing or a value is out of range.
- **Ladder:** -12 dB at the cutoff, far below `lowpass` three octaves up, a
  resonant peak that keeps the bass, and drive compressing.
- **Extremes:** sweeps at 8, 48 and 96 kHz stay finite and bounded.
- **Errors and hash:** stable errors for every new key, and a pinned
  cross-platform hash.

The unit tests check:
- the ladder's warped response within 0.2 dB, its resonant gain, and its
  bounded self-oscillation at the cutoff;
- that the synced period and phase follow the master;
- the reset aliasing floor for saw, square and triangle, single corrections at
  coincident or pre-empted edges, a stopped slave, and random pitch and width.

# Morphing wavetables

A morph table (#133) replaces the first oscillator of a synthwave voice, in
every unison layer, with a set of single-cycle frames. A position scans through
them over the note, moved by an envelope, an LFO or a control, so the timbre
evolves instead of holding still. It is opt-in: scores without `table=` render
the same bytes.

```text
instrument sweep table=basic table-pos=0 table-env=100 table-adsr=0,2500,0,500
instrument pad   table=pulse unison=3 detune=10 table-pos=20 lfo-table=250,60
instrument lead  table=80A6C8E4F8FEF8E4C8A6805A381C0802081C385A/FFFFFFFFFFFFFFFFFFFF00000000000000000000 lfo-table=beats,1,2,100
```

## Keys

| Key | Range | Meaning |
| --- | --- | --- |
| `table` | `basic`, `pulse` or hex frames | the frames; required by the keys below |
| `table-pos` | 0..=100 | base position, from the first frame (0) to the last (100); default 0 |
| `table-env` | -100..=100 points | peak offset of the position envelope (0: off) |
| `table-adsr` | `attack,decay,sustain,release` | that envelope, in the units and bounds of `adsr` |
| `lfo-table` | `millihertz,depth` or `beats,num,den,depth` | position LFO, depth 0..=100 points |

The position is the base, plus the envelope times its amount, plus the LFO,
held within 0..=100. Between two frames, both sound, crossfaded linearly.

The frame sets:
- **`basic`:** four frames, sine, triangle, saw and square, at positions 0, 33⅓,
  66⅔ and 100. All are in sine phase: each rises from zero at the start of the
  cycle (the saw jumps up there and then falls), so neighbouring frames
  reinforce as they crossfade instead of cancelling.
- **`pulse`:** sixteen frames of a pulse narrowing from 50% to 5% width: from
  hollow, odd harmonics only, to thin and buzzy.
- **Custom:** 1..=64 frames separated by `/`, each two hex digits per sample
  (unsigned 8-bit: `80` is zero, `00` is -1 and `FF` almost +1). Every frame has
  the same even length, 4..=256 samples. A frame of N samples holds N/2
  harmonics; its DC offset is removed.

A table needs synthwave and the instrument's default waveform (it replaces
`wave`). It cannot combine with a chip source. The second oscillator, the
sub-oscillator, the filter and every synthwave LFO work as before. The table is
a hard-sync master: `osc2-sync=on` restarts the second oscillator at each cycle
of the table. `pw` and `lfo-pw` then need a pulse second oscillator, since the
table has no width; `lfo-pw` needs it unsynced, as a synced pulse takes only
the set width. A duty sweep is refused.

The typed equivalent is `Instrument::morph`, a `MorphTable` with `frames`
(`TableFrames`), `position`, `envelope`, `envelope_amount` and `lfo`.

## Controls

| Control | Name | Range | Needs |
| --- | --- | --- | --- |
| `ControlParameter::TablePosition` | `table-position` | 0..=100 | `table` |
| `ControlParameter::TableLfoDepth` | `table-lfo-depth` | 0..=100 | `lfo-table` |

The position control replaces the base position; the envelope and LFO still add
to it. Its base value is `table-pos`.

## Band-limiting

Preparation turns every frame into its harmonic spectrum, analytically for the
built-in sets (256 harmonics) and by a DFT for custom frames. It then builds
one table per frame and "mip level": level k holds the first 2^k harmonics, at
16 samples per period of the highest and at least 256 samples. The tables are
synthesized with an inverse FFT, in 32-bit samples.

A note at `hz` reads the levels whose harmonics stay below Nyquist. Where
2^k ≤ (rate / 2) / hz < 2^(k+1), it crossfades level k-1 into level k as the
pitch falls through that octave. So no harmonic above Nyquist is ever read, and
a glide or vibrato changes the brightness smoothly instead of switching it.
Within a table, phase and frames are interpolated linearly. For a steady
position and pitch, the interpolation's images are the only aliasing left. With
at least 16 samples per period of the top harmonic, the first image of a
full-scale top harmonic is about -47 dB; real spectra fall with frequency, so
in practice it is far lower. The tests require under 1e-5 (-50 dB) of a narrow
pulse's energy away from its harmonics, from A4 to A7 at 8, 48 and 96 kHz. A
moving position or pitch adds modulation sidebands, which can fold like any
modulated oscillator's; slow sweeps keep them small. The price of the octave
tables is that the top octave below Nyquist is partly empty: a note keeps
between half and all of the harmonics that would fit.

The built-in sets are prepared once per process and shared. A custom table is
prepared with its instrument, in about a millisecond on the development
machine. Every sample is computed with basic IEEE arithmetic and the crate's
deterministic `sin`/`cos`, so renders are byte-identical across hosts.

## Cost

Per sample and unison layer, a table read costs four table lookups and three
interpolations, two levels of two frames each. Nothing is allocated while
rendering.

`examples/wavetable_morph.rs` renders the listening fixtures and reports their
cost (`prepare_ms` times a short render that includes preparing the table).
On the development machine (Ryzen 7 1700X, 2026-12-05), for stereo at
48 kHz, in seconds of rendering per second of audio:

| Fixture | Patch | Cost |
| --- | --- | --- |
| `basic-sweep` | mono, envelope from square to sine | 0.011 |
| `pulse-pad` | 4 voices × 3 unison, pulse set, LFO | 0.085 |
| `morph-bass` | mono 2-unison, fast envelope, ladder | 0.034 |
| `custom-lead` | mono, four hand-drawn frames, beat LFO | 0.014 |
| `high-glide` | narrow pulse gliding to the top octave | 0.012 |

## Tests

`tests/wavetable_morph.rs` checks:
- **Frames:** each built-in frame's harmonic ratios at its position; custom
  frames and their crossfade.
- **Sweeps:** the envelope moves the timbre from the square to the sine; no
  sweep or fast LFO steps further between samples than the static square; a
  negative amount sweeps down; the envelope releases with the note and a legato
  note does not restart it.
- **Aliasing:** a 5% pulse from A4 to A7 at 8, 48 and 96 kHz has under 1e-5 of
  its energy away from the note's harmonics (a mutation reading the top level
  at every pitch fails this at 0.23).
- **Sync:** a table masters a synced second oscillator.
- **Controls:** they reproduce a plainer patch's bytes, have their base values,
  and are refused without the table or its LFO, or out of range.
- **Extremes, errors and hash:** sweeps at 8, 48 and 96 kHz stay finite and
  bounded; every new key has a stable error; a full patch has a pinned hash.

The unit tests in `src/synth/morph.rs` check the designed spectra, that high
notes drop exactly the harmonics above Nyquist, a custom frame's sign, DC
removal and Nyquist scaling, the continuity of level and
frame crossfades, and refused tables.

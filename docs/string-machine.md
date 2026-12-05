# String machine

A string machine (#132) replaces the first oscillator of a synthwave voice, in
every unison layer. It gives the soft, shimmering pad of the 1970s and 1980s
string ensembles: divide-down registers through a simple low-pass, a slow
envelope and a three-phase ensemble. Scores without `strings=` render the same
bytes.

```text
instrument pad   strings=0,100,60 ensemble=70 voices=8 filter=lowpass cutoff=4500 adsr=250,0,100,700
instrument cello strings=100,70,0 ensemble=60 voices=4 filter=lowpass cutoff=1800 adsr=600,0,100,1200
instrument high  strings=0,50,100 ensemble=100 unison=2 detune=5 spread=60 adsr=150,0,100,600
```

## Keys

| Key | Range | Meaning |
| --- | --- | --- |
| `strings` | `cello,viola,violin`, each 0..=100 | register levels: 16, 8 and 4 feet, at least one above 0 |
| `ensemble` | 0..=100 | the ensemble's wet mix; needs `strings`; default 70 |

The registers are band-limited saws an octave apart: `cello` an octave below the
note, `viola` at it and `violin` an octave above. As in a divide-down organ, they
come from one phase. The 4-foot register runs at twice the 8-foot phase, and
the 16-foot one at half of it, flipping its half cycle at each 8-foot wrap. So
the registers stay phase-locked and their shared harmonics add up the same way
on every note. Levels mix in proportion, scaled down to a total of one when
they sum higher. A register at or above Nyquist is silent rather than folding,
and a note whose own 8-foot pitch reaches Nyquist is silent altogether.

The rest of the voice works as usual. The filter (`filter=lowpass` and a
`cutoff`) is the string machine's tone control. `adsr` gives its slow swell and
release. `voices`, `unison`, the second oscillator, the LFOs and the controls
all apply. A string machine needs synthwave and the default waveform. It
excludes `table=` and chip sources. `pw` and `lfo-pw` need a pulse second
oscillator, as with a morph table.

The typed equivalent is `Instrument::strings`, a `StringMachine` with `cello`,
`viola`, `violin` and `ensemble`. `Instrument::strings(StringMachine)` builds
the classic pad: eight voices, a 250 ms attack, a 700 ms release and a 5 kHz
low-pass.

## Ensemble

The built-in ensemble has the design, delays and rates of the bus effect
`Effect::Ensemble` (see `docs/ensemble.md`). It has three taps per channel,
delayed 8 ms ± 2 ms at 0.6 Hz and ± 0.25 ms at 6 Hz, a third of a cycle apart.
The right channel runs a sixth of a cycle further on. Its default mix is 70%,
against the bus effect's 60%. Without the ensemble, a layer is mono: only
unison `spread` and `pan` place it in the stereo field.

It has no delay line. A tap delayed by d seconds reads each register where its
phase was d seconds earlier, `phase - hz · d`, from the same band-limited table.
For a steady pitch, that is exactly a delay line's output, without its buffer
or its interpolation error. Every voice reads the same clock for the
modulation, so for sustained notes the voices' ensembles add up to one ensemble
on their sum. A test checks this on a held note: the voice with `ensemble=60`
matches the dry voice through the bus `Ensemble` with mix 0.6 within 3% RMS.
The remaining difference comes from the bus delay line's interpolation, and from
the filter sitting before the bus effect instead of after the taps.

The equivalence stops at the registers. Only their phases are delayed. The
envelope, the second oscillator and the sub-oscillator are not, so onsets and
releases go through the ensemble at once instead of a few milliseconds late,
and the second oscillator and sub stay dry. Under a glide or vibrato, the
earlier phase uses the current pitch, a close approximation for the few
milliseconds involved.

The taps' moving phases decorrelate them, so the wet signal is quieter than the
dry one: `classic-pad` peaks at about half of `dry-pad`. Raise the instrument's
volume to compensate.

## Cost

Each register reads its table once dry and six times for the taps, so a voice
costs up to 21 table reads per sample and unison layer. The mip level is chosen
once per register and sample. Nothing is allocated while rendering.

`examples/string_machine.rs` renders the listening fixtures and reports their
cost. On the development machine (Ryzen 7 1700X, 2026-12-05), for stereo at
48 kHz, in seconds of rendering per second of audio:

| Fixture | Patch | Cost |
| --- | --- | --- |
| `classic-pad` | 3-note chords, 2 registers, ensemble | 0.178 |
| `dry-pad` | the same without the ensemble | 0.106 |
| `cello-swell` | single notes, 2 registers, ensemble | 0.068 |
| `high-strings` | 2 registers, 2 unison layers, ensemble | 0.123 |

## Tests

`tests/string_machine.rs` checks:
- **Registers:** the 8-foot register's saw harmonics; the 16-foot register an
  octave down and the 4-foot one up. Sample by sample, the 16-foot register
  plays the 8-foot one an octave down from the first sample, across every wrap
  and through a legato glide. Registers at or above Nyquist are silent. Phase locking makes the 16-foot second
  harmonic add in phase to the 8-foot fundamental, at the predicted 1.5 ratio.
  Levels mix in proportion.
- **Filter:** a low-pass shapes the registers at 12 dB/octave.
- **Ensemble:** the dry voice is mono and the ensemble spreads the channels. The
  wet energy stays within 20 Hz of the fundamental while the carrier gives way
  to sidebands. The built-in ensemble matches the bus effect on the dry voice.
- **Extremes, errors and hash:** extreme patches at 8, 48 and 96 kHz stay
  finite and bounded; every key has a stable error; the typed pad is valid; a
  full patch has a pinned hash.

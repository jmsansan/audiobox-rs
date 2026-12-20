# Instrument presets

Twelve starting instruments for chiptune and synthwave (#126), written for this crate.
None is copied from a synthesizer, a record or a preset bank. They are starting
points: each entry says what every part of the sound is for and what to change first
to make it yours.

They have been measured, and the owner approved them by ear on the whole (see the
[listening record](#owner-listening-record)).

## Using one

```text
instrument low    preset=bass                         ; as it is
instrument growl  preset=bass resonance=260 cutoff=300 ; two keys changed
instrument swell  preset=pad env=1200:100,2000:60      ; its own stages, the pad's release
```

`preset=NAME` starts from that preset, wherever it stands on the line. Every other key
on the line replaces the preset's key of the same name; the preset's remaining keys
stay. `env` also replaces the preset's attack, decay and sustain and keeps its
release, because `env` and those `adsr` values cannot be combined.

A preset is only text: the keys under each entry below are the whole instrument, and
writing them out gives the same samples. In code, `Instrument::preset("bass")` returns
the instrument and `INSTRUMENT_PRESETS` lists the names.

To drop a part of a preset, set it to its neutral value: `vibrato=0,1000`,
`arpeggio=0`, `unison=1`, `osc2-level=0`, `sub-level=0`, `filter-env=0`, `glide=0`,
`lfo-cutoff=1000,0` or `drive=0`. A preset keeps its kind of source: `duty` belongs to
`wave=pulse`, so `preset=chip-lead wave=triangle` is an error, reported at the preset's
name. Write the keys you want instead.

## Controls that shape these sounds

- **`cutoff`, `filter-env` and `filter-adsr`.** The filter rests at `cutoff` and starts
  `filter-env` cents above it (1200 is an octave). `filter-adsr` says how fast it
  closes. A short decay gives a pluck, an attack gives a brass-like swell.
- **`keytrack`** moves the cutoff with the note: 0 leaves high notes dull, 100 keeps the
  same harmonics on every key.
- **`resonance`** is Q × 100. About 70 is flat, 130 has a light edge, 300 and up
  whistles.
- **`unison` and `detune`** stack copies of the oscillator, up to `detune` cents apart.
  More copies and more cents are wider and less focused; basses keep to one copy so
  their low end stays steady and in the centre.
- **`voices=1 legato=on glide=…`** makes an instrument play one note at a time and slide
  when notes touch (`q8`, the default gate).
- **`volume`** is linear in 15 steps. The presets are set so that each plays its phrase
  below at about the same loudness.

## The presets

Each entry lists the preset's keys, wrapped here for reading; on a score line they are
one line. The phrase is the one `examples/instrument_presets.rs` renders, or its
beginning.

### `chip-lead`

```text
wave=pulse duty=12.5,25,50 duty-step=45
adsr=2,90,70,60 vibrato=16,170,260
volume=5
```

A square wave that starts thin and opens: 45 ms at 12.5 %, 45 ms at 25 %, then 50 %. The
changing width is the attack, so the envelope needs little. Held notes get a vibrato
after a quarter of a second.
First edits: the order of `duty` (`50,25` closes instead); `duty-step` 17 for a click
rather than a sweep; `vibrato` depth.
Plays one note at a time, C4 to C7. Phrase: `o5 l8 e g b >d< b4 g8 a b2`.

### `chip-bass`

```text
wave=triangle macro-arpeggio=12,0
adsr=1,0,100,25
volume=8
```

A triangle that plays its first 60th of a second an octave up, which gives the attack a
plain triangle lacks. The level then holds, as on hardware whose triangle has no volume
control.
First edits: `macro-arpeggio` (`24,12,0` knocks harder, `0` removes it);
`quantize=ntsc-triangle` for a console's tuning steps.
Plays one note at a time, C1 to C4. Phrase: `o2 l8 [e e >e< e g g >g< g]2`.

### `chip-arp`

```text
wave=pulse duty=25 arpeggio=0,4,7,12 arpeggio-step=33
adsr=1,260,35,60
volume=8
```

A major chord on one channel: root, third, fifth and octave, each for two 60 Hz frames.
First edits: `arpeggio` for another chord (`0,3,7,12` is minor, `0,5,7` suspended);
`arpeggio-step` 17 for a buzz, 60 or more for separate notes.
The chord is built on the written note, C3 to C6. Phrase: `o4 l4 c c f f g g c2`.

### `lead`

```text
wave=saw osc2=pulse osc2-detune=7 osc2-level=60 unison=2 detune=8 spread=20
voices=1 glide=45 legato=on
adsr=5,250,75,180
filter=lowpass cutoff=1800 resonance=110 keytrack=50
filter-env=1800 filter-adsr=5,400,40,200
vibrato=10,185,350
volume=10
```

A singing mono lead: a saw for the edge, a square a few cents away for the body, two
copies of both for a slow beat. Touching notes slide. The vibrato waits a third of a
second, so quick notes stay plain.
First edits: `glide`; `osc2-pitch=12` or `7` for an octave or a fifth; `cutoff`.
For chords set `voices=6 glide=0 legato=off`.
C3 to C6. Phrase: `o4 l8 e4 g b >d4 c< b a2 g a b1`.

### `bass`

```text
wave=saw sub=1 sub-level=45 voices=1
adsr=2,180,70,70
filter=lowpass cutoff=480 resonance=130 keytrack=40
filter-env=2900 filter-adsr=0,210,20,70
volume=8
```

A saw for the harmonics and a square an octave down for the weight. The filter opens
more than two octaves on each note and closes in a fifth of a second, which is the bite.
The harmonics matter: the fundamental of a low E is 41 Hz, below what small speakers
play.
First edits: `cutoff` and `filter-env` for how much bite; `sub-level`; the second value
of `filter-adsr` for a shorter or longer bite.
E1 to E3. Phrase: `o2 l8 [e e >e< e g g >g< g]2`.

### `sub`

```text
wave=triangle voices=1 glide=35 legato=on
adsr=4,0,100,50
filter=lowpass cutoff=900 resonance=70 keytrack=100
volume=8
```

Almost a sine: a triangle has only faint odd harmonics, and the filter trims the upper
ones by the same amount on every key. Use it under a bass or a kick that has its own
harmonics, because most of its energy is the fundamental.
First edits: `glide` for longer slides; `cutoff=2500` when it must be heard on its own.
C1 to C3. Phrase: `o2 l4 e2 g a2 >c< b e1`.

### `acid`

```text
wave=saw voices=1 glide=55 legato=on
adsr=1,0,100,20
filter=ladder cutoff=320 resonance=700 drive=35 keytrack=30
filter-env=3600 filter-adsr=0,280,0,60
volume=11
```

One saw into the 24 dB/octave ladder filter with high resonance and some drive. The
filter starts three octaves up and falls on every note, and the resonance turns that
fall into a vowel. Short notes are separate; notes that touch slide, so the gates of the
pattern (`q6` against `q8`) are part of the sound.
First edits: automate `cutoff` over the song; `filter-env` for accents; `resonance` up to
900 for a whistle; `drive` for dirt. `filter=lowpass` needs `drive=0`.
C1 to C4. Phrase: `o2 l16 [q6 e e >e< q8 e g q6 e >d< e]4`.

### `pluck`

```text
wave=saw osc2=pulse osc2-pitch=12 osc2-level=30 unison=2 detune=6 spread=40
adsr=1,420,0,260
filter=lowpass cutoff=500 resonance=120 keytrack=60
filter-env=3700 filter-adsr=0,240,0,220
volume=12
```

Bright for an instant, then dark, then gone: the filter closes in 240 ms and the note
fades in 420 ms. A quiet square an octave up adds sparkle to the start. Made for
arpeggios and short chords with a delay behind them.
First edits: the second value of `filter-adsr` and of `adsr` for the length; `cutoff` for
how dark it ends; `filter-env` for how bright it starts.
C3 to C6. Phrase: `o4 l8 e b g >e< b g >d< b {c e g}4`.

### `pad`

```text
wave=saw unison=5 detune=14 spread=85
adsr=450,700,80,1300
filter=lowpass cutoff=1300 resonance=80 keytrack=40
filter-env=900 filter-adsr=900,1600,40,1300
lfo-cutoff=120,400
volume=12
```

Five detuned saws across the stereo field, with a slow attack and a long release. The
filter opens over almost a second and an LFO of one cycle every eight seconds keeps it
moving, so a held chord never sits still.
First edits: `cutoff` to fit under or over the other parts; the first and last values of
`adsr`; `lfo-cutoff`. Cheaper with `unison=3`.
C3 to C6, in chords. Phrase: `o4 l2 {c e g} {< a > c e} {< f a > c} {< g b > d}`.

### `strings`

```text
strings=35,80,60 ensemble=75
adsr=160,0,100,650
filter=lowpass cutoff=4500 resonance=70
volume=9
```

The [string machine](string-machine.md): three octaves of saws locked in phase, through
its built-in ensemble. Smoother than `pad`, because the movement comes from the ensemble
and not from detuned copies.
First edits: the three `strings` levels, which work as the registers of an organ;
`ensemble`; the first value of `adsr`.
C2 to C6, in chords. Phrase: the same as `pad`.

### `brass`

```text
wave=saw unison=3 detune=9 spread=45
adsr=30,250,85,200
filter=lowpass cutoff=450 resonance=85 keytrack=50
filter-env=3100 filter-adsr=75,380,50,200
vibrato=6,190,400
volume=9
```

The filter takes 75 ms to open, longer than the note itself, so each note speaks after it
starts, as a lip on a mouthpiece does. It settles half open.
First edits: the first value of `filter-adsr` (20 for stabs, 200 for swells);
`filter-env` for how brassy it gets; `unison=1` for a solo horn.
C3 to C5, in chords or alone. Phrase: the same as `pad`.

### `supersaw`

```text
wave=saw osc2=saw osc2-pitch=12 osc2-level=25 unison=7 detune=22 spread=90
adsr=3,300,85,320
filter=lowpass cutoff=9000 resonance=70
volume=13
```

Seven detuned saws, each with a quieter one an octave up, under a filter that is nearly
open. Wide and bright: it fills a chorus and leaves little room for anything else.
First edits: `detune` (10 is a thick lead, 35 a blur); `cutoff`, automated for a build;
`osc2-level`. Give the low end to a bass by cutting below 150 Hz on its bus. The most
expensive preset: 14 oscillators per note.
C3 to C6, in chords. Phrase: the same as `pad`.

## Measurements

Each preset plays its phrase at tempo 112, at 48 kHz, in stereo, with a gain of 1 and the
default velocity.

- **Loudness** is the integrated loudness of the phrase. The presets sit within 1 LU of
  -9 LUFS, so changing one for another keeps a part's place in the mix.
- **Peak** is the highest sample. Wide unison sounds peak far above their loudness; the
  default gain of 0.25 and the mix leave room for it.
- **Brightness** is the power-weighted mean frequency of one held note over its first half
  second: C5 for `chip-lead`, C2 for the basses, C4 for the rest.

| Preset | Loudness | Peak | Brightness |
| --- | --- | --- | --- |
| `chip-lead` | -9.3 LUFS | -9.5 dBFS | 5252 Hz |
| `chip-bass` | -8.8 LUFS | -5.5 dBFS | 181 Hz |
| `chip-arp` | -9.2 LUFS | -5.5 dBFS | 3884 Hz |
| `lead` | -8.6 LUFS | 0.2 dBFS | 1764 Hz |
| `bass` | -8.6 LUFS | 1.2 dBFS | 284 Hz |
| `sub` | -9.2 LUFS | -6.4 dBFS | 84 Hz |
| `acid` | -9.0 LUFS | -5.3 dBFS | 131 Hz |
| `pluck` | -9.1 LUFS | 7.1 dBFS | 798 Hz |
| `pad` | -9.3 LUFS | 1.9 dBFS | 1354 Hz |
| `strings` | -8.6 LUFS | 2.5 dBFS | 2248 Hz |
| `brass` | -8.8 LUFS | 3.2 dBFS | 1282 Hz |
| `supersaw` | -9.0 LUFS | 6.7 dBFS | 3981 Hz |

```sh
cargo run --release --features synth --example instrument_presets -- out_dir
```

writes this table and one WAV per preset. The files are brought to the same integrated
loudness (-18 LUFS, less where peaks would clip), so listening compares tone.

## What is not here

- Imitations of particular records, synthesizers or consoles.
- FM sounds: `fm NAME preset=…` starts from one of the [FM presets](fm-presets.md).
- Drums: `drum=` and `kit=` select the [drum kits](drum-kits.md).
- Acoustic instruments: play recordings with a [sampler](sampler.md).

## Owner listening record

| Date | Material | Finding |
| --- | --- | --- |
| 2026-12-20 | the twelve WAVs of `examples/instrument_presets.rs`, at -18 LUFS | approved on the whole: "en general todas se escuchan bien" |

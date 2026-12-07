# Drum kits and pieces

The drum synthesizer (`drum=` in a score, `synth::Drum` in code) renders finite
one-shots with no recorded samples. #131 adds two kits and seven pieces. They
are characters in the spirit of classic analogue and early digital drum
machines, described by their sound; they do not claim to match any machine.
Existing kits and pieces render the same bytes.

```text
instrument k  drum=kick kit=analog
instrument r  drum=rimshot kit=digital
instrument b  drum=cowbell kit=analog
instrument sh drum=shaker drum-colour=70
```

## Kits

| Kit | Character |
| --- | --- |
| `chiptune` | Triangle tones and clocked 15-bit noise, shorter envelopes. |
| `electronic` (default) | Clean sines, filtered noise, a six-oscillator metal bank. |
| `analog` | Deeper, longer kick (48 Hz, 650 ms, slower sweep) and toms; a longer snare with more tone (200 Hz, 55% noise). The hats lean more on the metal bank (60% noise instead of 80%); crash and ride keep the electronic presets. Sine tones go through a soft cubic saturation, which warms them with odd harmonics; the cowbell's squares and the metal bank are not saturated. |
| `digital` | The electronic sounds, sample-and-held at 25 kHz and quantized to 8 bits (256 levels, rounded): the grit of early sampled machines. At rates of 25 kHz and below, each frame is quantized without hold. |

## Pieces

| Piece | Sound | Pitch at C4 | Tone / noise ms | Noise % | Click % |
| --- | --- | --- | --- | --- | --- |
| `kick` | swept sine | 55 Hz | 400 / 0 | 0 | 25 |
| `snare` | two sines and band noise | 180 Hz | 100 / 220 | 70 | 10 |
| `closed-hat`, `open-hat` | metal bank and bright noise | 3400 Hz | 45 / 60, 350 / 450 | 80 | 0 |
| `low-tom`, `tom`, `high-tom` | swept sines | 90, 130, 180 Hz | 480, 420, 360 / 70–80 | 15 | 10 |
| `clap` | three bursts and a tail | 1800 Hz | – / 180 | 100 | 0 |
| `crash` | metal bank and noise | 2300 Hz | 1200 / 1800 | 65 | 0 |
| `ride` | metal bank, more ping than wash | 2900 Hz | 1800 / 900 | 40 | 5 |
| `rimshot` | two partials (1 : 2.36) and a sharp click | 480 Hz | 35 / 25 | 25 | 60 |
| `cowbell` | two square partials a fifth apart (1 : 1.48) | 540 Hz | 350 / 0 | 0 | 5 |
| `clave` | a short, pure sine | 2500 Hz | 45 / 0 | 0 | 0 |
| `shaker` | bright noise with a 12 ms swell | 6000 Hz (noise clock) | – / 140 | 100 | 0 |

The values are the electronic and digital presets. The chiptune kit shortens
the envelopes to three quarters, halves the click, and makes metallic pieces
all noise. The analog kit changes the kick, snare, hats and toms as above.
Notes transpose the pitched parts relative to C4, so the toms, cowbell and clave
can be played as tuned sets.

## Controls

Every piece takes the same portable integer controls:

| Key | Field | Range | Meaning |
| --- | --- | --- | --- |
| `drum-pitch` | `pitch_hz` | 20..=20000 | the tone, Hz at C4 |
| `drum-tone` | `tone_ms` | 0..=10000 | tone decay length |
| `drum-noise` | `noise_ms` | 0..=10000 | noise decay length |
| `drum-sweep` | `sweep_cents`, `sweep_ms` | 0..=4800, 0..=1000 | initial pitch above the base and its fall |
| `drum-mix` | `noise_percent` | 0..=100 | noise against tone |
| `drum-click` | `click_percent` | 0..=100 | the snap: a separate 3 ms noise transient |
| `drum-colour` | `colour` | 0..=100 | noise colour: the noise band two octaves down at 0, two up at 100; 50 keeps the piece's band. Bands are capped at 0.45 of the sample rate, so on already bright pieces (hats, cymbals, shaker) high colours narrow the band and quieten the noise instead of brightening it |
| `drum-seed` | `seed` | u32 | fixed noise seed |

## Known limits

- **Cowbell:** its squares are naive, like the metal bank, and ignore the
  `aliasing` setting, so their upper harmonics fold at common rates.
- **Analog saturation:** it runs after the pitch clamp. Pieces transposed far
  up (a clave or rimshot an octave or more above C4) alias.
- **Digital kit:** the hold has no reconstruction filter, so images above
  12.5 kHz are part of its sound.

## Rendered examples

`cargo run --release --example drum_machines --features synth` writes:
- **A groove per kit:** `chiptune-groove.wav`, `electronic-groove.wav`,
  `analog-groove.wav` and `digital-groove.wav`, each playing every piece.
- **`pieces.wav`:** each new piece alone, in the analog kit.
- **`colour.wav`:** the shaker at colours 0, 25, 50, 75 and 100.

## Tests

`tests/drum_kits.rs` checks:
- **Every kit and piece:** the declared length, silence at the start, headroom,
  a decay and a silent tail, and identical repeat renders. One checksum per kit
  covers all fourteen pieces.
- **Pitches:** the toms step low to high; the cowbell's two partials stand
  above the space between them; the clave peaks at 2500 Hz; the rimshot is short
  and higher than the snare.
- **Envelopes:** the ride outlasts the open hat, the analog kick the electronic
  one, and the shaker swells.
- **Colour:** it moves the noise brighter or darker, and the default changes
  nothing.
- **Kit characters:** the digital kit's samples are multiples of 1/128 and
  held, and the analog kit's saturation adds a third harmonic.
- **Text and errors:** keys and stable errors.
`tests/drums.rs` keeps the original kits' pinned hashes.

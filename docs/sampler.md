# Mapping a multisample set

A sampler instrument plays recordings instead of synthesizing its sound. In a score
it is a `sampler NAME` … `end` block with one `zone` line per recording; the audio
comes from a `SampleBank` that the application fills and passes to
`Score::parse_with`. The `synth` module documentation lists every key; this page is
about mapping real recordings well.

The crate ships no samples. Where they come from, and under which licence, is the
application's business: keep each file's source, licence and hash beside the bank.
The score names samples only.

## Filling the bank

```rust
use audiobox::read_audio_file;
use audiobox::synth::{SampleBank, SampleData, Score, ScoreLimits};

fn piano(text: &str) -> audiobox::Result<Score> {
    let mut samples = SampleBank::new();
    for name in ["grand-c3", "grand-f#3", "grand-c4", "grand-f#4"] {
        let audio = read_audio_file(format!("samples/{name}.flac"))?;
        samples.insert(name, SampleData::new(&audio)?)?;
    }
    Ok(Score::parse_with(text, &ScoreLimits::default(), &samples)?)
}
```

`read_audio_file` decodes any format the crate reads. A `SampleData` keeps one
or two channels at the recording's own rate; zones, instruments and copies share it
without copying. Names take ASCII letters, digits, `_`, `-` and `.`, up to 64 bytes.
A name that says the instrument, the note, the layer and the take, such as
`grand-c4-v2-rr1`, keeps a large set readable. Two samples with the same rate,
channels and sample bits compare equal, so equal scores compare equal whoever
decoded their audio.

## Keys and roots

`root` is the note at which the recording sounds as recorded. Every other key plays
it faster or slower, which also moves its formants and changes its length, so a
natural instrument sounds right only a few semitones from each root. Record every
few semitones and split the keyboard between the roots:

```text
sampler piano voices=16 release=400
  zone sample=grand-c3  root=c3  keys=a2..d#3
  zone sample=grand-f#3 root=f#3 keys=e3..a3
  zone sample=grand-c4  root=c4  keys=a#3..d#4
  zone sample=grand-f#4 root=f#4 keys=e4..b4
end
```

No note here moves more than five semitones from its root. Notes outside every zone
are silent, so extend the outer zones to the range the music needs. Synthetic tones bear larger
moves than voices and acoustic instruments.

`key=NOTE` maps a single key and, unless `root` says otherwise, plays the recording
at its own pitch there: the way to lay out drum hits or sound effects.

`tune` corrects a recording that is slightly off, in cents; positive raises.

## Velocity layers

Record the same note soft, medium and hard and give each layer a velocity range:

```text
  zone sample=snare-soft  key=d2 velocity=0..59
  zone sample=snare-mid   key=d2 velocity=60..99
  zone sample=snare-hard  key=d2 velocity=100..127
```

Velocity chooses the layer and also scales the level, linearly, as on waveform
instruments. A hard layer played at velocity 100 therefore sounds at about 80 % of its
recorded level. Balance the layers with `gain`, in decibels with one decimal, so the
step from one layer to the next is one of timbre rather than of loudness.

## Round robin

A drum or a plucked note repeated with one recording sounds mechanical. Record
several takes and give them the same keys and velocities, one after another:

```text
sampler kit one-shot=on round-robin=cycle
  zone sample=snare-rr1 key=d2
  zone sample=snare-rr2 key=d2
  zone sample=snare-rr3 key=d2
end
```

`cycle` plays the takes in turn on each channel. `random` draws one from the
sampler's `seed`, the channel and the note's position, so the choice sounds varied
but every render picks the same takes; change `seed` for another sequence. `off`, the
default, always plays the first, which helps when auditioning one take. Zones that
overlap are never layered: one zone sounds per note.

## Sustain loops

A sustained instrument recorded for two seconds can be held for ten with a loop:

```text
  zone sample=strings-a3 root=a3 keys=f3..c#4 loop=26460..70560 crossfade=4410
```

`loop=START..END` counts frames of the recording, at its own rate, with `END`
excluded: at 44.1 kHz, 26460 is 0.6 s. The note runs into the loop and repeats it
while held and through its release; a zone without a loop ends at its `end` even if
the note is held longer.

Choose a loop in the steady part of the sound, after the attack and before any fade.
Unless the waveform runs on smoothly from the loop's end into its start, the jump
clicks. `crossfade` blends the last frames before the end into the frames before the
start with equal-gain (linear) curves. Matching material keeps its level through the
blend; unrelated material dips by about 3 dB halfway, and material in opposite phase
cancels there, so pick loop points where the waveform repeats. 50 to 200 ms suits most
sustained sounds. A crossfade needs as many frames between the zone's `start` and the
loop's as it is long: nothing before `start` is ever heard.

## One-shots and choke groups

`one-shot=on` ignores note-offs: each note plays its zone to the end, as a drum hit
does, and `voices` is how many hits may ring at once. One-shot zones take no loops.
A choke group cuts hits that cannot sound together, like a closed hi-hat stopping an
open one:

```text
sampler drums one-shot=on voices=12
  zone sample=kick       key=c2
  zone sample=snare      key=d2
  zone sample=hat-closed key=f#2 cut=1
  zone sample=hat-open   key=a#2 cut=1
  zone sample=crash      key=c#3
end
```

A note in group 1 fades the sounding notes of group 1 on the same channel out over
5 ms, its own earlier hits included, as it starts. Several samplers on one
channel share its groups.

## Pitch accuracy and cost

Notes are resampled with the mixer's 16-tap windowed-sinc filter. A note at its root,
from a recording at the output rate, reads the samples unchanged. Up to eight times
the recording's speed the filter attenuates the partials that would alias; above that
it can alias, and speeds stop at 64 times. A transposed voice reads 16 neighbouring
frames of each channel for every frame it renders, and up to twice as many inside a
crossfade.

Zones are chosen and the tables built when the synth is prepared, and crossfades are
blended as they are read, so filling a buffer allocates nothing and renders the same
samples in one pass or in chunks, on every platform.

## Limits

| Constant | Value |
| --- | --- |
| `MAX_SAMPLE_FRAMES` | 16,777,216 frames in one sample |
| `MAX_SAMPLE_BANK_FRAMES` | 67,108,864 frames in a bank |
| `MAX_BANK_SAMPLES` | 4096 samples in a bank |
| `MAX_SAMPLER_ZONES` | 256 zones in a sampler |
| `MAX_SAMPLER_VOICES` | 32 voices per sampler on a channel |
| `MAX_LOOP_CROSSFADE` | 65,536 frames |
| `MAX_SAMPLE_NAME_BYTES` | 64 bytes |
| `CHOKE_MS` | 5 ms |

## In code

`Sampler`, `SamplerZone` and `SampleLoop` are plain structs. `Instrument::sampler`
wraps one with its default envelope (no attack, a 30 ms release), and
`Score::add_instrument` adds it to a score built in code. A parsed sampler and the
same sampler built in code compare equal.

# Measurements of a sound

These measurements describe one sound, such as a rendered note or a patch
audition, without changing it. They report numbers; what counts as a good attack
or a bright enough patch is the caller's decision. Studio's patch audition report
(audiobox-studio#103) reads them.

## Envelope times

`Audio::envelope` follows the amplitude of one channel or all of them, one value
per window of frames, and the [`Envelope`] reads times from it:

```rust
use audiobox::analyze::{EnvelopeMethod, EnvelopeOptions, EnvelopeThresholds};
use audiobox::{Audio, Result};

fn note_times(note: &Audio, gate_off_frame: usize) -> Result<()> {
    // 10 ms windows at 48 kHz.
    let envelope = note.envelope(&EnvelopeOptions::new(EnvelopeMethod::Rms, 480))?;
    let times = envelope.times(&EnvelopeThresholds {
        gate_off_frame: Some(gate_off_frame),
        ..EnvelopeThresholds::default()
    })?;
    if let Some(attack) = times.attack {
        println!("attack {:.1} ms", 1000.0 * attack.seconds(times.sample_rate));
    }
    Ok(())
}
```

- **Method.** `Peak` takes each window's largest absolute sample; `Rms` its root
  mean square. With all channels, the peak is the largest of any channel and the
  RMS covers every channel's samples together.
- **Window.** Every time has the resolution of one window: times are the starts of
  windows, except that a tail starts at its gate frame. A level exactly at a
  threshold counts as reaching it, despite the rounding of dB conversions. A `Peak` envelope of a tone needs windows of at least one period of its
  lowest note, or it follows the waveform rather than the amplitude.
- **Attack:** from the first window at or above `attack_from` × the peak to the
  first at or above `attack_to` × the peak (10 % to 90 % by default).
- **Decay:** from the first window that reaches the peak to the first after it at or
  below the peak lowered by `decay_db` (20 dB by default). The search runs to the
  end of the input, so a note that holds a sustain above that level gets the time
  until its release falls through it, sustain and release included. Measure a cut
  that ends at the gate (`Audio::cut`) for the decay to the sustain alone.
- **Tail:** from the gate-off frame the caller gives until the envelope stays at or
  below `tail_floor_db` relative to the peak (−60 dB by default) to the end of the
  input. It ends at the end of the last window above the floor, and it is empty
  when no window holding frames from the gate on is above it, as when the gate is
  at the end of the input.
- **No result.** Each time is `None` when its threshold is never crossed: silent or
  empty input, a note that never decays far enough, or one that still rings above
  the floor in its last window. Nothing is extrapolated.
- **Results** carry the method, window, channel, sample rate and thresholds they were
  measured with, and spans in frames with their length in seconds.

Bad arguments, a missing channel and non-finite samples return `InvalidArgument`.
The default `Limits` apply. The work is linear in the input and the storage is one
value per window. The values are the same on every host: sums run in a fixed order,
square roots are exactly rounded, and dB thresholds use the crate's own math.

## Spectral centroid and flux

`Audio::spectral_timeline` measures, per analysis frame, how bright a sound is and
how much its spectrum changed, and `SpectralTimeline::summary` sums up a range:

```rust
use audiobox::analyze::SpectralOptions;
use audiobox::{Audio, Result};

fn brightness(audio: &Audio, section: std::ops::Range<usize>) -> Result<()> {
    // 2048-sample frames every 1024 frames, over all channels.
    let timeline = audio.spectral_timeline(&SpectralOptions::new(2048, 1024))?;
    let summary = timeline.summary(section)?;
    println!(
        "centroid {:?} Hz, flux mean {:?}",
        summary.centroid_mean_hz, summary.flux_mean
    );
    Ok(())
}
```

- **Frames.** Frame `i` starts at input frame `i × hop` and reads `fft_size`
  samples, with the Hann window and magnitudes of [`analyze::spectrum`]. Bins are
  `sample_rate / fft_size` Hz apart; `fft_size` is a power of two from 16 to 1,048,576 and `hop` at least 1. Only
  whole frames are measured, so that no frame is padded with silence: the last few
  frames of input may fall in none. An input shorter than one frame is a single
  frame, zero-padded. A frame shorter than a few periods of the lowest note sees
  the waveform move within it, so its centroid and flux vary from frame to frame
  even on a steady sound.
- **Centroid** (Hz): the amplitude-weighted mean frequency of the frame's magnitude
  spectrum, DC and Nyquist included. Higher is brighter. It matches a sine's
  frequency within 1 % and a harmonic tone's analytic value within 2 % in the
  tests, in every frame: the window's leakage spreads a little magnitude over
  other bins, which shifts the centroid slightly. A DC offset pulls it down.
- **Flux** (0 to 1): the distance between this frame's and the previous frame's
  magnitude spectra, each scaled to unit length, divided by √2. It ignores level,
  so a steady sound that swells has next to none; 0 is the same shape, 1 is no bin
  in common. A sine's flux is not exactly 0 when the hop is not a whole number of
  periods, but stays below 0.01 in the tests.
- **Silence.** A frame whose RMS is at or below `silence_db` (−80 dBFS by default)
  has neither measurement. The RMS is of the frame's unwindowed samples, over the
  samples it holds (not a short input's padding) and pooled over the channels
  measured, so a quiet channel lowers it. Neither has a frame above it whose windowed spectrum is
  empty, as a short input's lone first sample (the window is 0 there). A frame
  after one without a centroid has no flux, and the first frame has none.
- **Channels.** One channel by index, or all of them: then each bin's magnitude is
  the RMS of the channels' magnitudes, so channels in opposite phase do not cancel.
- **Summary.** Over the frames that start in a range of input frames: the count of
  frames and of measured ones (those with a centroid), the mean, lowest and highest centroid and the mean
  and highest flux, `None` when no frame has the value. Flux compares with the frame
  before, so the first frame after a change still shows it.

Bad options, a missing channel, a range outside the input and non-finite samples
return `InvalidArgument`. The default `Limits` apply, plus at most
`MAX_SPECTRAL_FRAMES` (1,048,576) frames and `MAX_SPECTRAL_WORK` (2³², a work estimate of
frames × channels × `fft_size` × log₂ `fft_size`, twice the FFT's butterflies); beyond them
the result is `LimitExceeded`. Both count every frame, silent or not, before any
is measured; ten minutes of 48 kHz stereo with 2048-sample frames every 1024 is
about 1.3 billion. Silent frames are not transformed. The work is a scan of the
samples plus O(frames × channels × fft_size × log fft_size); storage is
O(fft_size) plus one entry per frame. An empty input has no frames. The FFT uses
the platform's math, so these numbers are for reports and are not bit-identical
across hosts.

## Pitch track

`Audio::pitch_track` follows the pitch of one voice by the YIN method (de
Cheveigné and Kawahara, 2002): per analysis frame, whether the sound is voiced,
its pitch, how periodic it is, and the best other period.

```rust
use audiobox::analyze::{PitchOptions, PitchState};
use audiobox::{Audio, Result};

fn melody(voice: &Audio) -> Result<()> {
    // 60 Hz to 1.5 kHz, a frame every 10 ms at 48 kHz.
    let track = voice.pitch_track(&PitchOptions::new(60.0, 1500.0, 480))?;
    for frame in &track.frames {
        if frame.state == PitchState::Voiced {
            println!("{} {:?}", frame.start_frame, frame.frequency_hz);
        }
    }
    Ok(())
}
```

- **Frames.** Frame `i` starts at input frame `i × hop` and reads
  `PitchTrack::span_frames`: an integration window of one period of `min_hz`
  less a sample, rounded up (`ceil(sample_rate / min_hz) − 1`, 799 at 48 kHz and
  60 Hz), and at least 96 samples, so that a narrow range of high pitches still
  integrates over several periods, compared with the samples up to one period later and a
  few more, for the margin below `min_hz`. Every frame also reads 17 samples of
  the input on each side of the span, for interpolating between samples. A pitch
  describes that span and those samples, so it
  lags the sound by up to that much: at 60 Hz, 33 ms and 17 samples. Only whole frames are
  measured; an input shorter than one frame is a single frame, padded with the
  mean of what it holds, so that a DC offset makes no step there. The padding
  still enters its comparisons, so such a clip is measured roughly: an 18 ms
  220 Hz sine, tracked from 60 Hz, errs by up to 15 cents with its phase (and so
  can fall past a range end close to it), while from 25 ms on it is exact. Give
  a short clip a higher `min_hz`, which shortens the frame.
- **States.** `Silent` when the RMS of the frame's integration window, over the
  samples the input holds (not the padding of a short input) and with their
  mean removed, is at or below `silence_db` (−60 dBFS by default): a DC offset or
  a level stuck at one value is silence. Otherwise YIN takes the first dip of its
  normalized difference, from the shortest period, whose refined bottom is below
  `threshold` (0.15 by default). `Voiced` when that dip's period lies in the
  range: the pitch from `min_hz` to `max_hz`, the ends included. A tone outside
  the range has no pitch, rather than the nearest one in it or one of its
  period's multiples. So a weak fundamental in the range under a strong harmonic
  above `max_hz` has no pitch either: a ceiling above the harmonic gives the
  harmonic as the pitch, and, when the harmonic is the second, the fundamental as
  the alternative (only the octave is offered, so a dominant third harmonic that
  passes gives its own pitch and no alternative). A note below `min_hz` under a
  strong harmonic in the range is the converse: its period lies past the lags
  searched, so nothing corrects the harmonic's dip, which is no exact period of
  the sound, and the pitch is that harmonic, measured roughly (an E2 at 82.41 Hz
  under a strong second harmonic, from 150 Hz up, reads from 157 to 174 Hz). Set
  `min_hz` below the lowest note. `Unvoiced`
  otherwise, as noise, a chord or a transition. Only voiced frames have a pitch;
  nothing is guessed for the others.
- **Pitch.** That dip's period, refined between samples. Dips are measured from
  a table of the window's correlations at whole lags, with the window's mean
  removed (missing context takes that mean, or, for an input shorter than a
  frame, the mean of all it holds, as its padding does): the difference over the whole
  window at a fractional lag is its correlation term interpolated from the
  table by a 32-tap Kaiser-windowed sinc whose taps sum to 1 (the correlation
  of the window with a band-limited sound is band-limited too, and a DC offset
  cancels), and its energy term linearly, which errs by about 1 / window of it.
  - A period of 48 samples or more (up to 1 kHz at 48 kHz) keeps the bottom of
    the parabola through the raw difference function, which is symmetric about
    a whole period, unlike the normalized one; when the parabola puts it within
    0.3 of the threshold, its depth is read from the table, over the whole
    window, so a sound that changes within the window, as an attack, is judged
    by all of it.
  - A parabola misjudges shorter periods, in place and in depth, so every dip of
    one (from 2 samples), in the range or above it, is moved to the table's
    minimum and measured there.
  - In order from the shortest lag, dips of any period whose table or parabola
    depth is below the threshold plus 0.03 (well below it included) are placed,
    and the threshold decides on that: the first that passes is taken, after at
    most four placed. Placing a dip locates it exactly, by the
    difference over four periods (64 to 384 samples) mid-window with the signal
    itself interpolated by the same sinc, and measures it exactly, by that
    difference over the whole window, its first samples included, both there and
    at its own place: the deeper is kept, so that a search biased for a dip that
    is no exact period never makes it shallower. The table's depth is too coarse
    for a strict threshold.
  The first dip whose depth passes the threshold is YIN's choice. When none
  does, the deepest by the table not yet placed is, and is the choice if it
  passes: the table can put a narrow pulse's period so far above its exact depth
  that it is never placed, and then only the third check below follows. When
  one passes in order, three checks follow, in this order.
  - Of the dips the chosen period is no whole fraction of (within 3 %, up to 32
    periods, beyond which a repeat is not matched), the shortest the table puts below the threshold and
    at most half as deep, or else the deepest, is placed, and is the choice when
    it passes at most half as deep: a
    loose threshold can pass a repeat of a strong harmonic that is no period of
    the sound (twice the period of a dominant third harmonic, 2/3 of the
    fundamental's, under a weak 220 Hz), while a true period is a whole fraction
    of its repeats.
  - The deepest dip at a whole number k ≥ 2 of the chosen periods (the shortest
    of those within 0.01 of the deepest by the table) is placed.
    When it is deeper, the chosen period is set to its k-th part, with the depth
    measured exactly there, if that passes; if it does not, the chosen dip passed
    only where its own search misplaced it (a dominant harmonic's dip is no
    exact period of the sound: by 30 cents for the third harmonic of a weak
    130.81 Hz), and the repeat is the choice when it passes at most half as deep (a
    repeat about as deep, as in noise, is no sign of that). When the period is
    set from an odd k, twice it is no other octave, and is not offered.
  - A quarter, a third and half the chosen period, where a dip lies within a
    semitone of each, are measured exactly at that fraction, where a true
    period of the sound lies, and the first that passes, from the shortest, is
    the choice instead, so that a repeat of the period is not taken for it.

  If the chosen period is outside the range,
  the frame has no pitch. In a sweep of 16, 44.1 and 48 kHz, five ranges,
  thresholds of 0.15, 0.02 and 0.01 and six spectra (sines, 3 and 10 harmonics,
  sawtooths and 5 % pulses up to 0.45 × the sample rate, 2 % pulses of 20
  harmonics), every frame
  was within 0.13 cents. Strong content within a tenth of the Nyquist frequency,
  which no interpolation follows, can still shift it. An estimate within 5 cents past an end of the range is
  set to that end. `max_hz` is at most `sample_rate / MIN_PITCH_LAG`, so that a
  pitch spans at least 8 samples (6 kHz at 48 kHz). **Confidence** is 1 minus
  the normalized difference at the refined bottom, from 0 to 1: of the pitch's
  dip for a voiced frame, of the deepest dip in the range for an unvoiced one (0
  without one, as for a tone below the range); 0 when silent.
- **Alternative.** For a voiced frame, the other octave: of the dips in the
  range within a semitone of half or twice the pitch's period, refined as any
  dip is, the deepest of each octave by the table is located exactly and
  measured over the whole window with the signal interpolated, there and at its
  own place, the deeper kept (one search and two exact depths an octave, however
  many dips the bands hold), so that it compares with the pitch like with like;
  one that its exact place puts outside the range is not offered. A
  sound with a weak fundamental and a strong octave has both
  octaves as dips, so the pitch and the alternative are the two candidates:
  when their confidences are close, the octave is ambiguous, and the caller
  decides. Half the period counts only with a confidence above 0.5. Any
  periodic sound also repeats at twice its period, so that dip counts only when
  deeper than the pitch by more than 0.01 and the parabola's uncertainty (how
  much it lowered either depth): a clean tone has no rival.
  Other periods, such as a fifth's, are not offered.
- **Smoothing.** `median` (odd, 1 to 15) replaces each voiced pitch with the median
  of the voiced pitches within that many frames; silent and unvoiced frames stay
  without one. It reads up to `median / 2` frames ahead, which adds that many hops
  to the latency, and it changes the pitch only: confidence and alternative still
  describe the frame's own estimate. `PitchTrack::median_frequency` gives the
  median pitch of a range.
- **Channels.** One channel by index, or the mean of all channels.

It is a tool for one voice, not melody extraction: in a chord it finds the period
the notes repeat at together (a fifth on 220 and 330 Hz gives 110 Hz), or a lower
confidence when they share none, and it does not choose a part in a mix. Note
names and quantization are the caller's. Like any YIN tracker, it can take a
period that only a sound's strongest harmonics repeat at when they outweigh a
weak fundamental: with the 6th and 7th harmonics 4 to 5 dB above it, a low note
can be read at 7/6 of its pitch, and a note whose 6th harmonic dominates at 6/5.

Bad options, a missing channel, a range outside the input and non-finite samples
return `InvalidArgument`. `min_hz` is at least `sample_rate / MAX_PITCH_LAG`
(8192) and `max_hz` at most `sample_rate / MIN_PITCH_LAG` (8). The default
`Limits` apply, plus at most `MAX_PITCH_FRAMES` (1,048,576) frames and
`MAX_PITCH_WORK` (2³⁷, a work estimate of frames × (L × (log₂ L + 1) + 16 × 2¹⁶ +
950 × W), with L the power of two at or above the frame's span, W the
integration window, 16 × 2¹⁶ for eight exact searches and 950 × W
for the correlation table, the exact depths and the refinement of dips),
counted before any frame is measured, or `LimitExceeded`. Ten minutes at
48 kHz from 60 Hz to 2 kHz every 10 ms is about 110 billion (about 19 s here for
a high-pitched sound). Several channels
are mixed once, into one buffer of the input's length. Silent frames skip the
transforms. The FFT uses the platform's math, so pitches are for reports and
not bit-identical across hosts; the tests' tolerances (5 cents for steady
tones, 15 for glides and vibrato) leave room for that.

Evaluation on the generated fixtures of `tests/pitch.rs`, free to share, at 48 kHz:

| Fixture | Settings | Voiced frames | Largest error |
| --- | --- | --- | --- |
| Sines at 82.41, 440 and 1760 Hz, 1 s | 60 Hz–2 kHz, 10 ms hop | all | below 0.0003, 0.0022 and 0.0021 cents |
| Sawtooth, 30 harmonics, at 147 and 523.25 Hz | 60 Hz–2 kHz, 10 ms hop | all | below 0.0002 and 0.0003 cents |
| Glide 220 → 440 Hz in 1 s | 100 Hz–1 kHz, 10 ms hop | all | 5.0 cents from the pitch at the frame's middle |
| 440 Hz with ±50 cents of vibrato at 5 Hz | 100 Hz–1 kHz, 5 ms hop | all | 6.4 cents, likewise |
| White noise, 0.5 s | 60 Hz–2 kHz, 10 ms hop | none of 47 | — |
| Tritone (220 Hz and 220 × √2 Hz) | 60 Hz–2 kHz, 10 ms hop | mean confidence 0.90, against 1.00 for a sine | — |

A wider range lengthens the frame, which averages more of a moving pitch: the
same vibrato from 60 Hz to 2 kHz, every 10 ms, errs by up to 11.5 cents.

## Harmonic and inharmonic energy

`Audio::harmonic_energy` measures how much of a sound's spectral energy lies at
the harmonics of a fundamental, and how much elsewhere:

```rust
use audiobox::analyze::{HarmonicOptions, MAX_PITCH_LAG, MIN_PITCH_LAG, PitchOptions};
use audiobox::{Audio, Result};

fn inharmonicity(note: &Audio) -> Result<()> {
    let all = 0..note.frames();
    // A fundamental from the pitch track, from a bass guitar's low E (41 Hz)
    // to 2 kHz, within what the sample rate allows, or one the caller knows.
    // Both measure the first channel: the pitch track mixes the channels it
    // reads, and a delay between them can cancel the fundamental in the mix
    // (half a period of 220 Hz is 2.3 ms), while the energy adds their spectra.
    let rate = f64::from(note.sample_rate());
    let low = 40f64.max(rate / MAX_PITCH_LAG as f64);
    let high = 2000f64.min(rate / MIN_PITCH_LAG as f64);
    let pitch = PitchOptions {
        channel: Some(0),
        ..PitchOptions::new(low, high, 480)
    };
    let track = note.pitch_track(&pitch)?;
    if let Some(f0) = track.median_frequency(all.clone())? {
        // Frames sized for the fundamental, the sample rate and the range.
        let options = HarmonicOptions {
            channel: Some(0),
            ..HarmonicOptions::new(f0, note.sample_rate(), all)
        };
        let energy = note.harmonic_energy(&options)?;
        if !energy.padded {
            println!("inharmonic share {:?}", energy.inharmonic_share);
        }
    }
    Ok(())
}
```

- **Frames.** `HarmonicOptions::new` takes the shortest power of two of at least
  4096 samples in which the fundamental spans `HARMONIC_BINS` (24) bins, at most
  1,048,576, every quarter frame: 8192 samples at 220 Hz and 48 kHz, 32768 at 55
  Hz, 65536 for a 41 Hz low E at 96 kHz. The length changes in steps of a
  power of two, so ranges either side of a step, or fundamentals either side of
  one, can give shares a few points apart on sounds with partials near a band's
  edge. A shorter range gets the longest power
  of two within it, down to the length at which the fundamental spans
  `MIN_HARMONIC_BINS` (8) bins. A range shorter even than that is one frame,
  zero-padded, and the result says so (`padded`): the sound's cut-off edges can
  then spread its energy over other bins, so the shares may say more about the cut
  than the sound (a clean quarter second of 41.2 Hz is padded at 48 kHz). An empty
  range has no frames, is not padded and has nothing to share. The
  fields can be set by hand; the fundamental must then be at least 8 bins, and
  the hop a quarter frame or a whole fraction of one (`fft_size / hop` a multiple
  of 4), at which the squared windows sum to a nearly constant weight (within
  0.3 % at 32 points, far less for longer frames), so that a sound weighs
  the same wherever it falls between the range's margins; content below a few
  bins, which each frame's mean removal and the skipped DC bin treat by frame, can
  still vary by a few percent with its alignment (3 % for a two-cycle 11.7 Hz
  burst).
- **Energy.** The Hann-windowed one-sided power spectrum, from the magnitudes of
  `analyze::spectrum` (half an interior bin's magnitude squared, all of it at
  Nyquist, so that a sine and a Nyquist component of the same RMS weigh the
  same), summed over whole analysis frames of the range and over the channels
  measured (one, or all). Frame `i` starts at `range.start + i × hop`, and when
  the hops leave a tail, one more frame ends at the range's end, so that every
  sample of the range is measured; it weighs as much as the fraction of a hop it
  adds, so that a new tail frame starts with little weight. A range one sample
  longer can still change the shares by a few points: the extra sample, if far
  louder than the rest (a splice after a near-silent range), and the end frame,
  which moves with the range's end and so weighs differently whatever sound it
  holds, as a short transient near the end of a quiet tone (one sample more, even
  a silent one, took a 1 kHz tone with such a transient from 43.5 % to 45.8 %
  inharmonic in one calculation). Steady sound changes by next to nothing.
  Within one FFT frame of a range's start or end, sound does not weigh what it
  weighs in the middle. Near the start, where the window tapers, it weighs less
  (still only 30 % of the full weight 20,000 samples in, for a 65,536-point
  frame). Near the end it weighs less too, or, where the end-aligned frame
  overlaps the last whole frames, more (7.6 % more 5,120 samples from the end of
  a 48,128-sample range with 8,192-point frames every 2,048). So a partial heard
  only there is miscounted: leave the range a margin of a whole FFT frame
  (`fft_size` samples, 0.68 s for a 41 Hz note at 96 kHz) around what is to be
  measured. Whatever sounds in that margin counts too, so for a note on its own
  the margin must be quiet: a 300 ms A3 measured 0.09 % inharmonic on its own
  range, 3.15 % with 8,192 silent samples on each side (its onset and cutoff are
  then inside the windows, and their broadband energy counts), and 43 % with an
  E4 as loud in those margins. Within a passage, measure a
  longer stretch of one note, or accept that its neighbours count.
  Each
  frame's mean is removed before the window, so a DC offset adds nothing, and
  every bin but DC counts: rumble and aliases away from the harmonics are
  inharmonic, while an alias that folds into a harmonic's band counts as
  harmonic, as the second harmonic of a 16.05 kHz tone folds to 15.9 kHz at
  48 kHz. Rumble of under two periods a frame is measured roughly (8 Hz at the
  tone's level gives 52 % instead of 50 % in the tests).
- **Bands.** Every harmonic up to half the sample rate has a band from
  `tolerance_cents` (25 by default) below its frequency to as many above it.
  Each side is at least 2 bins (the Hann window's main lobe) and at most a
  quarter of the fundamental, so that bands never meet.
- **Resolution.** A partial's window lobe spreads 2 bins to each side, and a band
  reaches at least 2 bins, so a partial within about 4 bins of a harmonic is
  counted partly in that harmonic's band. With 24 bins per fundamental, as `new`
  chooses when the range allows, that is a sixth of the fundamental: a bell's
  partial at 2.76 × the fundamental lies 5.8 bins from the third harmonic. A
  shorter range, or frames set shorter by hand, give fewer bins and resolve less
  (a quarter second of 55 Hz at 48 kHz gets 8192-sample frames, 9.4 bins: such a
  partial is then partly counted as the third harmonic). The result reports the
  bins the fundamental spans (`fundamental_bins`). Bins are assigned to a band by
  their centre frequencies, so how much of a nearby partial lands in a band also
  depends on where its edge and the partial fall among the bins. The bands widen with the
  harmonic, too: at 25 cents, from the 12th harmonic on, a band is wider than a
  sixth of the fundamental, so a partial that close to a high harmonic is counted
  partly as it, by an amount that depends on where it and the band's edges fall
  among the bins (from under a third to over half at the 12th harmonic); a smaller
  `tolerance_cents` narrows the bands only within their clamps: each side stays at
  least 2 bins and at most a quarter of the fundamental, so low harmonics already
  at 2 bins do not change, and a high one at the quarter changes only once its
  width in cents falls below it.
- **Shares.** `harmonic_shares` per harmonic, `harmonic_share` for all bands and
  `inharmonic_share` for the rest, each from 0 to 1. When there is no energy to
  share, as for silence, a DC offset alone or an empty range, the two totals are
  `None` and every per-harmonic share is 0. The result carries its options, the
  sample rate, the frames measured, whether its one frame is padded, the bins
  per fundamental and each band's edges in Hz.

An inharmonic share is an indicator, not a verdict. Energy away from the
harmonics can be aliasing folded back from above half the sample rate (the top
octave of a bright FM patch), the partials of a bell or a metallic patch on
purpose, noise, rumble, a second note, or vibrato and a fundamental that drift
out of their bands. The share says how much, not which, nor whether it sounds
wrong. In the tests, ten harmonics of 110, 220 or 523.25 Hz are more than 99.9 %
harmonic; a partial at 2.76 × the fundamental raises the inharmonic share by its
power's share within 0.5 %, at 200, 110 and 55 Hz; a naively generated sawtooth
at 1234.5 Hz shows its aliases as inharmonic energy, ten times and more that of
the same sawtooth limited to the harmonics below half the sample rate; and one
at 23 kHz, whose aliases fold back below half the sample rate (the 24th onto
it, a few, such as the 47th, onto the fundamental's own band), is inharmonic by about 1 − 6/π² (39 %), within 2 %.

Bad options, a fundamental out of range, a range outside the input, a missing
channel and non-finite samples return `InvalidArgument`. The default `Limits`
apply, plus at most `MAX_HARMONIC_FRAMES` (1,048,576) frames and
`MAX_HARMONIC_WORK` (2³², frames × channels × `fft_size` × log₂ `fft_size`),
counted before any frame is measured, or `LimitExceeded`. A channel's frame at
one level adds no energy and is not transformed. The FFT uses the platform's math, so shares are for reports and
not bit-identical across hosts.

## Spectral overlap of two signals

`Audio::spectral_overlap(&other, &OverlapOptions::new(fft_size, hop))` shows where
two aligned signals, such as two stems of one song, carry energy in the same band
at the same time. It is an overlap indicator: it says where to listen for a clash
between two parts in one register. It is not a psychoacoustic masking threshold. It
ignores how masking spreads across bands and in time, and it ignores loudness.

```rust
use audiobox::analyze::OverlapOptions;

// `bass` and `pad`: two stems of one song, aligned, at one rate.
let overlap = bass.spectral_overlap(&pad, &OverlapOptions::new(4096, 2048))?;
for band in overlap.summary(0..overlap.input_frames)? {
    if band.both_active > 0 {
        println!(
            "{:.0}-{:.0} Hz: both in {} of {} frames, overlap {:.2}",
            band.band.lower_hz,
            band.band.upper_hz,
            band.both_active,
            band.frames,
            band.energy_overlap.unwrap(),
        );
    }
}
```

**Settings.**

- **Frames.** Analysis frames are `fft_size` samples long (a power of two from 16 to 1048576), `hop` frames apart. They are Hann-windowed and transformed as `spectral_timeline` does.
- **Shared length.** Only whole frames of the length the two signals share are measured. An input shorter than one frame is one zero-padded frame, and an empty one has no frames.
- **Bands.** By default there are 24 bands (1 to 64) from 40 Hz to 16 kHz, equally spaced in ERB number: `21.4 log10(1 + 0.00437 f)`, after Glasberg and Moore. An upper edge above the Nyquist frequency is lowered to it.
  - Each band's lower edge is included and its upper edge excluded, except in the highest band.
  - A bin belongs to the band its centre frequency falls in, so a band holds the bins whose centres lie between its edges. A band with no bin centre (`bins == 0`) never has a result; a narrow band can still hold one bin.
  - Edges that rounding cannot tell apart, from a very narrow range, are `InvalidArgument`.
  - A band's energy is the sum of its bins' squared tone-amplitude magnitudes. In dB, a sine of amplitude 1 whose energy falls in one band reads about 0 dB.
- **Channels.** By default each signal is its mid signal: the mean of its channels, sample by sample. `channel: Some(i)` measures channel `i` of both instead.

**Gates.**

- A frame whose RMS is at or below `silence_db` (default −80 dBFS) is silent in that signal.
- Otherwise, a band of the frame is active in a signal when its energy is within `floor_db` (default −60 dB) of that signal's most energetic band in any frame.

**Results.**

- **Per cell.** For each frame and band, `OverlapCell` gives each signal's level in dB when the band is active in it, and `None` when it is not. Where the band is active in both, `overlap` is the lower energy over the higher: 1 for equal energy, 0.1 when one signal is 10 dB above the other.
- **Per range.** `summary(range)` gives one `OverlapSummary` per band for the frames that start in `range`, with:
  - how many frames the band is active in for each signal, and in both;
  - the mean overlap of the frames active in both;
  - `energy_overlap`: the sum of the lower energies over the sum of the higher ones, so that loud frames weigh more.
  - Without a frame active in both, the means are `None`.

**Tested behaviour.** In the tests:

- a 110 Hz tone and a 5 kHz tone share no band;
- two signals that share one tone at the same level overlap by 1 in that tone's band, within 0.001, and nowhere else;
- the same tone 20 dB quieter in B overlaps by 0.01;
- a signal against itself overlaps by exactly 1 wherever it sounds;
- a tone panned hard left overlaps a centred one on channel 0 and in the mid signal, but not on channel 1.

**Errors and limits.**

- These return `InvalidArgument`:
  - signals at two rates;
  - a hop of 0;
  - bands out of range;
  - band edges that are not 0 < `min_hz` < `max_hz`;
  - a floor above 0 dB;
  - a level that is not finite;
  - a channel missing from either signal;
  - non-finite samples.
- The default `Limits` apply to both signals. On top of them there are at most `MAX_OVERLAP_CELLS` (2²²) frames × bands and at most `MAX_OVERLAP_WORK` (2³², frames × `fft_size` × (2 × log₂ `fft_size` + the channels mixed into each frame of both signals)). Both are counted before any frame is measured, or the call returns `LimitExceeded`.
- The FFT uses the platform's math, so values are for reports and are not bit-identical across hosts.

## Onsets and tempo candidates

`Audio::onsets(&OnsetOptions::new(fft_size, hop))` finds where sounds start, and
`Onsets::tempo(&TempoOptions::default())` proposes tempos that those starts follow.
Both report evidence: each onset has a strength, and each tempo comes with how well
it fits the onsets. A tempo here is an estimate to check, not a song's grid. The
caller decides which candidate, if any, to use.

```rust
use audiobox::analyze::{OnsetOptions, TempoOptions, TempoState};

let onsets = drums.onsets(&OnsetOptions::new(2048, 512))?;
let seconds: Vec<f64> = onsets
    .onsets
    .iter()
    .map(|o| o.frame as f64 / f64::from(onsets.sample_rate))
    .collect();
let tempo = onsets.tempo(&TempoOptions::default())?;
if tempo.state == TempoState::Estimated {
    for c in &tempo.candidates {
        // For example: 120.00 BPM, confidence 1.00 (First); 60.00, 0.50 (Half).
        println!("{:.2} BPM, confidence {:.2} ({:?})", c.bpm, c.confidence, c.relation);
    }
}
```

**Coordinates.**

- Positions are input frames from the start of the input; the input is the whole signal. Divide by `sample_rate` for seconds.
- Analysis frame `i` is centred on input frame `i * hop`, with the input zero-padded at both ends. So `strength` has `ceil(frames / hop)` values.
- `Onset::peak` is the analysis frame of the strength peak. `Onset::frame` places the onset more finely, in blocks of `refine_frames` (`hop / 8`, at least 1).
- A tempo's beats fall at `first_beat + k * period`, in input frames and fractions of them.

**Onsets.**

- **Strength.** Each frame is Hann-windowed and transformed as `spectral_timeline` does. Its strength is the sum, over bins, of the rise of `ln(1 + 100 m)` since the previous frame, where `m` is a bin's tone-amplitude magnitude. Strengths are divided by the largest, so 1 is the strongest frame.
  - Frames at or below `silence_db` (default −80 dBFS) have no strength.
  - Frames whose window reaches past the end of the input have none either. The zeros after the end would otherwise read as a change of spectrum. So an onset in the last half frame can be missed: it is found only when an earlier frame whose window ends within the input sees it.
- **Picking.** A frame is an onset when its strength:
  - is the largest within half of `min_interval_s` (default 50 ms, at least one frame);
  - is at least `threshold` (default 0.05);
  - is at least `delta` (default 0.05) above the mean of the 0.1 s around it;
  - comes at least `min_interval_s` after the previous onset.
- **Placing.** Within half a frame of the peak, and after the previous onset, the energy over `refine_frames` samples is followed to its largest rise above its least so far. The onset is the first frame of that rise past a tenth of the way up. A click is placed on its own frame. The tail of an earlier sound does not count as part of the rise.
- **Channels.** By default the signal is the mid signal: the mean of the channels, sample by sample. `channel: Some(i)` uses channel `i` instead.

**Tempo.**

- **Candidates.** Candidate periods are the peaks of the autocorrelation of the onset strength, less its mean, between the lags of `max_bpm` and `min_bpm` (default 60 to 200). Each lag is refined by a parabola.
- **Refining.** Each period is refined against the onsets:
  - first, within 3%, to where the onsets' phases agree most at the period and its first four harmonics;
  - then by a least-squares line through the onsets within a tenth of a period of a beat.
  - The grid's phase is the one, of the onsets' mean angle and of the first 32 onsets, that puts the most onset strength near a beat.
- **Evidence.** Each candidate has:
  - `onset_fit`: the share of onset strength within a tenth of a period of a beat;
  - `beat_support`: the share of the grid's beats, from the first onset to the last, that have an onset;
  - `confidence`: `onset_fit × beat_support`.
- **Half and double time.** Half and double the first candidate's tempo are always tried. Every candidate, these included, is kept only when its refined tempo lies within `min_bpm` to `max_bpm`, up to rounding (a relative 10⁻¹²). `relation` marks them `Half` or `Double`, within 3%. A half-time grid misses half the onsets, and half the beats of a double-time grid are empty, so both score lower than the tempo the onsets follow. The scores still say how close the alternatives are: with loud kicks on the beat and quiet hats between them, the half-time grid has most of the strength.
- **Order.** Candidates come most confident first, equal confidences faster first, at most `max_candidates` (default 5, at most 16).
- **No result.** `TempoState::Silent` when every frame is silent. `Insufficient` when there are fewer onsets than `min_onsets` (default 4) or no periodicity in the range. In both cases there are no candidates.

**Evaluation.** These synthetic signals are in the tests, at 48 kHz with
`OnsetOptions::new(2048, 512)` and the default tempo options. The figures are the
measured errors; they are not a claim about beat tracking on real music.

| Signal | Onsets found | Largest onset error | Tempo found | Confidence |
| --- | --- | --- | --- | --- |
| Clicks at 71.3, 97.25, 120, 133.7 and 174.9 BPM, 20 s | all | 0 frames | each within 0.001 BPM | 1.00 |
| Synthetic drums (falling sine and noise burst) at the same tempos | all | 39 frames (0.8 ms) | each within 0.001 BPM | 1.00 |
| A loud beat and three 18 dB quieter, offset by a third of a beat, 90 BPM | all | 0 frames | 90 BPM, first beat within 2 frames | 1.00 |
| Kicks at 100 BPM and quieter hats between them, range 60 to 240 | all | 0 frames | 200 BPM; 100 as `Half`, onset fit 0.6 to 0.9 | 1.00 |
| Kicks alone at 100 BPM, range 60 to 240 | all | 0 frames | 100 BPM; 200 as `Double`, beat support 0.5 | 1.00 |
| A steady tone starting at 0.42 s | 1 | within 64 frames | — | — |
| Silence, or clicks below −80 dBFS | none | — | `Silent` | — |
| Two clicks | 2 | — | `Insufficient` | — |

**Failure modes.**

- **Changing tempo.** Clicks speeding up from 100 to 120 BPM over 20 s give a first candidate of about 115 BPM with confidence 0.28. The low confidence is the sign that one grid does not fit.
- **Swing.** Swung eighths at 100 BPM (2:1) give 100 BPM with confidence 0.5. The off-beat eighths fall off every straight grid.
- **Noise.** Ten seconds of white noise give a couple of onsets and `Insufficient`.

**Cost.**

- `onsets` runs in O(frames × `fft_size` log `fft_size`). Besides the mid signal (4 bytes per input frame), it keeps one strength per analysis frame (8 bytes) and a few per-frame working buffers. Energies are summed locally, over each frame and each onset's search, so that a loud sound early in the input does not round a later quiet one away.
- `tempo` runs in O(analysis frames × lags) for the autocorrelation, plus O(candidates × periods tried × onsets) for the refinement.
- Ten minutes of mono drums at 48 kHz took 3.7 s for `onsets` and 0.23 s for `tempo`, in a release build on one desktop core.

**Stability.** The FFT, logarithms and phases use the platform's math, so
strengths, tempos and confidences are tolerance-stable rather than bit-identical
across hosts. An onset frame can move only where a strength lies near a threshold
or two block energies tie. On one host, results repeat exactly.

**Errors and limits.**

- These return `InvalidArgument`:
  - an FFT size that is not a power of two from 16 to 1048576;
  - a hop of 0 or above the FFT size;
  - a silence level that is not finite;
  - a threshold or delta outside 0 to 1;
  - an interval that is not finite or is below 0;
  - a missing channel;
  - a tempo range that is not 0 < `min_bpm` < `max_bpm`, finite;
  - candidates outside 1 to 16, or `min_onsets` below 2.
- The default `Limits` apply. On top of them, `onsets` allows at most `MAX_ONSET_FRAMES` (2²²) analysis frames and `MAX_ONSET_WORK` (2³², frames × `fft_size` × log₂ `fft_size`). Each is counted before any work, or the call returns `LimitExceeded`. `tempo` allows at most `MAX_TEMPO_WORK` (2³²) in all: the autocorrelation is counted first, and each refinement counts its own periods, phases and beats before it runs.

[`Envelope`]: https://docs.rs/audiobox/latest/audiobox/analyze/struct.Envelope.html
[`analyze::spectrum`]: https://docs.rs/audiobox/latest/audiobox/analyze/fn.spectrum.html

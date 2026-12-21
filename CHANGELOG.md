# Changelog

## 0.10.0 — 2026-12-21

### Changed

- `synth::Instrument` has a new public field, `sampler` (#130); struct literals
  need it, or `..Instrument::default()`.

- `synth::DrumKit` has two new variants, `Analog` and `Digital`;
  `synth::DrumKind` seven, `LowTom`, `HighTom`, `Rimshot`, `Cowbell`, `Clave`,
  `Ride` and `Shaker`; and `synth::Drum` a new field, `colour` (#131).
  Exhaustive matches need the variants, and struct literals the field or
  `..Drum::new(kind, kit)`.

- `synth::Instrument` has a new public field, `strings` (#132); struct literals
  need it, or `..Instrument::default()`.

- `synth::Instrument` has a new public field, `morph`, and
  `synth::ControlParameter` two new variants, `TablePosition` and
  `TableLfoDepth` (#133). Struct literals need the field, or
  `..Instrument::default()`, and exhaustive matches the variants.

- An ADSR voice silenced by a release of 0 now forgets its level once it has
  rendered an idle frame (#188). Before, it kept the level it had reached, so a
  later note on it attacked from that level and skipped its attack
  (`adsr=100,0,100,0` with `c4 r4 c4`); now it attacks from silence, as
  multi-stage envelopes already did. A note starting on the release's own frame
  (no gap, or a restart at a loop point that follows the release directly) still
  continues from the level. No pinned render changes.

- `synth::FilterMode` has a new variant, `Ladder`; `synth::VoiceFilter` a new
  field, `drive`; `synth::SecondOscillator` four new fields, `sync`, `envelope`,
  `envelope_cents` and `lfo`; and `synth::ControlParameter` two new variants,
  `Osc2PitchCents` and `Osc2LfoDepth`. Struct literals need the fields, or
  `..Default::default()`, and exhaustive matches the variants.

- `synth::Synthwave` has four new public fields, `pulse_width`, `pulse_width_lfo`,
  `osc2` and `sub`, and `synth::ControlParameter` four new variants; struct
  literals need them, or `..Synthwave::default()`, and exhaustive matches need the
  variants.

- `MixerConfig::queue` now bounds every accepted command until it applies or is
  refused, future `at` commands included, so a command is never accepted and then
  left unreceived for a render (which made its start depend on the block size).
  Beyond the bound a command returns `LimitExceeded`; a music request is then
  refused at submission rather than quantized late. Commands due on the same
  frame apply in submission order also when `now()` and a passed `at()` frame
  meet. The equal-power fade curve no longer passes its endpoints by a rounding
  error on hour-long fades.

- `synth::RenderOptions` has a new public field, `periodic_loops`; struct literals
  need it, or `..RenderOptions::default()`.

- `synth::Instrument` has a new public field, `stages`; struct literals need it, or
  `..Instrument::default()`.

### Added

- FM release gate (#148): checksums of every FM preset at 44.1 and 48 kHz, mono and
  stereo, and of a generated DX7 bank; a prepared FM stream through the mixer
  matches the offline render for blocks of 1 to 4096 frames; every algorithm at its
  most extreme settings, and seeded random patches, stay finite and within the
  documented level bound; voice stealing under held-note controls allocates
  nothing. `benches/engine.rs` gains four-operator cases and two-operator
  oversampling, and `docs/fm-voice.md` records the measured cost on named hardware
  and what is not emulated. `examples/fm_listening.rs` renders the listening set:
  every preset, the FM sound-effect kinds and the voices of a DX7 file. No sample
  changes.

- Instrument presets (#126): `preset=NAME` on an `instrument` line starts from one of
  twelve chiptune and synthwave instruments, and the line's other keys replace only
  the preset's keys of the same name. `synth::INSTRUMENT_PRESETS` and
  `Instrument::preset` give them in code. `docs/instrument-presets.md` prints every
  preset's keys with what to change first and its measured loudness and brightness;
  `examples/instrument_presets.rs` renders each one.

- Multisample sampler instruments (#130): a `sampler NAME` … `end` score block
  whose `zone` lines map recordings to key and velocity ranges, with a root note,
  tuning, gain, pan, start and end frames, a sustain loop with an equal-gain
  crossfade and a choke group. Round robin plays alternative takes in turn or as
  seeded draws, and one-shot samplers ignore note-offs. Notes are resampled with the
  mixer's 16-tap windowed-sinc filter, now shared by both. The audio comes from a
  `synth::SampleBank` of `synth::SampleData` passed to the new
  `synth::Score::parse_with`; `Sampler`, `SamplerZone`, `SampleLoop`, `RoundRobin`
  and `Instrument::sampler` build the same instruments in code. Chords accept
  sampler instruments. See `docs/sampler.md`.

- Drum-machine kits and pieces (#131): `kit=analog` (deeper kick and toms,
  softly saturated sine tones, hats leaning on the metal bank) and `kit=digital` (held at
  25 kHz and quantized to 8 bits), and the pieces `low-tom`, `high-tom`,
  `rimshot`, `cowbell`, `clave`, `ride` and `shaker`. `drum-colour` (0..=100,
  typed `Drum::colour`) moves the noise band two octaves either way. Existing
  kits and pieces render the same bytes. `docs/drum-kits.md` lists every kit,
  piece and control; `examples/drum_machines.rs` renders a groove per kit.

- A string-machine voice (#132): `strings=CELLO,VIOLA,VIOLIN` replaces a
  synthwave voice's first oscillator with phase-locked 16-, 8- and 4-foot saw
  registers, and `ensemble=0..=100` adds a built-in three-phase ensemble that
  reads each register's earlier phase instead of a delay line. Typed as
  `synth::StringMachine`, with `Instrument::strings` for the classic slow pad.
  Existing scores render the same bytes. `docs/string-machine.md` documents the
  design, the rendered examples and the measurements.

- An ensemble effect (#132): `mixer::effects::Effect::Ensemble`, the three-phase
  string-machine chorus. Three taps per channel a third of a cycle apart, each
  modulated by a slow sweep and a fast vibrato, average so their pitch wobble
  cancels into a shimmer; the right channel runs a sixth of a cycle on for
  width. `docs/ensemble.md` documents the design and tests.

- Morphing wavetables (#133): `table=basic|pulse|HEX/...` replaces a synthwave
  voice's first oscillator with up to 64 single-cycle frames, scanned by a
  position (`table-pos`) with its own envelope (`table-env`, `table-adsr`), LFO
  (`lfo-table`) and the `table-position` and `table-lfo-depth` controls. Frames
  crossfade linearly; every read is band-limited by per-octave tables that
  crossfade with pitch, so no harmonic above Nyquist is read. Typed as
  `synth::MorphTable` and `synth::TableFrames`. Existing scores render the same
  bytes. `docs/wavetable-morph.md` documents the design and measurements.

- Hard sync and a ladder filter (#127): `osc2-sync=on` restarts the second
  oscillator at each cycle of the first, with PolyBLEP-corrected resets; its
  pitch moves by its own envelope (`osc2-env`, `osc2-adsr`), LFO (`lfo-osc2`)
  and the `osc2-pitch-cents` and `osc2-lfo-depth` controls. `filter=ladder` is a
  24 dB/octave low-pass with passband-compensated, saturating feedback that
  self-oscillates boundedly at the top of its Q range, with `drive` (0..=24 dB).
  Existing scores render the same bytes. `docs/sync-ladder.md` documents the
  design and measurements.

- Synthwave oscillators (#121): pulse width (`pw`) with its own LFO (`lfo-pw`),
  which holds near its falling edge and is slew-limited elsewhere, so every edge
  keeps its PolyBLEP correction through width and pitch jumps; a second
  oscillator per unison
  layer (`osc2`, with pitch, detune and level); and a square sub-oscillator one or
  two octaves down (`sub`, `sub-level`). Width and levels are also synth controls.
  Existing scores render the same bytes. `docs/synthwave-oscillators.md`
  documents the design and measurements.

- Convolution (#72): `Effect::Convolution` convolves a bus with an impulse
  response prepared by `MixerHandle::add_impulse` (mono or one per channel, up to
  4 s at the mixer rate), with no latency (direct head, 256-tap overlap-save
  partitions) and automatable mix and wet gain. `docs/convolution.md` documents
  the design, precision and cost.

- Multiband compression and mid/side (#135): `Effect::Multiband` (two to four
  bands on fourth-order Linkwitz-Riley crossovers that sum to a flat magnitude,
  with a compressor and gain per band, all automatable), and the stereo stages
  `Effect::MidSide` (encode/decode), `Effect::Channels` (limit the following
  effects to mid or side) and `Effect::Width`. `docs/multiband-mid-side.md`
  documents the design, tolerances and cost.

- Multi-stage envelopes (#73): `env=ms:level,...` (up to eight linear stages) and
  `release=ms` on melodic instruments, and `Instrument::stages`
  (`EnvelopeStages`, `EnvelopeStage`, `MAX_ENVELOPE_STAGES`) in the API. A note
  starts the first stage from its voice's level (silence for a free voice or a
  pooled wavetable note), holds the last stage's level and releases from
  wherever note-off finds it. Instruments without stages render as
  before.

- Passive bus taps (#120): `Mixer::render_with_taps` renders like `render` and
  captures any bus, the master included, before or after its fader (`TapPoint`)
  into caller-owned buffers aligned with the output, for offline stems. Taps
  only read: the output, effects, sidechain keys, mute/solo and routing are those
  of a plain render, bit for bit, in any block size, and rendering allocates
  nothing. `docs/bus-routing.md` documents the placement.

- Continuous bus pan and send gain (#119): `MixerHandle::set_bus_pan` and
  `set_send_gain` (and their `Commands` forms for `handle.at(frame)`) ramp a named
  bus's pan and an existing send's gain with the bus-gain fade curves, inside the
  active routing graph: no graph rebuild, insert history, taps and mute/solo kept.
  A command that finds no such bus or send when it applies reports the new
  `MixerEvent::RoutingControlRejected`. `docs/bus-routing.md` documents the
  timing, ordering and rejection rules.

- Periodic loop laps (#136): with `RenderOptions::periodic_loops`, the synth saves
  the whole state of every voice on the first return to the loop point and restores
  it on every later one, with the LFOs replaying the first repeat's clock. Every
  repeat then renders the same samples as the first, free-running oscillator, FM
  and LFO phases, long tails, attacks from a previous level and voice stealing
  included, so a repeat exported as a game loop wraps as the song plays on. The
  render is unchanged up to the second return, and the default keeps every render
  unchanged; the synth documentation lists what repeats without the option.

- Bus gate and expander (#123): `Effect::Gate(Gate)`, keyed from its own input or
  another named bus like the compressor. A peak detector that rises at once and
  falls with a 10 ms time constant opens the gate above `threshold_db`, keeps it open down to
  `hysteresis_db` below, holds for `hold_ms`, then closes into a downward expander
  (`ratio` 1–100, floor `range_db`) with exponential attack and release. Every
  setting ramps; a key bus with `output: None` and no sends keys without being
  heard.
  `docs/gate.md` records the design, measurements, cost and the listening fixtures
  (gated-reverb snare, hi-hat-keyed pad).

- Parametric bus EQ (#70): `Effect::Eq(EqBand)` with `EqShape::{Peaking,
  LowShelf, HighShelf}`, one band per chain slot. The audio-EQ-cookbook responses
  of `Audio::filter`, run by a state-variable section whose frequency (10 Hz to
  0.45 × the rate), `q` (0.1–18 for a bell, 0.1–1 for a shelf) and gain (±24 dB)
  follow the slot's per-sample ramps without diverging. Changes faster than the
  band's response release some stored energy, like an analog EQ: in the 48 kHz
  linear-ramp test grid, transients reach at most 2.18 times the documented
  steady reference (1.69 for 50 ms ramps). Static bands
  match offline filtering within 1e-5 at the tested settings; 0 dB is transparent.
  The shape is fixed at installation. `docs/parametric-eq.md` records the design,
  tolerances, per-band cost and the listening fixtures.

- Resonant bus filters (#129): `Effect::Resonant(ResonantFilter)` with
  `ResonantMode::{LowPass, HighPass, BandPass}` and `FilterSlope::{Db12, Db24}`.
  Topology-preserving state-variable sections whose cutoff (10 Hz to 0.45 × the
  rate) and `q` (0.5–20) follow the slot's per-sample ramps. Changes faster than
  the filter's response release some stored energy, like an analog filter: in the
  48 kHz linear-ramp test grid, transients reach at most 2.45 times the documented
  steady reference (2.09 for 50 ms sweeps); for low- and high-pass the
  gain at the cutoff is `q` at either slope, and a band-pass keeps unity gain at
  its centre. Mode and
  slope are fixed at installation. `docs/resonant-filters.md` records the design,
  tolerances and the listening fixture.

## 0.9.0 — 2026-12-04

### Changed

- `mixer::effects::Saturation` has a new public field, `oversample`; struct
  literals need it, or `..Default::default()`.

### Added

- Oversampled saturation (#71): `Saturation::oversample` takes 1 (default, the
  previous output), 2 or 4. The curve then runs between linear-phase
  windowed-sinc filters prepared with the chain, and the whole effect, dry path
  included, is delayed by `SATURATION_OVERSAMPLE_LATENCY` (40 frames), reported by
  `Saturation::latency_frames`. An update cannot change the factor. Alias power on
  a hard-driven 11 kHz sine falls from −9 dB to −18 dB at 2x and −50 dB at 4x;
  `docs/saturation-oversampling.md` records the method, costs and fixtures.

- A plucked-string voice (#134): `pluck=on` and the `pluck-*` keys, or
  `Instrument::pluck` with `synth::Pluck`. A Karplus–Strong string with a seeded,
  velocity-brightened burst, pick position, decay at a reference pitch with pitch
  tracking, tone, release, pan, voices, and mono legato with in-tune glides. Pitch
  is within 1 cent from E1 to C7; the delay lines are allocated when the synth is
  prepared. `examples/guitar_study.rs` adds the engine voice to the listening
  fixtures.

## 0.8.0 — 2026-12-02

### Added

- `Audio::onsets` (#76) finds onsets from the rise of the log-compressed
  spectrum, each with its strength, its analysis frame and a place in the input
  refined to blocks of `hop / 8` frames; a click is placed on its own frame.
  `Onsets::tempo` proposes tempo candidates from the autocorrelation of the onset
  strength, each refined against the onsets and given its share of onset strength
  on the grid, its share of beats with an onset and their product as confidence.
  Half and double time are tried and marked; silence and too few onsets are
  explicit states with no candidate. Bounded by `MAX_ONSET_FRAMES`,
  `MAX_ONSET_WORK` and `MAX_TEMPO_WORK`. `docs/sound-measurements.md` records the
  synthetic evaluation, its errors and its failure modes.

- `Audio::spectral_overlap` (#125) shows where two aligned signals carry energy in
  the same band at the same time: per Hann-windowed frame and per band, 24 by
  default from 40 Hz to 16 kHz equally spaced in ERB number, each signal's level
  where the band is active within a floor of its loudest band, and the lower
  energy over the higher where both are. `SpectralOverlap::summary` gives per band
  the frames active in each and in both, the mean overlap and an energy-weighted
  one over a range. On the mid signal or one channel; bounded by
  `MAX_OVERLAP_CELLS` and `MAX_OVERLAP_WORK`. An indicator of where to listen for
  a clash, documented as such, not a masking model.

## 0.7.0 — 2026-11-29

### Added

- `Audio::envelope` follows a sound's amplitude, as peak or RMS per window over one
  channel or all, and `Envelope` reads its attack (fraction to fraction of the
  peak), decay (a drop in dB from the peak) and release tail (from a gate-off frame
  until it stays below a floor). Times come in frames and seconds with the settings
  they were measured with, `None` when a threshold is never crossed, and the same on
  every host (#161). See `docs/sound-measurements.md`.
- `Audio::spectral_timeline` measures the spectral centroid (amplitude-weighted
  mean frequency, Hz) and spectral flux (change of the spectrum's shape since the
  previous frame, 0 to 1) per analysis frame, over one channel or all, with silent
  frames left unmeasured and `SpectralTimeline::summary` over a range of input
  frames (#124).
- `Audio::pitch_track` estimates the pitch of one voice by the YIN method: per
  analysis frame a voiced, unvoiced or silent state, the pitch of voiced frames
  only, a confidence, and the best other period (the other octave, when it is
  ambiguous), with optional median smoothing and `PitchTrack::median_frequency`
  (#77). The guide records its accuracy on generated fixtures and its limits on
  chords and mixes.
- `Audio::harmonic_energy` gives the shares of spectral energy within a band
  around each harmonic of a fundamental (supplied, or from a pitch track) and
  elsewhere, over a range of input frames, with the bands, frames and options it
  measured with: an indicator of aliasing or bell-like partials, not a verdict
  (#162).

## 0.6.2 — 2026-11-27

### Changed

- Procedural voices are less hissy (owner listening, 2026-11-20: a "ts" and puffs
  of air). Breath and fricative gestures of formant voices are set 10–15 dB below
  their vowels instead of at the same level (`RENDER_VERSION` 2); in the `voices`
  example fixtures the rendered gestures measure about 10 to 21 dB below the vowel
  after them (RMS). The text
  planner opens fewer syllables with plosives and fricatives: plosive 1/4,
  fricative 1/8, breath 1/8, none 1/2 (`PLANNER_VERSION` 2). Robot rendering and all
  APIs are unchanged. Formant renders whose breath or fricative gestures rise
  above their new, lower targets give new samples, while held vowels render as
  before; a text plan changes wherever one of
  its syllables draws a different onset.

## 0.6.1 — 2026-11-27

### Changed

- `read_dx7` reads the DX7 file variants that DX7 editors load (#158). It splits a
  file into system-exclusive messages and reads every voice and bank message, so two
  banks saved together give 64 voices with unique names. A voice or bank whose byte
  count disagrees with its data bytes (as the `10 00` many old editors wrote for a
  bank), bytes outside any message and messages of other data, such as TX802
  performances, now read with a warning instead of failing. Files it already
  accepted read exactly as before. A message cut short is still a `DecodeError`.

### Added

- `read_dx7_raw_bank` and `DX7_RAW_BANK_BYTES`: a 32-voice bank saved without its
  message wrapper (4096 bytes, no header or checksum). `examples/dx7_import.rs` reads
  such files with `--raw`, reads files of several messages, and reads at most
  1 MiB.

## 0.6.0 — 2026-11-20

Procedural voices, and the six-operator FM synthesizer developed since 0.5.1.

### Added

- Procedural voices (#43–#51): the optional `voice` feature (enables `synth`, not
  `mixer`) adds `audiobox::voice`. Robot dialogue blips from any synthesizer
  waveform; formant voices from a smooth glottal-like or sawtooth source through a
  four-formant cascade with aspiration, frication and five vowel targets; seeded
  jitter, shimmer and vibrato. `VoiceProfile` has units and ranges for every field,
  a versioned `key=value` text form that round-trips bit for bit with positioned
  errors, and five presets (`robot`, `small-creature`, `large-creature`,
  `soft-rounded`, `airy-breathy`) that differ in excitation, resonance, breath and
  envelope, with pitch separate from resonance. `plan_gibberish` turns dialogue text
  into invented syllables with rigid or seeded expressive delivery, punctuation
  contours and pauses, and phrase/word/syllable markers with UTF-8 byte spans and
  source frames; Spanish `¿ ¡`, accents, combining marks, emoji and CJK follow fixed
  tables. `PreparedUtterance::from_notes` renders explicitly timed `VocalNote`s
  with legato, onsets and velocity for melodies and harmony. Preparation validates
  against stable error codes and `VoiceLimits`; `VoiceSynth` renders into caller
  buffers without allocating, identically in any chunking and on every platform,
  and is a mixer `Stream` with `mixer`. With `events`, `Sources::insert_voice`
  names a prepared line. `docs/voice.md` holds the contract, DSP design and
  measurements; `docs/voice-human-like-study.md` the human-like timbre study (#118).
  Examples: `voices`, `voice_music`, `voice_dialogue`, `voice_bench`.

- FM presets (#147): eleven original starting patches (`epiano`, `epiano-soft`,
  `bell`, `marimba`, `brass`, `bass-round`, `bass-hard`, `organ`, `clav`,
  `strings`, `metal`). `preset=NAME` on an `fm` line starts from one and every
  other key in the block overrides only what it names; `FmPatch::preset` and
  `FM_PRESETS` give them in code. `docs/fm-presets.md` explains how each is built,
  what to change first and how to read an FM patch, with measured level and
  brightness. `examples/fm_presets.rs` renders each one.

- FM sound effects (#146): `sfx::FmEffect` renders one note of any FM patch as an
  effect, with a note, velocity, gate time, pitch slide and volume, in mono or
  stereo, cut with a fade at `sfx::MAX_DURATION`. It reads and writes text (a line
  of `key=value` pairs and an `fm` block) with positioned errors, and
  `FmEffect::preset` draws `FmPreset::Laser`, `MetalHit`, `Chime` or `Alarm` from a
  seed. Existing `Effect`s and presets are unchanged.

- FM held-note controls (#143): `ControlParameter::FmOperator1Level` to
  `FmOperator6Level` (`op1-level` … `op6-level`), `FmFeedback` (`feedback`),
  `FmLfoPitchDepth` (`lfo-pitch`) and `FmLfoAmplitudeDepth` (`lfo-amp`) ramp an
  operator's level, the feedback and the LFO depths on held notes without
  retriggering envelopes or phases. Levels stay in patch units and keep each
  note's velocity and keyboard scaling. Controls on a switched-off operator, on
  an LFO depth the patch leaves at zero, or on another kind of instrument fail at
  preparation.

- DX7 voice data (#145): `synth::read_dx7` reads a single voice (163 bytes) or a
  32-voice bank (4104 bytes) into `FmPatch`es with sanitized, unique names and the
  original name beside each; `write_dx7_voice` and `write_dx7_bank` write them
  back. A wrong checksum and out-of-range parameter bytes are accepted with
  warnings; a wrong size, header or terminator is an error. The writer refuses,
  by name, engine extensions the format cannot hold. No patch data ships with the
  crate. `examples/dx7_import.rs` prints a file as patch text.

- FM aliasing policy (#144): `oversample=2` on an `fm` line runs the operators at
  twice the sample rate and filters the result down with a 49-tap half-band
  filter, removing the folded partials of bright patches on high notes at about
  twice the cost and `FM_OVERSAMPLE_DELAY` (12) frames of delay. It is off by
  default, so existing FM patches keep their samples. `docs/fm-aliasing.md`
  records the measurements across patches, notes and rates, the options compared
  and the reasons; `examples/fm_aliasing.rs` reproduces the table. `Fm` gains the
  public field `oversample`.

- FM LFO (#142): one LFO per voice with triangle, saw down, saw up, square, sine
  and seeded sample-and-hold waves, a delay, key sync or a free-running clock, and
  an optional tempo-synced rate (`beats`). `pitch` and `pitch-sensitivity` set
  vibrato for the voice; `amp` and each operator's `amp-sensitivity` set tremolo,
  which changes the tone when it acts on a modulator. Every key of the FM patch
  format is now rendered; patches without LFO depth keep their samples.

- FM velocity and keyboard response (#141): each operator's `velocity`
  sensitivity turns note velocity into a level offset, so modulators brighten the
  tone on harder notes; `scaling` and `curves` offset an operator's level by
  distance from a break point with the four DX7 curves; `rate-scaling` runs
  envelopes faster on higher notes. All three are fixed at note-on from the
  authored pitch plus `transpose`, and a legato note keeps those of the note that
  attacked. Patches that leave them at their defaults keep their samples.

- FM instruments (#122, #139, #128, #140): a score takes `fm NAME` … `end` blocks
  and `Synth` renders six sine operators through the 32 algorithms, with feedback
  (including the loops through several operators), rate/level operator envelopes,
  a pitch envelope, ratio and fixed frequencies, detune, key sync, transpose,
  voices, chords, unison, pan, glide and legato. Rendering allocates nothing and is
  independent of chunk size. Held-note expression, pan and pitch controls apply.
  Velocity sensitivity, keyboard scaling and the LFO are rejected with a named
  error until #141 and #142. `Instrument` gains the public field `fm` and the
  constructor `Instrument::fm`; code that builds `Instrument` with a struct literal
  needs `..Default::default()`. Existing scores keep their samples.
  `examples/fm_voices.rs` renders four patches.

- FM voice contract (#138): `synth::Fm`, `FmOperator`, `FmPatch` and related types
  describe a six-operator, DX7-class voice in the instrument's own units, with the
  32 algorithm routings (`FmRouting`), range validation and a multi-line `fm NAME`
  … `end` text form that parses with positioned errors and prints back to an equal
  patch. Nothing renders FM yet and scores do not accept `fm` blocks; existing
  scores and samples are unchanged. `docs/fm-voice.md` fixes the conversion curves,
  limits and implementation slices; their Apache-2.0 source is credited in
  `src/synth/NOTICE-FM.md`.

## 0.5.1 — 2026-10-26

### Fixed

- Keep integration tests, encoded audio/PCM references and generators out of the
  published crate. They remain in Git and continue to run in repository CI.
  Library unit tests are self-contained, so the unpacked crate supports tests
  without downloading fixtures. Sources, examples, guides and all licenses stay
  included; development-data links point to the versioned repository.
- Check the actual distribution archive and a 1 MiB compressed budget in CI,
  including all-feature library/doctest and target checks from the unpacked crate.
  Audio APIs and production DSP are unchanged.

## 0.5.0 — 2026-10-26

### Added

- Ogg Opus import (#30): SILK, CELT and hybrid packet decoding, mapping families
  0/1 and 1–8 output channels at 48 kHz. Whole and incremental decoding apply
  pre-skip, final granule trim, header gain and channel mapping; replay seeks
  equal whole decoding and allocate/free nothing. Preparation and packet limits
  bound memory independently of duration. Independent float libopus fixtures,
  RFC 8251 vectors, malformed input and allocator controls verify the decoder.
  No encoder, FFI or Cargo dependency is added; source MIT/BSD notices are retained.

- Ogg Vorbis I import (#21), whole and incremental with sample-exact replay seeks:
  1–8 channels, floor 0/1, residue 0/1/2, block switching and granule trimming.
  Page CRC/lacing/sequence checks and preparation budgets bound decoding;
  reads/seeks/rewinds reuse storage. Independent libvorbisfile/FFmpeg fixtures,
  malformed-input and native/MSRV/WASI allocation controls cover the decoder.
  Adapted packet DSP source/license provenance is retained. Encoding and
  chained/multiplexed Ogg links remain explicitly unsupported.

- Opt-in bounded virtual voices and distance culling (#22): up to 4096 logical
  sources retain their playback clocks inside a smaller physical budget. Priority,
  prepared source peaks, gain ramps and distance drive deterministic selection;
  memory promotion rebuilds filter/loop history, and stateful streams consume and
  discard. `VoiceState::Virtual` and physical/virtual counts expose the state.
  `Play::resampling` adds explicit Linear interpolation beside default sinc, with
  a documented aliasing tradeoff. Native/WASI fixtures, allocation controls, the
  `virtual_voices` example and on-demand release benchmarks cover the feature.

- Bounded numerical render-review primitives for Studio (#86): per-channel
  `dc_means`, frame-exact `threshold_silence`, Pearson `stereo_measurements` with
  mid/side mean-square energy, and explicit `measure_boundaries`/loop-seam steps.
  Borrowed-slice DC/stereo functions avoid PCM copies. Units, no-result states,
  finite-input checks, output limits and report-only numerical tolerances are
  documented; native/MSRV/WASI controls and `render_measurements` cover the APIs.
  Measurements retain headroom and do not classify audibility or repair audio.

- MP3 export reproducibility contract and 246-case comparison matrix (#100):
  separate source PCM, encoded-byte and decoded-PCM fingerprints cover mono/stereo,
  every encoder rate, representative bitrates, short/quiet inputs, tags/cover and
  adjacent-f32 quantizer decision neighbors. CI retains native/MSRV/WASI reports
  and compiler metadata. Arbitrary-input cross-host MP3 byte identity is not
  promised; Studio can select WAV/FLAC for that policy. Codec math is unchanged.

- Prepared group buses and shared effect sends (#69): `BusRouting` / `BusSend`
  replace named-bus main outputs and add pre/post-fader sends, stereo balance,
  mute and solo path selection. Audio and sidechain edges share cycle validation;
  scheduled graph edits are atomic, bounded and retired through event polling.
  Default flat PCM is retained; routing render allocates/frees nothing. Impulse,
  block-size, queue, pause and native/WASI controls, release benchmark data and
  the `group_sends` example document the new opt-in path for Studio.

- Scheduled held-note synth controls (#68): bounded `ControlEvent` plans for
  expression/pan and supported synthwave filter, pitch and LFO-depth parameters,
  with linear/geometric ramps and track/instrument or authored-note targeting.
  `prepare_controls`, `schedule_control`, `control_value` and result polling
  define validation, same-frame order, inactive targets and replay. Fill/reset/
  polling remain allocation-free, including cloned sources; legacy Score PCM is
  retained. Capability/clock/resource contracts, native/WASI controls and a
  `synth_controls` held-note sweep example cover the new opt-in path.

- Prepared synth timing (#67): `synth::TempoMap` maps absolute ticks with
  0.001-BPM precision, authored tempo changes and checked rational nearest-frame
  rounding shared with Music::Transport. `FrameScore` / `FrameNote` feed existing
  instruments through `Synth::from_frames` and `from_frames_stereo`, with bounded,
  allocation-free playback. Beat LFOs preserve integrated phase across tempo
  changes and tick macros follow the note-relative musical clock. Score text and
  legacy PCM remain unchanged. Fifteen-source timing/mixer controls, native/WASI
  hashes and the `prepared_synth` example cover the new path.

- Studio delivery contracts for 0.5 (#97, #99, #102, #103, #104): non-mutating
  `Audio::measure_deterministic` exposes normalization's LUFS/true-peak estimators
  for final validation; `mean_square` and `rms` expose linear signal measurements.
  `resampled_frame_index` shares the existing offline output-count policy for
  absolute body/tail boundaries. Spectrum units, Hann endpoints and short-window
  behavior are documented without changing existing values. Native/WASI delivery
  controls cover the new APIs, threshold decisions and seeded export round-trips.
- `ReadAudioOptions` and `read_audio_file_with_options` provide a separate encoded
  file-byte budget, checked both in metadata and during actual reads. The default
  `read_audio_file` now accepts regular files up to 512 MiB encoded; static
  nonregular files are rejected before open. Regular-file symlinks are supported
  under a documented stable-filesystem assumption. Decoded limits still apply.

- Opt-in offline true-peak limiting (#65): `Audio::limit_true_peak` and
  `TruePeakLimiterOptions`, 8x/64-tap detection, linked lookahead/release,
  a final reconstruction guard and an explicit safety/workspace budget.
  Frame count and alignment are retained; the sample-peak limiter is unchanged.
  Independent 16x Kaiser/FFmpeg checks, native/WASI hashes, benchmarks and
  a `true_peak_limiter` comparison example cover the new path.

- Opt-in seeded TPDF dither at final integer PCM quantization (#66), through
  `EncodeOptions::dither`, `pcm::encode_pcm_with_dither` and
  `stream::PcmEncoder::with_dither`. Per-channel streams preserve bytes across
  chunk sizes; WAV, AIFF, CAF, AU, raw PCM and FLAC share the same quantization.
  Float, G.711 and MP3 reject enabled dither; CAF uses signed 8-bit PCM.
  Dither remains off by default, preserving existing encoded bytes.

### Changed

- LUFS and true-peak normalization use deterministic filter/kernel preparation,
  logarithms and gain decisions (#64). `normalize_with_report` reports that path
  without decimal rounding; public report-only analysis retains its existing math
  and peak normalization retains its sample bits. PCM, reports and WAV/FLAC/MP3
  mastering fixtures are pinned separately across native targets and WASI.

### Fixed

- Pre-release Astra High review corrections: Vorbis chained coupling propagation,
  valid floor/residue packet exhaustion, floor-1 shared short/long geometry and
  quadratic lookup preparation. Seven independent libvorbisfile regression
  fixtures preserve the corrected behavior. Opus EOS trimming covers the entire
  final page as allowed by RFC 7845.

- Disconnected mixer controls retain finished voices in bounded retirement storage
  until final mixer destruction, avoiding source frees inside `render` (#22).

- MP3 gapless interoperability (#95): Info exports now use the explicit audiobox
  LAME-layout ID `LAMEabox1`, valid music/tag CRCs and at least two coded audio
  frames. Tested FFmpeg decodes recover the exact input frame count, including
  very short files, without consumer trimming. Tags/cover, the 246 existing decoded
  PCM fingerprints and DSP math are retained. Inputs of 32..=48 frames can get
  corrected final filter-tail samples. MP3 encoded bytes intentionally change; native/WASI,
  independent FFmpeg/FFprobe controls and before/after benchmarks cover the fix.

- FLAC encoder Rice candidate costs use 64-bit arithmetic, avoiding overflow and
  excessive output allocation for 32-bit samples on WebAssembly/32-bit hosts.
- LUFS normalization rejects measurement overflow rather than treating it as
  silence. Normalization/export contracts are documented in `docs/normalization.md`;
  the separate MP3 fixture contract (#100) is in `docs/mp3-export-contract.md`.

### Breaking

- Exhaustive `AudioFormat` matches must handle the decode-only `Vorbis` and `Opus` variants.

- Full `MixerConfig` literals need `virtual_voices`, full `Play` literals need
  `resampling`, or use `..Default::default()`. Exhaustive `VoiceState` matches
  must handle `Virtual` (#22).

- `read_audio_file` now rejects nonregular paths and encoded files over 512 MiB.
  Use `read_audio_file_with_options` to change the encoded-byte cap.
- Full `EncodeOptions` literals need `dither`, or `..Default::default()`.
- LUFS normalization requires a sample rate of at least 4000 Hz, keeping the
  K-weighting shelf below Nyquist; lower rates return `InvalidArgument`.

## 0.4.1 — 2026-10-25

### Added

- Opt-in per-note voices for wavetable instruments (#85): `voices=N` (1..=16) on a
  `wavetable=` instrument, or a wavetable `ChipInstrument` with
  `Synthwave { voices, ..Default::default() }`. Each note starts on its own voice at
  phase zero with a fresh attack, and the previous note finishes its release.
  Allocation and stealing follow the synthwave voices. Other synthwave settings and
  other chip sources are rejected with a diagnostic. Scores without `voices` render
  as before.
- A manual benchmark runner for release baselines (#78):
  `cargo bench --bench engine --all-features`. It covers codecs, analysis and DSP,
  synth and SFX, mixer callbacks, disk streaming and assets, natively and under
  WebAssembly. It reports phases, allocations and callback percentiles, and
  `--compare` checks whether outputs changed. `docs/performance.md` describes the
  protocol, profiling on each platform and the 0.4.0 baseline. The runner is not
  part of the published crate.

### Fixed

- FLAC decoding is about a third faster, and so are disk FLAC seeks, sustained disk
  reads and FLAC asset loads (a seek to the middle of 180 s: 201 ms instead of
  300 ms). The bit reader takes up to 32 bits at once instead of one, unary codes
  count leading zeros, and the MD5 check hashes whole blocks with unrolled rounds.
  MP3 decoding shares the bit reader and gains 2–6%, FLAC encoding 9%. Output,
  errors and MD5 checks are unchanged (#83).
- Mixer voices with 3D emitters render about three times faster: the direction gains
  are no longer copied per frame, their gains, norm and level are computed once per
  segment while unchanged, and `exp2(pitch / 12)` is reused while only Doppler
  changes the speed. Bursts of scheduled starts also gain about 12%. Output is
  unchanged, bit for bit (#80).
- Synthwave voices reuse their frequency and filter coefficient while the inputs
  hold still, and compute LFO phases in 64 bits when the product fits. A unison pad
  with a fixed filter renders about five times faster, and a mixed score about 22%
  faster. Output is unchanged, bit for bit (#81).
- `analyze::spectrogram` checks its input once and reuses one window and transform
  buffer for every column, instead of re-checking the remaining input and
  rebuilding the workspace per column. Its cost now grows linearly with the
  input: 180 s took 0.5 s instead of 32 s at FFT 2048 / hop 512 (#79). Columns,
  times, frequencies, errors and their order are unchanged, bit for bit.
- `Audio::true_peak_db` adds the four oversampling phases side by side away from
  the edges, without per-tap bounds checks: 2.2 times faster with the same
  result, bit for bit (#79).
- Whole-file FLAC decoding, and the asset loader through it, grows its PCM buffers
  by half at a time within decode limits instead of exactly per frame. Growth stops
  at a declared STREAMINFO length, which already bounded the stream, so such files
  end with an exactly sized output. At 180 s: 38 instead of 4,218 reallocations
  and 263 MB instead of 73 GB of requested bytes (#82). Decoded samples, errors and
  limits are unchanged.
- Whole-file MP3 decoding now grows PCM buffers geometrically within decode limits
  and trims gapless samples in place, avoiding per-frame exact growth and a second
  PCM allocation during trimming. Incremental decoding and decoded sample bits are
  unchanged.

## 0.4.0 — 2026-10-23

### Added

- Opt-in synthwave instruments: normalized/detuned stereo unison, per-voice
  resonant low/high/band-pass SVFs with independent envelopes/key tracking,
  free/beat-synced pitch/cutoff/amplitude/pan LFOs, mono glide and legato.
- Polyphonic chord groups (`{c e g}4`, typed `ChannelWriter::chord`), bounded
  deterministic voice stealing, full chord loop carries/ties, stereo offline
  and mixer-stream rendering, numerical/allocation/native/WASI regression tests,
  bass/pad/lead format examples and a `synthwave` WAV example.
- Optional `events` module: designer-editable named sounds, recorded/SFX/score
  source registration, seeded random/shuffle/sequence selection, gain/pitch ranges,
  bus/priority/loop/instance/repeat controls and per-trigger 2D/3D placement.
- Bounded event parsing with stable codes and line/character columns, preparation
  of every reference, transactional selection on queue errors, shared event limits,
  native/WASI replay hashes, and a `sound_events` WAV example.
- 3D point emitters and oriented/moving listeners, clamped inverse/linear/exponential
  distance models, bounded radial Doppler and scheduled, normalized movement ramps.
- Quad, 5.1 and 7.1 mixer output, all-channel bus effects/linked limiting, explicit
  stereo downmix and optional WAV extensible speaker masks (`wav_channel_mask`).
- Spatial routing/response/order/pause/voice-limit/allocation tests, native/WASI
  hashes and a `spatial_audio` orbit/flyby example with surround and stereo WAVs.
- Optional native `file-stream` feature: WAV/FLAC/MP3 reader threads with fixed
  encoded windows and PCM rings, prefill, generation-tagged asynchronous seeks,
  cancellation/lifetime handles, independent resident budgets and diagnostics.
- Recoverable `ErrorCode::Underrun` for mixer streams: silence with held source
  position, while output-time fades/stops continue. Disk loops run seeks on the
  reader and may have gaps. Callback read/seek paths allocate/free nothing.
- Disk/memory equality, seeking, loops, concurrency, malformed/late errors,
  unknown-length output limits and allocation tests, plus `stream_from_disk`.
- Opt-in tracker instruments: four-bit wavetables, volume/duty/arpeggio/fine-pitch
  macros with rational frame/tick clocks, hold/loop endings, NTSC period noise,
  low-rate unsigned PCM with text hex data, and optional four-bit gain/period pitch.
  Legacy score checksums stay unchanged. Rendering and reset allocate/free nothing.
- Tracker response, timing, PCM lifecycle, native/WASI checksum tests and a
  `tracker_instruments` example exporting separate voices and a combined phrase.
- Synthesized drum instruments in chiptune/electronic kits: kick, snare, closed/open
  hat, tom, clap and crash, with finite independent tone/noise envelopes, pitch
  sweeps, click and seed controls. Available in scores or as standalone offline hits.
- Per-note velocity (`c16!96`, `ChannelWriter::note_with_velocity`) defaults to 127;
  unsuffixed legacy scores retain their sample bits. Drum tails survive gate-off,
  retriggers replace them on their channel, and loop carries do not invent hits.
- Drum envelope/pitch/lifecycle/determinism tests, callback allocation/free checks,
  native/WASI checksum coverage and a `drum_kits` pattern example for both kits.
- Chorus, flanger, phaser, bitcrusher/sample-rate reduction and cubic soft saturation
  in the existing bus effect chains. Whole tracks use a dedicated music bus.
- Retained-phase LFO automation in Hz or explicit beat/BPM periods, bounded prepared
  modulation delays, fractional bit-depth blending, measured response/continuity and
  native/WASI checksum tests, and a `colour_effects` comparison WAV example.
- Bus effect chains (`mixer::effects`): first-order low/high-pass filters, hard-knee
  stereo-linked compression and sidechain ducking, fractional delay with beat times,
  and a comb/allpass reverb. Settings ramp per sample without resetting DSP state.
- Sample-scheduled chain edits, application-time sidechain dependency sorting and
  cycle rejection, paused DSP clocks, bounded control-thread chain reclamation,
  quantitative DSP/real-time/determinism tests and a `bus_effects` WAV example.
- Structured `Tags` in `EncodeOptions::tags` and `DecodeInfo::tags`, preserving the
  existing native metadata map. MP3 writes ID3v2.4 UTF-8 text/COMM/APIC, FLAC writes
  Vorbis comments and front-cover PICTURE blocks, and WAV INFO adds track/year/genre.
  JPEG/PNG cover bytes round-trip exactly; unsupported WAV fields are errors.
- Metadata byte/field bounds, UTF-8/size validation, tagged decode/seek tests,
  a `tag_audio` example and an optional independent Mutagen/FFmpeg verification script.
- Optional `music` module (enables `mixer`): fixed-tempo beat/bar transport,
  atomic track transitions and crossfades, one-shot cues, and synchronized intensity
  layers. Queued operations are quantized on audio-thread receipt, and group
  capacity failures preserve the previous track. Supports decoded sounds, streaming
  decoders and synthesized scores, with an `adaptive_music` example.
- Optional `assets` module: a single background file/byte loader with a bounded
  request queue, input/decode limits and one-shot polling/waiting handles returning
  shared `Arc<Audio>`. Available on native targets, independently of the mixer.
- `AudioCache`: a retained-data byte budget and LRU eviction that skips sounds
  still referenced by callers or voices. Cache admission is best effort during
  loading; an oversized sound or a pinned cache does not fail a successful decode.
  The standalone cache also supports WebAssembly.
- A `load_assets` example and asset-loading/cache documentation.

### Changed

- FFmpeg interoperability runs on releases and manual CI dispatches, leaving
  routine push/PR checks independent of FFmpeg installation.

### Breaking

- Full `Play` literals need `emitter`; `MixerConfig` needs `listener` and `spatial`;
  `EncodeOptions` needs `wav_channel_mask`. Defaults preserve existing behavior.
- Full struct literals for `Instrument` need `chip`, `drum` and `synthwave`; `Note`
  needs `velocity`. Constructors/defaults disable these sources and use velocity 127.
- Full struct literals for `EncodeOptions` and `DecodeInfo` need the new `tags`
  field, or `..Default::default()`. Existing `metadata` map callers keep their keys.

## 0.3.0

### Added

- Mixer voices have a playback rate and a pitch offset, set when they start and
  changed while they play with a ramp (`Play::rate`, `Play::pitch`,
  `MixerHandle::set_rate`, `set_pitch`), and seeded random variation of pitch and
  gain for repeated sounds (`Variation`, `MixerConfig::seed`, `MixerHandle::reseed`).
- Pause and resume mixer voices and buses, with optional fades (`pause`, `resume`,
  `pause_bus`, `resume_bus`); voices on a paused bus keep still, and others play on.
- Start a voice partway through its sound (`Play::start`), and read a voice's state
  and position without blocking (`MixerHandle::voice_status`).
- Instance limits per sound (`Play::instances`, `Instances`, `OverLimit`): a maximum
  number of voices at once with a policy for one more, and a minimum gap between
  starts. Refused starts report `MixerEvent::Limited`.
- Pan and distance fade from a 2D position relative to the listener
  (`Play::position`, `MixerHandle::set_position`, `Space2d`, `Distance`,
  `MixerConfig::space`).
- An optional look-ahead peak limiter on the master bus (`MixerConfig::limiter`,
  `MasterLimiter`), with its latency and gain reduction readable
  (`MixerHandle::latency`, `limiter_gain`). Off by default, so existing output is
  unchanged.

### Breaking

- `MixerEvent` is `#[non_exhaustive]` and gains `Limited`; a `match` on it needs a
  wildcard arm.

### Changed

- The offline transforms that render audio give the same samples on every platform,
  WebAssembly included: `pan`, `gain_db`, equal-power `fade`, `crossfade_to`,
  `filter`, `limit`, `resample`, `tempo`, `pitch`, `trim_silence`, peak `normalize`
  and `analyze::from_db` use the crate's own math. Results match the previous ones
  within about 1e-14 before rounding to `f32`. CI pins them with checksums on Linux,
  macOS, Windows and WebAssembly.
- The mixer's commands and finished voices travel through a bounded
  single-producer, single-consumer queue of the crate's own instead of std's
  channel, so `render`'s real-time guarantees rest only on documented std behavior.

## 0.2.1

### Changed

- Crate metadata for discovery: a description that covers game audio, `gamedev` and
  `synthesizer` keywords, the `multimedia::encoding`, `game-development` and `wasm`
  categories, and links to the website and docs.rs.
- A crate overview on the docs.rs front page, and feature badges on the `mixer`,
  `synth` and `sfx` items.
- The README's opening: what the crate does, badges, examples for files and games,
  and when to use it or another crate.

### Website

- A playground that generates sound effects from presets and seeds, with every
  parameter on a slider and its text form, and renders chiptune scores with errors at
  their line and column. Both run this crate through WebAssembly and export WAV.
- A dark theme, now the default, with a toggle that remembers the choice.
- Guide sections on incremental decoding and game audio, and the API reference with
  every feature.

## 0.2.0

Every addition keeps the crate free of dependencies and `unsafe`. New modules sit
behind optional features, so a project compiles only what it uses.

### Added

- `stream::Decoder`: incremental decoding of WAV, FLAC and MP3 held in memory, with
  seeking, bounded memory and allocation-free reads. Its output equals `decode`
  sample for sample.
- `synth` feature: an 8-bit style synthesizer with a text score format, offline and
  allocation-free incremental rendering, and deterministic output.
- `sfx` feature: a parametric sound-effect generator with a round-tripping text form
  and seeded presets.
- `mixer` feature: a real-time mixer for games with shared and streaming voices,
  buses, fades, loops, constant-power pan, resampling, a voice limit with priorities,
  sample-accurate scheduling, and an allocation-free, lock-free `render`.
- `ErrorCode::Syntax` for malformed text.

### Changed

- FLAC MD5 verification and MP3 decoding no longer allocate per frame. Decoded samples
  are unchanged.

## 0.1.0

First Rust release.

//! An 8-bit style synthesizer that renders text scores. Requires the `synth` feature.
//!
//! A [`Score`] holds up to eight channels. Legacy channels play one note at a time with an
//! [`Instrument`]: a pulse, triangle, sawtooth or noise [`Waveform`], an ADSR
//! [`Envelope`], a volume, and slide, vibrato, arpeggio and duty-sweep effects.
//! Render it offline with [`Score::render`], or chunk by chunk with [`Synth`].
//! [`Instrument::drum`] selects finite synthesized percussion in two [`DrumKit`]s.
//! [`Instrument::sampler`] plays recordings mapped across keys and velocities.
//! [`Instrument::synthwave`] adds bounded polyphony, unison, stereo spread, resonant
//! filters, LFOs and glide. [`Synth::new_stereo`] / [`Score::render_stereo`] preserve
//! stereo; existing constructors remain mono and legacy instruments retain their bits.
//!
//! For prepared fractional/changing tempo, [`TempoMap`] converts absolute ticks
//! once with checked rational nearest-frame rounding. [`FrameScore`] / [`FrameNote`]
//! use those positions through [`Synth::from_frames`] or its stereo counterpart.
//! This opt-in path keeps the Score syntax and its integer-tempo PCM unchanged.
//! Beat LFOs integrate the scheduled tempo clock without phase resets; tick macros
//! follow that clock relative to the note's start. Repeats/sections are expanded
//! by the caller, and a tie is one extended note. Multiple bounded sources align
//! through the existing mixer; no unrestricted Score channel expansion is needed.
//! [`Synth::prepare_controls`] adds opt-in, bounded source-frame value ramps on
//! supported parameters while retaining held-note DSP state. [`ControlParameter`]
//! defines capabilities/units; [`ControlTarget`] selects track/instrument or note.
//! Structural edits still belong in prepared instruments at note boundaries.
//!
//! ```
//! use audiobox::synth::Score;
//! let score: Score = "
//!     tempo 150
//!     instrument lead wave=pulse duty=25 adsr=5,60,70,40 vibrato=12,160,200
//!     instrument bass wave=triangle
//!     channel melody = @lead o5 l8 L [c e g >c< g e]2 c2
//!     channel bass   = @bass o3 l2 c g c1
//! ".parse()?;
//! let audio = score.render(44_100)?;
//! assert_eq!(audio.channels(), 1);
//! # Ok::<(), audiobox::Error>(())
//! ```
//!
//! # Score format
//!
//! A score is text, one directive per line. `;` starts a comment that runs to the
//! end of the line. Blank lines are ignored.
//!
//! | Directive | Meaning |
//! | --- | --- |
//! | `tempo 150` | Quarter notes per minute, 1..=999. Default 120. Once per score. |
//! | `ticks 48` | Time base: ticks per quarter note, 1..=960. Default 48. Once per score. |
//! | `instrument NAME key=value ...` | Defines an instrument. Keys are listed below. |
//! | `fm NAME ...` … `end` | Defines an [FM instrument](#fm-instruments) over several lines. |
//! | `sampler NAME ...` … `end` | Defines a [sampler](#sampler-instruments) over several lines. |
//! | `pattern NAME = ...` | Defines a named pattern of commands. |
//! | `channel NAME = ...` | Appends commands to a channel. Channels are created in order of first appearance. |
//!
//! Names use letters, digits, `_` and `-`. Repeating `pattern NAME =` or
//! `channel NAME =` continues the same pattern or channel, so long parts can
//! span several lines; a repeat may also open on one line and close on another.
//!
//! ## Instrument keys
//!
//! | Key | Value | Default |
//! | --- | --- | --- |
//! | `wave` | `pulse`, `triangle`, `saw` or `noise` | `pulse` |
//! | `duty` | `12.5`, `25`, `50` or `75`; a comma list starts a duty sweep from the first | `50` |
//! | `duty-step` | Milliseconds between duty-sweep steps; the last duty holds | `16` |
//! | `noise` | `long` (hiss) or `short` (metallic) | `long` |
//! | `adsr` | `attack,decay,sustain,release`: milliseconds, milliseconds, percent, milliseconds | `0,0,100,0` |
//! | `env` | Up to 8 `ms:level` stages (≤ 60000 ms, level percent); see [Multi-stage envelopes](#multi-stage-envelopes) | none |
//! | `release` | Release milliseconds alone, as the last `adsr` value | `0` |
//! | `volume` | 0..=15 | `15` |
//! | `slide` | Pitch slide from each note's start, in cents per second (signed) | `0` |
//! | `vibrato` | `depth,period[,delay]`: cents (≤ 1200), milliseconds, milliseconds | none |
//! | `arpeggio` | Up to 16 semitone offsets, cycled from each note's start, such as `0,4,7` | none |
//! | `arpeggio-step` | Milliseconds per arpeggio step | `16` |
//! | `drum` | `kick`, `snare`, `closed-hat`, `open-hat`, `low-tom`, `tom`, `high-tom`, `clap`, `crash`, `ride`, `rimshot`, `cowbell`, `clave`, `shaker` | none |
//! | `kit` | `chiptune`, `electronic`, `analog` or `digital`; requires `drum` | `electronic` |
//! | `drum-pitch` | Base Hz at C4, 20..=20000 | preset |
//! | `drum-tone` / `drum-noise` | Independent finite envelope lengths, 0..=10000 ms | preset |
//! | `drum-sweep` | Initial cents above the base (0..=4800), sweep milliseconds (0..=1000) | preset |
//! | `drum-mix` | Noise percentage, 0..=100; tone uses the complement | preset |
//! | `drum-click` | Separate 3 ms noise transient level, 0..=100 percent | preset |
//! | `drum-seed` | Fixed noise seed, 0..=4294967295 | `1` |
//! | `drum-colour` | Noise colour, 0..=100: the noise band two octaves down at 0, up at 100 | `50` |
//! | `pluck` | `on` selects a plucked string; see [Plucked strings](#plucked-strings) | none |
//! | `preset` | One of the [`INSTRUMENT_PRESETS`]; see [Instrument presets](#instrument-presets) | none |
//!
//! Drums allow `volume`, `kit` and `drum-*` keys; melodic waveform, ADSR and modulation
//! keys are rejected. Notes transpose pitched components relative to C4. Chiptune
//! kick/tom/snare use triangle tones and clocked 15-bit noise; electronic tones use
//! sines and filtered noise, with a six-oscillator metal bank for hats/cymbals.
//! The analog kit deepens and lengthens kicks and toms and softly saturates its
//! tones; the digital kit holds the electronic sounds at 25 kHz and quantizes
//! them to 8 bits (#131; see `docs/drum-kits.md`).
//! These are synthetic characters, not emulations of a particular console or
//! drum machine.
//!
//! ## Instrument presets
//!
//! `preset=NAME` starts an instrument from one of twelve built-in ones (#126),
//! wherever it stands on the line. Every other key on the line replaces the preset's
//! key of that name, and the preset's remaining keys stay. `env` replaces the
//! preset's attack, decay and sustain as it does for an `adsr`, and keeps its
//! release. An error is reported at the key of the line that causes it, or at the
//! preset's name when the line's keys conflict with the preset's.
//! `docs/instrument-presets.md` gives every preset's keys, what each
//! does and what to change first; [`Instrument::preset`] returns them in code.
//!
//! ```
//! use audiobox::synth::Score;
//! let score: Score = "
//!     instrument low  preset=bass cutoff=350 glide=40
//!     instrument high preset=pluck release=600
//!     channel a = @low o2 l8 [c c >c< g]2
//!     channel b = @high o4 l8 [c e g >c<]2
//! ".parse()?;
//! let stereo = score.render_stereo(48_000)?;
//! # Ok::<(), audiobox::Error>(())
//! ```
//!
//! ## Multi-stage envelopes
//!
//! `env=ms:level,...` replaces the attack, decay and sustain of `adsr` with up to
//! eight linear stages (#73). Each note starts the first stage from the level its
//! voice is at and moves to each stage's level over its milliseconds, so a
//! retrigger ramps from where the last note left off rather than jumping (unless
//! the first stage is 0 ms, which jumps). A fresh or free voice starts from
//! silence, and so does a pooled wavetable note, stolen voices included, as with
//! the ADSR. The last stage's level holds while the note is held: end at 0 for a
//! one-shot. Note-off in any stage releases linearly from the level reached over
//! the release, set by `release=ms` or the last `adsr` value; a release of 0 cuts
//! to silence. The other `adsr` values must keep their defaults. A legato note
//! continues the stages, like the ADSR.
//!
//! ```text
//! instrument swell wave=saw env=200:0,30:100,80:60,400:30 release=300
//! ```
//!
//! This holds silence for 200 ms (a delayed attack), rises to full level in 30 ms,
//! decays to 60% in 80 ms and to 30% in 400 ms, holds 30% and releases in 300 ms.
//! With `env=10:100,20:50 release=30` the stages render what `adsr=10,20,50,30`
//! does. Stages are fixed when the score is prepared, stored inline
//! ([`EnvelopeStages`], at most [`MAX_ENVELOPE_STAGES`]) and render without
//! allocation, identically in any chunking.
//!
//! | Capability | Stages |
//! | --- | --- |
//! | Amplitude of waveform, noise, synthwave and tracker voices | yes |
//! | Linear segments, 0..=60000 ms, 0..=100% | yes |
//! | Curved segments, loop points, sustain before the last stage | no |
//! | Filter envelope (`filter-adsr`), drums, FM, plucked strings | no: their own envelopes |
//! | Changing the stages of a playing score | no: prepare another score |
//!
//! ## Tracker instruments (opt-in)
//!
//! [`Instrument::chip`] selects a [`ChipInstrument`]. It is `None` by default, so
//! old scores retain their sample bits. All new keys opt in, even `quantize=none`.
//! New note triggers reset chip source phase, noise seed, PCM position and macro
//! age. Ties continue them; a note carried across `L` restarts them on the next lap.
//! Source clocks advance at zero gain. Gate/ADSR still apply to every chip source.
//!
//! | Key | Value | Default |
//! | --- | --- | --- |
//! | `wavetable` | 2..=256 hex nibbles, one unsigned four-bit value each | none |
//! | `sample` | 1..=65536 hex byte pairs, one unsigned PCM value each | none |
//! | `sample-bits` / `sample-rate` | PCM depth 2..=8 / original rate 100..=32000 Hz | `4` / `8000` |
//! | `sample-root` / `sample-loop` | PCM root MIDI note 0..=127 / `on` or `off` | `60` / `off` |
//! | `noise-period` | NTSC noise period-table index 0..=15; requires `wave=noise` | none |
//! | `macro-volume` | 1..=64 comma-separated values, 0..=15 | none |
//! | `macro-duty` | 0..=3 selects 12.5/25/50/75%; pulse only | none |
//! | `macro-arpeggio` | Relative offsets -48..=48 semitones | none |
//! | `macro-pitch` | Relative offsets -1200..=1200 cents | none |
//! | `macro-LANE-step` | `frames,COUNT,HZ` (both 1..=1000) or `ticks,COUNT` (1..=960) | `frames,1,60` |
//! | `macro-LANE-loop` | Zero-based start index, or `hold` | `hold` |
//! | `quantize` | `none`, `volume`, `ntsc-pulse`, `ntsc-triangle` | `none` |
//!
//! Macro lane names are `volume`, `duty`, `arpeggio` and `pitch`. Each lane has its
//! own interval. Index zero starts at the note's first sample. Frame clocks are
//! explicit simulation clocks, independent of callbacks; tick clocks follow score
//! tempo/TPQ. Steps occur at the first sample at or after the exact rational time,
//! with no cumulative rounding; note-relative tick steps can be one sample later
//! than globally floor-rounded score note positions. A looping lane plays its
//! prefix once, then repeats from its loop index. A held lane keeps its last value
//! through release. Legacy `arpeggio`/duty sweeps cannot duplicate the same lane.
//!
//! Wavetables map 0..15 to -1..+1 and loop once per note period; PCM maps its bit
//! range to -1..+1 and advances at `sample-rate * note-Hz / root-Hz`. PCM requires
//! one byte pair per value even at four bits (`000f`, not `0f`); values exceeding
//! the selected depth are errors. Non-looping PCM stops early at its data end and
//! clears the envelope. Whole-sample loops continue until gate/release ends. These
//! sources use sample-and-hold and 32.32 phase steps, with no anti-aliasing. Wave
//! frequency is limited to Nyquist; PCM playback ratios preserve relative pitch.
//! Extreme PCM increments saturate (one-shot) or wrap (looping) without overflow.
//! Custom sources are mutually exclusive; PCM/table sources reject wave/duty/noise
//! keys. Sample controls without data and macro controls without values are errors.
//!
//! Period noise bypasses note pitch and the legacy frequency*93 noise clock. It uses
//! [`NTSC_CLOCK`] / [`NTSC_NOISE_PERIODS`], with the same seeded 15-bit long (32767)
//! or short (93) register. Pitch modulation is rejected for fixed noise. In the
//! band-limited mode register output is averaged within each audio sample.
//! `quantize=volume` rounds the combined ADSR, instrument/channel volume, velocity
//! and volume-macro gain to one of 16 levels before the master gain. NTSC models
//! additionally round the final pitch to an 11-bit timer: pulse divider 16 and timer
//! 8..=2047, triangle divider 32 and timer 0..=2047. Frequencies outside these ranges
//! clamp to the nearest timer. Each model requires the matching waveform. These
//! are period models, not cycle-accurate hardware or a model of hardware mute rules.
//! See [NESdev noise](https://www.nesdev.org/wiki/APU_Noise),
//! [pulse](https://www.nesdev.org/wiki/APU_Pulse) and
//! [triangle](https://www.nesdev.org/wiki/APU_Triangle) for the hardware tables.
//!
//! ### Per-note wavetable voices (opt-in)
//!
//! A wavetable instrument normally plays every note of its channel on one voice,
//! like tracker hardware: a new note restarts the table from its first value at
//! whatever level the envelope had reached, and replaces the previous note's
//! release. Adding `voices=N` (1..=16) gives the channel a pool of `N` voices for
//! that instrument instead, using the synthwave allocator described below:
//!
//! - Each note starts on a free voice: the table from its first value (phase zero)
//!   and the ADSR from silence, at the note's own velocity. The previous note keeps
//!   its voice and plays its release independently, to its end.
//! - Without a free voice, the oldest releasing voice is taken, then the oldest
//!   held one. Its note is cut and the new note attacks from silence, which can
//!   click.
//! - Note-off, gates, ties, velocity, macros, quantization and loop carries apply
//!   per voice as on the single voice. Chords (`{c e g}`) are allowed up to `N`
//!   notes. Switching to an instrument without voices releases the held pooled
//!   notes and lets their tails finish.
//! - A note that starts while nothing else sounds renders exactly as on the
//!   single voice, so only overlapping notes change.
//!
//! Only wavetable sources take `voices`, and no other synthwave setting:
//! other synthwave keys, the waveform source with macros, PCM and period noise
//! are rejected with a diagnostic. In [`Instrument`] terms, set the wavetable
//! [`ChipInstrument`] and `synthwave: Some(Synthwave { voices, ..Default::default() })`.
//! This is per-note articulation for keyboard-like parts, not a model of an
//! acoustic instrument. Without `voices`, rendering is unchanged.
//!
//! ```
//! use audiobox::synth::Score;
//! let score: Score = "
//! instrument table wavetable=0123456789abcdefedcba98765432100 macro-arpeggio=0,7,12 macro-arpeggio-step=ticks,6 macro-arpeggio-loop=0
//! instrument pulse wave=pulse quantize=ntsc-pulse macro-duty=0,1,2,3 macro-duty-loop=0
//! instrument noise wave=noise noise=short noise-period=6 macro-volume=15,8,2,0
//! instrument pcm sample=00040a0f080300 sample-rate=4000 sample-loop=on sample-bits=4
//! channel a=@table o5 c4
//! channel b=@pulse o3 c4
//! channel c=@noise c4
//! channel d=@pcm o3 c4
//! ".parse()?;
//! let audio = score.render(48_000)?;
//! # Ok::<(), audiobox::Error>(())
//! ```
//!
//! ## FM instruments
//!
//! A multi-line `fm NAME` … `end` block is a six-operator FM voice ([`Fm`]): one
//! `op N` line per operator, optional `pitch` and `lfo` lines, and voice keys such
//! as `algorithm`, `feedback`, `voices`, `unison`, `pan`, `glide` and `legato` on
//! the first line. Values use the DX7's 0..=99 ranges. `docs/fm-voice.md` lists
//! every key, the 32 algorithms and the conversion curves. Velocity acts through
//! each operator's `velocity` sensitivity only. The `lfo` line adds vibrato for the
//! voice and tremolo per operator.
//!
//! ```
//! use audiobox::synth::Score;
//! let score = Score::parse("tempo 110
//! fm bell algorithm=2 feedback=3 voices=4
//!   op 1 ratio=1    rates=95,28,25,40 levels=99,0,0,0
//!   op 2 ratio=3,50 level=80 rates=95,38,30,45 levels=99,0,0,0
//! end
//! channel melody=@bell o5 l4 c e g {c e g}2")?;
//! let stereo = score.render_stereo(48_000)?;
//! assert_eq!(stereo.channels(), 2);
//! # Ok::<(), audiobox::Error>(())
//! ```
//!
//! ## Synthwave instruments (opt-in)
//!
//! Any synthwave key, or `synthwave=on`, enables [`Synthwave`]. Sources are saw,
//! pulse/square and triangle, always band-limited, independently of legacy aliasing.
//! Use `unison` (1..=8), `detune` (0..=100 cents), `spread` (0..=100 percent),
//! `pan` (-100..=100 percent), `voices` (1..=16, default 8), `glide` (0..=60000 ms)
//! and `legato=on|off`. Glide/legato require `voices=1`.
//!
//! `filter=lowpass|highpass|bandpass` selects a per-note [`VoiceFilter`]; `cutoff`
//! is Hz, `resonance` is Q*100, `keytrack` is percent relative to C4, `filter-adsr`
//! is a separate ADSR, and `filter-env` its peak cutoff offset in cents. See the
//! type's fields for bounds/defaults. Modulated cutoff clamps to 1..=0.45*sample-rate
//! Hz. LP/HP slopes are 12 dB/octave; band-pass peak is normalized to 1. Resonance
//! may exceed full scale; the amplitude ADSR follows the filter to bound its tail.
//!
//! `lfo-pitch`, `lfo-cutoff`, `lfo-amplitude` and `lfo-pan` accept `millihertz,depth`
//! or `beats,numerator,denominator,depth`. [`Lfo`] documents units/bounds. These sine
//! LFOs follow total output frames (including loops, unless
//! [`RenderOptions::periodic_loops`]) and reset only with the synth.
//!
//! Oscillators (#121): `pw` (5..=95) sets the width of every pulse oscillator of
//! the voice and `lfo-pw` sweeps it (depth 0..=45 points, the width staying within
//! 5..=95%); both need a pulse oscillator. `osc2=pulse|saw|triangle` adds a second
//! oscillator per unison layer, with `osc2-pitch` (-24..=24 semitones),
//! `osc2-detune` (-100..=100 cents) and `osc2-level` (0..=100 percent, default
//! 100). `sub=1|2` adds a square sub-oscillator that many octaves down, with
//! `sub-level` (0..=100, default 50). Both mix before the filter; see
//! [`SecondOscillator`], [`SubOscillator`] and `docs/synthwave-oscillators.md`.
//! Sync and ladder (#127): `osc2-sync=on` restarts the second oscillator at each
//! cycle of the first (band-limited resets); `osc2-env` (-4800..=4800 cents) with
//! `osc2-adsr`, `lfo-osc2` (depth 0..=2400 cents) and the `osc2-pitch-cents` and
//! `osc2-lfo-depth` controls move its pitch. `filter=ladder` is a four-pole
//! 24 dB/octave low-pass with saturating feedback that self-oscillates from Q 9.1,
//! and `drive` (0..=100, ladder only) adds up to 24 dB of input gain; see
//! `docs/sync-ladder.md`.
//! Morphing wavetables (#133): `table=basic|pulse|HEX/HEX/...` replaces the first
//! oscillator of every unison layer with frames scanned by a position:
//! `table-pos` (0..=100), plus `table-env` (-100..=100 points) with `table-adsr`
//! and `lfo-table` (depth 0..=100), or the `table-position` and
//! `table-lfo-depth` controls. Reads are band-limited per octave, crossfaded so
//! glides change brightness smoothly; see [`MorphTable`] and
//! `docs/wavetable-morph.md`.
//! String machine (#132): `strings=CELLO,VIOLA,VIOLIN` (each 0..=100) replaces
//! the first oscillator with phase-locked 16-, 8- and 4-foot saw registers, and
//! `ensemble` (0..=100) sets the wet mix of a built-in three-phase ensemble; see
//! [`StringMachine`], `Instrument::strings` and `docs/string-machine.md`.
//! Chip/drum sources cannot combine with synthwave, except that a wavetable takes
//! `voices` alone (see per-note wavetable voices above). Each note normalizes its unison
//! oscillators by count and uses fixed initial phases and linear stereo panning.
//!
//! Chords use `{c e g}4!90`, sharing length/gate/velocity. Only notes, accidentals
//! and local `>`/`<` shifts are allowed inside braces. Members must be distinct,
//! at most 16 and within the instrument's voice limit; each counts against the
//! score's note bound. `^` extends the entire group; `&` joins single notes only.
//! The typed equivalent is [`ChannelWriter::chord`].
//!
//! Idle slots are reused first, then oldest releasing, then oldest held voices,
//! ties by slot index. Stealing is immediate and can click. Lowering the limit on an
//! instrument change retires higher slots immediately. Legacy/synthwave switches
//! release the other path's held notes. Chord carries retrigger every held member
//! at the loop point. Mono legato preserves phase, filter state and both envelopes
//! across adjacent full-gate notes of the same instrument. Gaps/short gates retrigger;
//! glide moves between active-note pitches in cents over its prepared duration.
//!
//! ```
//! use audiobox::synth::Score;
//! let score = Score::parse("tempo 110
//! instrument bass wave=saw voices=1 glide=80 legato=on filter=lowpass cutoff=500
//! instrument pad wave=saw unison=5 detune=18 spread=90 adsr=120,150,70,300
//! instrument lead voices=1 glide=60 legato=on lfo-pitch=5000,12
//! channel bass=@bass o2 l8 [c c >c< g]2
//! channel pad=@pad {c e g}1
//! channel lead=@lead o5 l8 [c e g >c<]2")?;
//! let stereo = score.render_stereo(48_000)?;
//! assert_eq!(stereo.channels(), 2);
//! # Ok::<(), audiobox::Error>(())
//! ```
//!
//! ## Plucked strings
//!
//! `pluck=on` selects a [`Pluck`]: a Karplus–Strong string instead of the waveform
//! and ADSR, for guitar, plucked bass, harp or koto-like parts. A seeded noise burst,
//! one period long, circulates in a delay line tuned to the note, through a
//! linear-phase loop filter that damps the high partials faster than the
//! fundamental. Only `volume` combines with it; any other instrument key is
//! rejected, even at its default value.
//!
//! | Key | Value | Default |
//! | --- | --- | --- |
//! | `pluck-voices` | Voice slots, 1..=16, allocated like synthwave voices | `6` |
//! | `pluck-decay` | Milliseconds for the fundamental to fall 60 dB while held, at A2 (110 Hz), 10..=60000 | `4000` |
//! | `pluck-tracking` | Percent by which higher notes ring shorter: decay × (110 Hz / f)^(tracking/100), 0..=100 | `50` |
//! | `pluck-tone` | How long the high partials ring, 0..=100; low is dull, nylon-like | `60` |
//! | `pluck-brightness` | Brightness of the pluck at velocity 127, 0..=100; softer notes are darker | `70` |
//! | `pluck-position` | Pick position, percent of the string from the bridge, 0..=50; 0 leaves the burst unshaped | `12` |
//! | `pluck-release` | Milliseconds to fall 60 dB after note-off, 1..=10000 | `100` |
//! | `pluck-pan` | -100..=100 percent | `0` |
//! | `pluck-legato` | `on` continues the string on adjacent full-gate notes of the same instrument, without a new pluck; requires `pluck-voices=1` | `off` |
//! | `pluck-glide` | Slide time between legato notes, 0..=60000 ms; requires `pluck-legato=on` | `0` |
//! | `pluck-seed` | Excitation seed, 0..=4294967295; each note mixes in its index | `1` |
//!
//! - **Tuning.** The loop is one period long: the filter's fixed one-sample delay
//!   plus a delay line read by third-order Lagrange interpolation. With decays of a
//!   second or more, measured pitch is within 1 cent of the note from E1 to C7 at
//!   48 kHz. Heavy damping detunes slightly: high notes with very short decays and a
//!   dull tone play a few cents flat (about 2.4 cents at C7 with `pluck-decay=10
//!   pluck-tone=0`). Notes above a third of the sample rate play at that third.
//! - **Decay.** The loop gain makes the fundamental's 60 dB fall take the requested
//!   time, compensating the filter's loss at that frequency, and never exceeds 1.
//!   With a dull `pluck-tone` on high notes the filter alone can decay faster than
//!   requested. After note-off both the loop and an output envelope fall 60 dB per
//!   release time, so a release shorter than the period fades rather than cuts; the
//!   voice ends 1.5 release times later (−90 dB), the instrument's tail. A 5 Hz DC
//!   blocker on the output keeps an almost lossless loop from drifting.
//! - **Velocity** sets both level and the burst's brightness. The pick position is
//!   a comb around the burst's period that cancels the harmonics with a node there.
//! - **Legato** with `pluck-glide` slides the delay length in cents, so a slide stays
//!   in tune; without glide the pitch changes at once, like a hammer-on. A legato
//!   note keeps the level and brightness of the pluck that started the string; its
//!   own velocity is ignored. The delay lengthens by at most half a sample per
//!   sample, so a very fast or instant move down reaches its pitch over a few
//!   periods (about 4.5 ms for A4 to A3 at 48 kHz) instead of at once.
//! - **Cost and memory.** Each voice owns a delay line one period of the lowest
//!   plucked note on its channel, allocated when the synth is prepared; `fill` and
//!   `reset` allocate nothing. A pluck writes one period into the line at the voice's
//!   next sample; only the last trigger of a frame on a voice is excited, so a frame
//!   costs at most one period of work per voice. In the guitar study's phrase the voice costs about 1% of one desktop core
//!   at 48 kHz.
//! - Velocity, controls ([`ControlParameter::Expression`] and
//!   [`ControlParameter::Pan`]) and chords follow the synthwave rules. Inharmonic
//!   stretch, body resonance and amplifier models are not part of this voice.
//!
//! ```
//! use audiobox::synth::Score;
//! let score = Score::parse("tempo 120
//! instrument gtr pluck=on pluck-voices=3 pluck-decay=3000 pluck-brightness=80
//! instrument slide pluck=on pluck-voices=1 pluck-legato=on pluck-glide=250
//! channel chords=@gtr l2 o2 {e b >e} o2 {g >d g}
//! channel lead=@slide r1 o3 l2 d e")?;
//! let stereo = score.render_stereo(48_000)?;
//! assert_eq!(stereo.channels(), 2);
//! # Ok::<(), audiobox::Error>(())
//! ```
//!
//! ## Sampler instruments
//!
//! A multi-line `sampler NAME` … `end` block plays recordings ([`Sampler`]): one
//! `zone` line per recording, naming a [`SampleData`] of the [`SampleBank`] given
//! to [`Score::parse_with`]. A note plays one zone: among the zones whose keys and
//! velocities hold it, the first, or one chosen by `round-robin`. Overlapping zones
//! are alternatives, not layers. A note outside every zone is silent.
//! `docs/sampler.md` describes mapping a multisample set.
//!
//! | Key on the `sampler` line | Value | Default |
//! | --- | --- | --- |
//! | `voices` | Voices sounding at once on a channel, 1..=32 | `8` |
//! | `volume` | 0..=15 | `15` |
//! | `pan` | -100..=100 percent | `0` |
//! | `adsr` / `release` | As for instruments | `0,0,100,30` |
//! | `one-shot` | `on` ignores note-offs: every note plays its zone to the end, as a drum hit | `off` |
//! | `round-robin` | `off` plays the first matching zone; `cycle` the matching zones in turn on each channel; `random` a draw from `seed`, the channel and the note's index | `off` |
//! | `seed` | 0..=4294967295 | `1` |
//!
//! | Key on a `zone` line | Value | Default |
//! | --- | --- | --- |
//! | `sample` | A name in the bank; required | |
//! | `root` | The note the recording plays at its own pitch: `c4`, `f#2` or `f+2`, `eb3`, in octaves 0 to 9, or MIDI 0..=127 | `c4`, or the `key` |
//! | `keys` / `key` | `LOW..HIGH` notes written like `root`, or one note | every note |
//! | `velocity` | `LOW..HIGH`, 0..=127 | `0..127` |
//! | `tune` | -1200..=1200 cents; positive raises | `0` |
//! | `gain` | -60..=24 dB, at most one decimal | `0` |
//! | `pan` | -100..=100, added to the sampler's pan | `0` |
//! | `start` / `end` | First frame played, and the frame after the last | whole sample |
//! | `loop` | `START..END` frames repeated while the note sounds, END excluded | none |
//! | `crossfade` | Frames before the loop's end blended with those before its start, equal-gain, 0..=65536; at most the loop's length and the frames from the zone's `start` to the loop's | `0` |
//! | `cut` | Choke group, 1..=255: a note of the group fades the channel's sounding notes of the same group out over 5 ms, as a closed hat cuts an open one | none |
//!
//! - **Pitch.** A note plays its zone at 2^((note − root)/12 + tune/1200) times the
//!   recording's speed, resampled to the output rate with the mixer's 16-tap
//!   windowed-sinc filter. Playing exactly at the root and the recording's rate
//!   reads the samples unchanged. Up to eight times the speed the filter attenuates
//!   the partials that would alias; faster notes keep its 8× table and can alias.
//!   Speeds stop at 64.
//! - **Level.** Velocity, volume, the envelope and the controls
//!   [`ControlParameter::Expression`] and [`ControlParameter::Pan`] act as on other
//!   instruments; velocity also chooses among the zones. The zone's `gain` follows.
//!   A stereo recording keeps its two sides; a mono one plays on both. Pan lowers
//!   the opposite side only, so a centred stereo recording plays as recorded.
//! - **End.** A zone without a loop ends at its `end`, even while the note is held.
//!   A loop repeats through the release, and the interpolation filter reads across
//!   its jump. Unless the waveform runs on smoothly from the loop's end into its
//!   start, the jump clicks; a `crossfade` blends the frames before the end into
//!   those before the start and hides the seam. One-shot samplers take no loops.
//! - **Voices.** Notes take voices as synthwave notes do; a note beyond `voices` takes
//!   a sounding voice and cuts it. Notes of several samplers on one channel share
//!   its choke groups.
//! - **Memory and determinism.** Zones share the bank's audio, crossfades are blended
//!   as they are read and the interpolation tables are built with the synth, so `fill`
//!   and `reset` allocate nothing. Zones are chosen before rendering: the same score
//!   gives the same samples, in one pass or in chunks, on every platform.
//!
//! ```
//! use audiobox::Audio;
//! use audiobox::synth::{SampleBank, SampleData, Score, ScoreLimits};
//! // One second of a 220 Hz tone stands in for a recording.
//! let tone: Vec<f32> = (0..48_000)
//!     .map(|i| (i as f32 * 220.0 / 48_000.0 * std::f32::consts::TAU).sin() * 0.5)
//!     .collect();
//! let mut samples = SampleBank::new();
//! samples.insert("tone-a3", SampleData::new(&Audio::new(vec![tone], 48_000)?)?)?;
//! let score = Score::parse_with("tempo 100
//! sampler keys voices=4 adsr=5,0,100,200
//!   zone sample=tone-a3 root=a3 keys=c2..b4 loop=12000..36000 crossfade=2400
//! end
//! channel chords=@keys l2 o3 {c e g} {d f a}", &ScoreLimits::default(), &samples)?;
//! let stereo = score.render_stereo(48_000)?;
//! assert_eq!(stereo.channels(), 2);
//! # Ok::<(), audiobox::Error>(())
//! ```
//!
//! ## Commands
//!
//! Commands are written one after another; spaces between them are optional.
//!
//! | Command | Meaning |
//! | --- | --- |
//! | `c d e f g a b` | A note. Follow with `+` or `#` for sharp, `-` for flat, then an optional length. |
//! | `c16!96` | Per-note velocity 0..=127, independently of `v`. Omitted velocity is 127. Suffix follows the length/dots. |
//! | `r` | A rest, with an optional length. |
//! | length | `4` is a quarter, `8` an eighth, `3` a half-note triplet; dots add half: `4.`, `8..`. `%12` is 12 ticks. Without a number, the default length is used: `c.` dots it. |
//! | `^8` | Lengthens the previous note or rest. `c4^8` lasts a quarter and an eighth. |
//! | `&` | Ties two notes of the same pitch: `c4&c8`. |
//! | `o4` | Sets the octave, 0..=9. `o4 c` is middle C, `o4 a` is 440 Hz. Default 4. |
//! | `>` `<` | One octave up, one octave down. |
//! | `l8` | Default length, possibly dotted. Default `l4`. |
//! | `v12` | Channel volume, 0..=15. Default 15. |
//! | `q6` | Gate: the following notes sound for 6/8 of their length, then release. 1..=8, default 8. |
//! | `@NAME` | Selects an instrument. A channel needs one before its first note. |
//! | `[ ... ]3` | Repeats 3 times (default 2). In `[c d \| e]3`, the part after `\|` is skipped on the last time. |
//! | `$NAME` | Plays a pattern. Its octave, length, volume and instrument changes carry on after it. |
//! | `L` | The song's loop point. Channels that mark one must mark the same tick. |
//!
//! A length must be a whole number of ticks: at the default 48 ticks per quarter,
//! `64.` is rejected. Raise `ticks` for finer lengths.
//! Velocity is not persistent: `c!64 d` gives velocities 64 and 127. A tied
//! continuation cannot set velocity; it retains the first attack's velocity.
//!
//! The song's length is that of its longest channel, including trailing rests. When
//! it ends, every channel continues from the loop point, or from the start if there
//! is none. A note that sounds across the loop point restarts there.
//!
//! Chip and wavetable sources, drums, plucked strings, synthwave oscillators, and
//! FM operators with `key-sync` and LFOs with `sync` restart with every note.
//! Repeats of the loop render the same samples when, beyond that, every envelope,
//! tail, glide and voice allocation in them repeats too. Some state runs free instead, so each repeat starts it at a
//! different phase unless the loop holds a whole number of its cycles: legacy
//! `pulse`, `triangle`, `saw` and `noise` oscillators, FM operators without
//! `key-sync`, FM LFOs without `sync`, and synthwave LFOs. State can also carry over
//! from lap to lap: a tail or release longer than the remaining loop, an attack that
//! starts from the level the last note left, a glide from the last pitch, or which
//! voice a chord steals. A lap exported as a game loop then steps at its seam where
//! the song plays on smoothly. [`RenderOptions::periodic_loops`] makes every repeat
//! replay the first one exactly.
//!
//! ## Errors and limits
//!
//! [`Score::parse`] reports a [`ParseError`] with the line, the column and an
//! [`ErrorCode`](crate::ErrorCode): `Syntax` for malformed text, `InvalidArgument` for
//! values out of range, and `LimitExceeded` when the text, the nesting of repeats and
//! patterns, the number of channels, notes or expanded commands, or the song's duration
//! exceed its [`ScoreLimits`].
//!
//! # Sound
//!
//! Notes are equal-tempered with A4 at 440 Hz. Each channel's output is its oscillator
//! times its envelope, its instrument volume / 15 and its channel volume / 15. The
//! channels are summed and scaled by [`RenderOptions::gain`]. Oscillator phase
//! continues across notes, and each attack starts from the channel's current level,
//! so note changes do not click unless the attack is 0 ms.
//!
//! The noise channel's 15-bit shift register is clocked at 93 times the note's
//! frequency, so in the short mode, whose sequence repeats every 93 steps, it sounds
//! at the note's pitch. In the long mode, higher notes give brighter hiss.
//!
//! Drums are one-shots with finite squared decay and a 1 ms attack (the 3 ms click
//! has a one-sample attack). Snare tone and noise have separate envelopes; a clap
//! has bursts at 0, 10 and 20 ms and a final noise tail at 30 ms. Drum gates/ties
//! change score timing but do not stop the natural tail. A new note on that channel
//! replaces the previous sound, so a closed hat cuts an open one on the same channel.
//! Use separate channels for overlapping parts. Each trigger resets phase, filter
//! memory and the configured seed, giving identical hits at equal pitch/velocity.
//! Drums are not restarted by a loop carry without an actual written onset.
//! Their final tails are included in [`Synth::max_frames`]. A one-frame envelope
//! can be silent at low rates; presets use longer times. Metallic components may
//! alias and are not subject to the melodic oscillator's band-limiting guarantee.
//!
//! ## Aliasing
//!
//! [`Aliasing::BandLimited`], the default, corrects the pulse and sawtooth steps with
//! PolyBLEP and the triangle's corners with PolyBLAMP, and averages noise over each
//! sample. This removes most aliasing, though not all at very high notes.
//! [`Aliasing::Naive`] samples the raw waveforms for a harsher, period sound.
//!
//! ## Determinism
//!
//! The same score, sample rate and options give the same samples on every platform.
//! Pitch, vibrato and envelopes use only addition, subtraction, multiplication,
//! division and rounding, which IEEE 754 defines exactly; `sin`, `exp` and `powf` are
//! replaced by the crate's own series. Times in milliseconds are rounded to whole
//! samples, and note positions are computed from ticks with integer arithmetic.
mod chip;
mod controls;
pub use chip::{
    ChipInstrument, ChipSample, ChipSource, MAX_MACRO_VALUES, MAX_SAMPLE_VALUES, Macro, MacroStep,
    NTSC_CLOCK, NTSC_NOISE_PERIODS, PitchTable, Wavetable, noise_clock,
};
pub use controls::{
    ControlCurve, ControlEvent, ControlId, ControlParameter, ControlReport, ControlStatus,
    ControlTarget, MAX_SYNTH_CONTROLS,
};
mod drum;
pub use drum::{Drum, DrumKind, DrumKit};
mod fm;
pub use fm::{
    DX7_BANK_BYTES, DX7_BANK_VOICES, DX7_RAW_BANK_BYTES, DX7_VOICE_BYTES, Dx7Voice, Dx7Voices,
    Dx7Warning, FM_ALGORITHMS, FM_CARRIER_PEAK, FM_OPERATORS, FM_OVERSAMPLE_DELAY, FM_PRESETS, Fm,
    FmCurve, FmEnvelope, FmFrequency, FmLfo, FmLfoWave, FmOperator, FmPatch, FmRouting, FmScaling,
    MAX_FM_TEXT_BYTES, MAX_FM_UNISON_VOICES, read_dx7, read_dx7_raw_bank, write_dx7_bank,
    write_dx7_voice,
};
mod morph;
mod strings;
pub use morph::{MAX_FRAME_SAMPLES, MAX_TABLE_FRAMES, MorphTable, TableFrames};
pub use strings::StringMachine;
mod parse;
mod pluck;
pub use pluck::Pluck;
mod presets;
pub use presets::INSTRUMENT_PRESETS;
mod sampler;
pub use sampler::{
    CHOKE_MS, MAX_BANK_SAMPLES, MAX_LOOP_CROSSFADE, MAX_SAMPLE_BANK_FRAMES, MAX_SAMPLE_FRAMES,
    MAX_SAMPLE_NAME_BYTES, MAX_SAMPLER_VOICES, MAX_SAMPLER_ZONES, RoundRobin, SampleBank,
    SampleData, SampleLoop, Sampler, SamplerZone,
};
mod prepared;
pub use prepared::{FrameNote, FrameScore, MAX_TEMPO_CHANGES, TempoChange, TempoMap};
mod render;
mod score;
mod synthwave;
mod wave;
pub use synthwave::{
    FilterMode, Lfo, LfoRate, MAX_PULSE_WIDTH, MIN_PULSE_WIDTH, SecondOscillator, SubOscillator,
    Synthwave, VoiceFilter,
};

pub use parse::ParseError;
pub use render::{RenderOptions, Synth};
pub use score::{
    Arpeggio, Channel, ChannelWriter, DutySweep, Envelope, EnvelopeStage, EnvelopeStages,
    Instrument, Length, MAX_CHANNELS, MAX_ENVELOPE_STAGES, MAX_NESTING, Note, Pitch, Score,
    ScoreLimits, Vibrato,
};
pub use wave::{Aliasing, Duty, Lfsr, NoiseMode, Oscillator, Waveform};

impl Score {
    /// Parses score text with the default [`ScoreLimits`].
    pub fn parse(text: &str) -> Result<Score, ParseError> {
        parse::parse(text, &ScoreLimits::default(), &SampleBank::new())
    }
    pub fn parse_with_limits(text: &str, limits: &ScoreLimits) -> Result<Score, ParseError> {
        parse::parse(text, limits, &SampleBank::new())
    }
    /// Parses score text whose `sampler` blocks name samples of `samples`. The
    /// zones share the bank's audio; nothing is copied.
    pub fn parse_with(
        text: &str,
        limits: &ScoreLimits,
        samples: &SampleBank,
    ) -> Result<Score, ParseError> {
        parse::parse(text, limits, samples)
    }
}
impl std::str::FromStr for Score {
    type Err = crate::Error;
    fn from_str(text: &str) -> crate::Result<Self> {
        Ok(Self::parse(text)?)
    }
}

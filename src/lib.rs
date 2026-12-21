//! Audio decoding, editing, analysis and encoding in safe Rust, with zero dependencies,
//! and the audio side of a game: a real-time mixer, an 8-bit synthesizer and
//! parametric sound effects.
//!
//! The crate uses only the standard library: no C libraries, FFmpeg, build scripts or
//! `unsafe`. It compiles to WebAssembly, and its synthesizer, effects and mixer give
//! the same samples on every platform.
//!
//! ```
//! use audiobox::{AudioFormat, NormalizeOptions, decode, encode};
//!
//! fn prepare(bytes: &[u8]) -> audiobox::Result<Vec<u8>> {
//!     let clip = decode(bytes)?
//!         .cut(1.5, 30.0)?
//!         .to_mono()
//!         .resample(16_000)?
//!         .normalize(NormalizeOptions::default())?;
//!     encode(&clip, AudioFormat::Flac)
//! }
//! # let wav = encode(&audiobox::Audio::new(vec![vec![0.1; 48_000 * 2]], 48_000)?, AudioFormat::Wav)?;
//! # prepare(&wav)?;
//! # Ok::<(), audiobox::Error>(())
//! ```
//!
//! # What is included
//!
//! | Area | Items | Feature |
//! | --- | --- | --- |
//! | Decoding and encoding | [`decode`], [`encode`], [`read_audio_file`], [`write_audio_file`] for WAV, AIFF, CAF, AU, FLAC and MP3 | always |
//! | Editing and DSP | [`Audio`]: cut, concat, mix, fades, filters, resampling, limiter, tempo and pitch | always |
//! | Analysis | [`Audio::loudness`], peaks, RMS, [`analyze::spectrum`], waveforms, envelope times ([`Audio::envelope`]), spectral centroid and flux ([`Audio::spectral_timeline`]), pitch tracks ([`Audio::pitch_track`]), harmonic energy ([`Audio::harmonic_energy`]) | always |
//! | Streaming | [`stream::Decoder`] for WAV, FLAC and MP3 a chunk at a time with seeking; raw PCM and resampling across chunks | always |
//! | Disk streaming | `stream::FileStream`: a native reader thread and bounded PCM/encoded buffers | `file-stream` |
//! | Synthesizer | [`synth`]: text scores rendered in an 8-bit style | `synth` |
//! | Sound effects | [`sfx`]: parameters, text form and seeded presets | `sfx` |
//! | Game mixer | [`mixer`]: voices, buses, fades, loops and an allocation-free `render` | `mixer` |
//! | Sound assets | [`assets`]: background loading and a budgeted decoded-audio cache | `assets` |
//! | Adaptive music | [`music`]: beat/bar transitions, crossfades, cues and intensity layers | `music` |
//! | Sound events | [`events`]: named text events with seeded choices, variation and limits | `events` |
//! | Procedural voices | [`voice`]: robot blips, vowel-like gibberish from dialogue text with markers, pitched vocal notes | `voice` |
//!
//! Enable the optional modules you use:
//!
//! ```toml
//! [dependencies]
//! audiobox = { version = "0.10", features = ["mixer", "synth", "sfx"] }
//! ```
//!
//! # Determinism
//!
//! These give the same samples on every platform, including WebAssembly: the
//! synthesizer, the sound effects and the mixer, and the offline transforms that render
//! audio — [`Audio::pan`], [`Audio::gain`] and [`Audio::gain_db`], [`Audio::fade`],
//! [`Audio::crossfade_to`], [`Audio::filter`], [`Audio::limit`], [`Audio::limit_true_peak`],
//! [`Audio::resample`],
//! [`Audio::tempo`], [`Audio::pitch`], [`Audio::trim_silence`],
//! [`Audio::normalize`], and [`analyze::from_db`]. They compute with the crate's own
//! sine and `2^x` series instead of the platform's `sin`, `cos`, `exp` and `powf`, whose
//! last bits can differ between systems; CI pins their output with checksums on Linux,
//! macOS, Windows and WebAssembly. Analysis that only reports numbers, such as
//! loudness, true peak and spectra, use the platform's math. Normalization in every
//! unit uses a separate deterministic measurement path and reports its values
//! through [`Audio::normalize_with_report`]. [`Audio::measure_deterministic`] exposes
//! that path for non-mutating final validation. Both LUFS paths require >= 4000 Hz.
//!
//! Integer PCM export supports optional seeded [`Dither::Tpdf`] noise through
//! [`EncodeOptions::dither`]. Its quantization is deterministic, including FLAC and
//! [`stream::PcmEncoder::with_dither`] across chunk boundaries. Dither is disabled
//! by default; float, G.711 and MP3 output reject enabled dither.
//!
//! Errors are [`Error`] values with a stable [`ErrorCode`]. Decoding is bounded by
//! [`Limits`], checked before allocating. The [website](https://jmsansan.github.io/audiobox-rs/)
//! has a browser sandbox and a sound-effect and chiptune playground that run this crate
//! through WebAssembly.
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]
pub mod analyze;
#[cfg(feature = "assets")]
#[cfg_attr(docsrs, doc(cfg(feature = "assets")))]
pub mod assets;
mod audio;
mod codec;
mod decoder;
mod dsp;
mod error;
mod flac;
mod formats;
#[cfg(feature = "mixer")]
mod identity;
#[cfg(any(feature = "synth", feature = "mixer"))]
mod interp;
mod io;
mod math;
pub mod metadata;
#[cfg(feature = "mixer")]
#[cfg_attr(docsrs, doc(cfg(feature = "mixer")))]
pub mod mixer;
mod ogg;
#[cfg(feature = "events")]
#[cfg_attr(docsrs, doc(cfg(feature = "events")))]
pub use mixer::events;
#[cfg(feature = "music")]
#[cfg_attr(docsrs, doc(cfg(feature = "music")))]
pub use mixer::music;
pub mod mp3;
pub mod pcm;
#[cfg(feature = "sfx")]
#[cfg_attr(docsrs, doc(cfg(feature = "sfx")))]
pub mod sfx;
pub mod stream;
#[cfg(feature = "synth")]
#[cfg_attr(docsrs, doc(cfg(feature = "synth")))]
pub mod synth;
#[cfg(any(feature = "synth", feature = "music"))]
mod timing;
mod true_peak;
mod types;
#[cfg(feature = "voice")]
#[cfg_attr(docsrs, doc(cfg(feature = "voice")))]
pub mod voice;
pub use audio::Audio;
pub use codec::{
    ReadAudioOptions, decode, decode_with_options, encode, encode_with_options, read_audio_file,
    read_audio_file_with_options, sniff, write_audio_file,
};
pub use dsp::*;
pub use error::{Error, ErrorCode, Result};
pub use metadata::{CoverArt, Tags};
pub use true_peak::TruePeakLimiterOptions;
pub use types::*;

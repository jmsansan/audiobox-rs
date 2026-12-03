//! The #75 guitar study: three ways to play one guitar phrase, measured.
//!
//! `cargo run --release --example guitar_study --features synth [OUT_DIR]` writes WAVs
//! to `target/guitar-study` by default, with `report.csv`. The same phrase (power
//! chords E5 G5 A5 C5, then a riff ending in a slide) is played by:
//!
//! - `oscillator`: the engine's synthesizer, detuned saws through a low-pass;
//! - `plucked`: a minimal plucked-string (Karplus-Strong) prototype;
//! - `sampled`: one plucked A2 note used as a recorded sample and repitched by
//!   playback rate, as the mixer and `Audio::speed` do.
//!
//! Each comes clean, through the engine's saturation curve without and with 4x
//! oversampling, and through saturation plus a simple cabinet filter. Every sound
//! is generated here: no recorded or third-party audio. The plucked string is a
//! study prototype, not an API.
use audiobox::synth::{RenderOptions, Score};
use audiobox::{Audio, AudioFormat, encode};
use std::f64::consts::TAU;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

const RATE: u32 = 48_000;
const BEAT: f64 = 0.5;
const TARGET_RMS: f64 = 0.05;

/// One note of the phrase: start and length in beats, MIDI pitch, velocity 0..=1,
/// and a pitch it slides to over its second half.
#[derive(Clone, Copy)]
struct Note {
    start: f64,
    length: f64,
    midi: f64,
    velocity: f64,
    slide_to: Option<f64>,
}

fn phrase() -> Vec<Note> {
    let mut notes = Vec::new();
    let n = |start, length, midi, velocity| Note {
        start,
        length,
        midi,
        velocity,
        slide_to: None,
    };
    // Power chords, root, fifth and octave, two beats each, down-strummed 8 ms apart.
    for (i, root) in [40.0, 43.0, 45.0, 48.0].into_iter().enumerate() {
        for (j, interval) in [0.0, 7.0, 12.0].into_iter().enumerate() {
            let strum = j as f64 * 0.008 / BEAT;
            notes.push(n(i as f64 * 2.0 + strum, 2.0 - strum, root + interval, 0.9));
        }
    }
    // The riff: A3 C4 D4, then D4 sliding to E4.
    notes.push(n(8.0, 0.5, 57.0, 0.7));
    notes.push(n(8.5, 0.5, 60.0, 0.6));
    notes.push(n(9.0, 0.5, 62.0, 0.8));
    notes.push(Note {
        slide_to: Some(64.0),
        ..n(9.5, 2.5, 62.0, 0.9)
    });
    notes
}

fn hz(midi: f64) -> f64 {
    440.0 * 2f64.powf((midi - 69.0) / 12.0)
}

fn frames(beats: f64) -> usize {
    (beats * BEAT * f64::from(RATE)).round() as usize
}

/// The engine's synthesizer playing the phrase, one channel per chord tone.
fn oscillator() -> audiobox::Result<Vec<f32>> {
    let score = Score::parse(
        "tempo 120
instrument gtr wave=saw unison=2 detune=8 voices=2 adsr=2,400,45,120 filter=lowpass cutoff=2600 resonance=70
instrument lead wave=saw unison=2 detune=6 voices=1 glide=250 legato=on adsr=2,300,60,150 filter=lowpass cutoff=3000 resonance=70
channel root=@gtr o2 l2 e g a >c
channel fifth=@gtr o2 l2 b >d e g
channel octave=@gtr o3 l2 e g a >c
channel lead=@lead r1 r1 r1 r1 o3 l8 a >c d d2 e4",
    )?;
    let audio = score.render_with(RATE, &RenderOptions::default())?;
    Ok(audio.all_channels()[0].clone())
}

/// The engine's plucked-string voice (#134) playing the phrase. The riff's last two
/// notes switch to a mono legato instrument, so the D slides to E without a new pluck.
fn engine() -> audiobox::Result<Vec<f32>> {
    let score = Score::parse(
        "tempo 120
instrument gtr pluck=on pluck-voices=3 pluck-decay=3000 pluck-brightness=80 pluck-release=120
instrument slide pluck=on pluck-voices=1 pluck-legato=on pluck-glide=250 pluck-decay=3000 pluck-brightness=80 pluck-release=150
channel chords=@gtr l2 o2 {e b >e} o2 {g >d g} o2 {a >e a} o3 {c g >c}
channel lead=@gtr r1 r1 r1 r1 o3 l8 a >c d @slide d2 e4",
    )?;
    let audio = score.render_with(RATE, &RenderOptions::default())?;
    Ok(audio.all_channels()[0].clone())
}

/// One plucked string: a noise burst through a delay line of one period, averaged
/// and damped on every pass. Velocity brightens the burst; a slide changes the
/// delay's length; the note's end damps the string fast, as a released fret does.
fn pluck(note: Note, seed: &mut u64, out: &mut [f64]) {
    let rate = f64::from(RATE);
    let start = frames(note.start);
    let held = frames(note.length);
    let ring = held + (0.15 * rate) as usize;
    let period = |midi: f64| rate / hz(midi);
    let longest = period(note.midi.min(note.slide_to.unwrap_or(note.midi))).ceil() as usize + 4;
    let mut line = vec![0.0f64; longest * 2];
    // The burst: noise, low-passed less at higher velocity.
    let mut noise = || {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (*seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    };
    let smooth = 0.6 - 0.5 * note.velocity;
    let mut last = 0.0;
    let first = period(note.midi).round() as usize;
    for slot in line.iter_mut().take(first) {
        last = (1.0 - smooth) * noise() + smooth * last;
        *slot = last * note.velocity;
    }
    let len = line.len();
    let mut write = first % len;
    let mut previous = 0.0;
    for i in 0..ring {
        let midi = match note.slide_to {
            Some(to) if i > held / 2 => {
                let t = ((i - held / 2) as f64 / (held as f64 * 0.1)).min(1.0);
                note.midi + (to - note.midi) * t
            }
            _ => note.midi,
        };
        // A fractional delay of one period, read with linear interpolation, less the
        // half sample the averaging adds: without it every note is flat.
        let delay = period(midi) - 0.5;
        let read = (write as f64 - delay).rem_euclid(len as f64);
        let a = read.floor() as usize % len;
        let frac = read - read.floor();
        let sample = line[a] * (1.0 - frac) + line[(a + 1) % len] * frac;
        // Averaging is the string's loss of highs; the factor sets the decay.
        let loss = if i < held { 0.998 } else { 0.90 };
        let next = loss * 0.5 * (sample + previous);
        previous = sample;
        line[write] = next;
        write = (write + 1) % len;
        if let Some(o) = out.get_mut(start + i) {
            *o += sample * 0.5;
        }
    }
}

fn plucked(notes: &[Note], total: usize) -> Vec<f32> {
    let mut out = vec![0.0f64; total];
    let mut seed = 11;
    for &note in notes {
        pluck(note, &mut seed, &mut out);
    }
    out.into_iter().map(|s| s as f32).collect()
}

/// One plucked A2 used as a sample, repitched by playback rate for every note: the
/// sample's length and decay scale with the pitch, as a sampler's do without
/// multisamples. A slide is not possible without per-sample rate changes.
fn sampled(notes: &[Note], total: usize) -> audiobox::Result<Vec<f32>> {
    let root = Note {
        start: 0.0,
        length: 4.0,
        midi: 45.0,
        velocity: 0.9,
        slide_to: None,
    };
    let mut one = vec![0.0f64; frames(5.0)];
    pluck(root, &mut 3, &mut one);
    let sample = Audio::new(vec![one.iter().map(|&s| s as f32).collect()], RATE)?;
    let mut out = vec![0.0f32; total];
    for note in notes {
        let shifted = sample.speed(2f64.powf((note.midi - root.midi) / 12.0))?;
        let start = frames(note.start);
        let held = frames(note.length);
        for (i, s) in shifted.all_channels()[0]
            .iter()
            .enumerate()
            .take(held + 2_000)
        {
            // A 40 ms fade after the note's length: the sampler's release.
            let fade = if i > held {
                1.0 - (i - held) as f32 / 2_000.0
            } else {
                1.0
            };
            if let Some(o) = out.get_mut(start + i) {
                *o += s * fade * note.velocity as f32;
            }
        }
    }
    Ok(out)
}

/// The engine's saturation curve (`mixer::effects::Saturation`), at 18 dB drive.
fn curve(v: f64) -> f64 {
    if v.abs() >= 1.0 {
        v.signum() * (2.0 / 3.0)
    } else {
        v - v * v * v / 3.0
    }
}

/// A simple low-pass, used for oversampling and the cabinet.
struct OnePole(f64, f64);
impl OnePole {
    fn new(hz: f64, rate: f64) -> Self {
        Self((-TAU * hz / rate).exp(), 0.0)
    }
    fn tick(&mut self, x: f64) -> f64 {
        self.1 = x + self.0 * (self.1 - x);
        self.1
    }
}

fn saturate(input: &[f32], oversample: usize) -> Vec<f32> {
    let drive = 10f64.powf(18.0 / 20.0);
    let rate = f64::from(RATE) * oversample as f64;
    // Four one-poles each way: a gentle anti-alias filter, enough for a study.
    let mut up: Vec<OnePole> = (0..4).map(|_| OnePole::new(18_000.0, rate)).collect();
    let mut down: Vec<OnePole> = (0..4).map(|_| OnePole::new(18_000.0, rate)).collect();
    let mut out = Vec::with_capacity(input.len());
    for &x in input {
        let mut y = 0.0;
        for k in 0..oversample {
            // Zero-stuffed, so the filters must make up the gain.
            let mut v = if k == 0 {
                f64::from(x) * oversample as f64
            } else {
                0.0
            };
            if oversample > 1 {
                v = up.iter_mut().fold(v, |v, f| f.tick(v));
            }
            let mut w = curve(v * drive) * 0.5;
            if oversample > 1 {
                w = down.iter_mut().fold(w, |w, f| f.tick(w));
            }
            y = w;
        }
        out.push(y as f32);
    }
    out
}

/// A cabinet stand-in: a 90 Hz high-pass and a 4.5 kHz low-pass, twice each. A
/// measured cabinet response would need convolution (#72).
fn cabinet(input: &[f32]) -> Vec<f32> {
    let rate = f64::from(RATE);
    let mut lows: Vec<OnePole> = (0..2).map(|_| OnePole::new(90.0, rate)).collect();
    let mut highs: Vec<OnePole> = (0..2).map(|_| OnePole::new(4_500.0, rate)).collect();
    input
        .iter()
        .map(|&x| {
            let x = f64::from(x);
            let low = lows.iter_mut().fold(x, |v, f| f.tick(v));
            let y = highs.iter_mut().fold(x - low, |v, f| f.tick(v));
            y as f32
        })
        .collect()
}

struct Out {
    dir: PathBuf,
    report: String,
}
impl Out {
    fn save(&mut self, name: &str, samples: &[f32], extra: &str) -> audiobox::Result<()> {
        let audio = Audio::new(vec![samples.to_vec()], RATE)?;
        let (rms, peak) = (audio.rms(), audio.peak());
        let gain = if rms > 0.0 { TARGET_RMS / rms } else { 1.0 };
        let path = |suffix: &str| self.dir.join(format!("{name}{suffix}"));
        std::fs::write(path(".wav"), encode(&audio, AudioFormat::Wav)?)?;
        let scaled: Vec<f32> = samples
            .iter()
            .map(|&s| (f64::from(s) * gain) as f32)
            .collect();
        std::fs::write(
            path("-rms.wav"),
            encode(&Audio::new(vec![scaled], RATE)?, AudioFormat::Wav)?,
        )?;
        let _ = writeln!(self.report, "{name},{peak:.4},{rms:.4},{gain:.3},{extra}");
        Ok(())
    }
}

/// Tuning and decay of one plucked note held four beats: the median pitch against
/// the note's, in cents, and the time to fall 20 dB from its peak.
fn measure_pluck(midi: f64) -> audiobox::Result<(f64, Option<f64>)> {
    let note = Note {
        start: 0.0,
        length: 4.0,
        midi,
        velocity: 0.9,
        slide_to: None,
    };
    let mut out = vec![0.0f64; frames(4.0)];
    pluck(note, &mut 5, &mut out);
    let audio = Audio::new(vec![out.iter().map(|&s| s as f32).collect()], RATE)?;
    let target = hz(midi);
    let track = audio.pitch_track(&audiobox::analyze::PitchOptions::new(
        target / 2.0,
        target * 2.0,
        256,
    ))?;
    let cents = track
        .median_frequency(0..track.input_frames)?
        .map_or(f64::NAN, |f| 1200.0 * (f / target).log2());
    let times = audio
        .envelope(&audiobox::analyze::EnvelopeOptions::new(
            audiobox::analyze::EnvelopeMethod::Peak,
            48,
        ))?
        .times(&audiobox::analyze::EnvelopeThresholds::default())?;
    Ok((cents, times.decay.map(|d| d.seconds(RATE))))
}

fn main() -> audiobox::Result<()> {
    let dir = std::env::args()
        .nth(1)
        .map_or_else(|| Path::new("target").join("guitar-study"), PathBuf::from);
    std::fs::create_dir_all(&dir)?;
    let mut out = Out {
        dir,
        report: "name,peak,rms,rms_gain,seconds_per_second\n".into(),
    };
    let notes = phrase();
    let total = frames(13.0);
    let seconds = total as f64 / f64::from(RATE);
    let timed =
        |f: &mut dyn FnMut() -> audiobox::Result<Vec<f32>>| -> audiobox::Result<(Vec<f32>, f64)> {
            let start = Instant::now();
            let mut v = f()?;
            v.resize(total, 0.0);
            Ok((v, start.elapsed().as_secs_f64() / seconds))
        };
    let sources = [
        ("oscillator", timed(&mut || oscillator())?),
        ("plucked", timed(&mut || Ok(plucked(&notes, total)))?),
        ("engine", timed(&mut || engine())?),
        ("sampled", timed(&mut || sampled(&notes, total))?),
    ];
    for (name, (clean, cost)) in &sources {
        out.save(name, clean, &format!("{cost:.4}"))?;
        let start = Instant::now();
        let driven = saturate(clean, 1);
        let plain_cost = start.elapsed().as_secs_f64() / seconds;
        out.save(
            &format!("{name}-saturated"),
            &driven,
            &format!("{plain_cost:.4}"),
        )?;
        let start = Instant::now();
        let over = saturate(clean, 4);
        let over_cost = start.elapsed().as_secs_f64() / seconds;
        out.save(
            &format!("{name}-saturated-4x"),
            &over,
            &format!("{over_cost:.4}"),
        )?;
        out.save(&format!("{name}-saturated-4x-cabinet"), &cabinet(&over), "")?;
    }
    let _ = writeln!(out.report, "\nnote,cents,decay_20db_s");
    for midi in [40.0, 45.0, 52.0, 57.0, 64.0, 76.0] {
        let (cents, decay) = measure_pluck(midi)?;
        let decay = decay.map_or("-".into(), |d| format!("{d:.3}"));
        let _ = writeln!(out.report, "{midi},{cents:.1},{decay}");
    }
    std::fs::write(out.dir.join("report.csv"), &out.report)?;
    print!("{}", out.report);
    Ok(())
}

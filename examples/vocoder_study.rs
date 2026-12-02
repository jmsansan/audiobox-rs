//! The #74 vocoder study: a minimal filter-bank vocoder prototype, measured.
//!
//! `cargo run --release --example vocoder_study --features voice [OUT_DIR]` writes
//! WAVs to `target/vocoder-study` by default, with `report.csv`:
//!
//! - `modulator`: a procedural voice speaking an invented line (`soft-rounded`);
//! - `carrier`: a band-limited saw chord, C minor, held;
//! - `vocoded-{8,16,32}`: the carrier shaped by the modulator in 8, 16 and 32 bands;
//! - `vocoded-16-voiced-only`: without the noise that carries unvoiced sounds;
//! - `vocoded-16-fast` and `-slow`: envelope followers of 2/10 ms and 15/120 ms;
//! - `robot`: the engine's own `robot` voice on the same line, for comparison.
//!
//! Each file has a copy scaled to RMS 0.05 (`-rms.wav`). Everything is generated
//! here: no recorded or third-party audio. This is a study prototype, not an API:
//! nothing here is part of the crate.
use audiobox::voice::{
    GibberishOptions, PreparedUtterance, VoiceOptions, VoicePreset, VoiceProfile, plan_gibberish,
};
use audiobox::{Audio, AudioFormat, encode};
use std::f64::consts::{PI, TAU};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

const LINE: &str = "¿Qué tal, viajero? ¡Vamos al norte, rápido!";
const RATE: u32 = 48_000;
const SEED: u64 = 7;
const TARGET_RMS: f64 = 0.05;
/// The vocoder's band range, in Hz.
const LOW_HZ: f64 = 100.0;
const HIGH_HZ: f64 = 8_000.0;
/// Bands above this frequency also get noise, for unvoiced sounds.
const NOISE_FROM_HZ: f64 = 3_000.0;

/// A biquad band-pass, constant 0 dB peak gain (RBJ cookbook), direct form I.
#[derive(Clone, Copy)]
struct BandPass {
    c: [f64; 5],
    x: [f64; 2],
    y: [f64; 2],
}
impl BandPass {
    fn new(centre: f64, q: f64) -> Self {
        let w = TAU * centre / f64::from(RATE);
        let alpha = w.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            c: [
                alpha / a0,
                0.0,
                -alpha / a0,
                -2.0 * w.cos() / a0,
                (1.0 - alpha) / a0,
            ],
            x: [0.0; 2],
            y: [0.0; 2],
        }
    }
    fn tick(&mut self, input: f64) -> f64 {
        let [b0, b1, b2, a1, a2] = self.c;
        let out = b0 * input + b1 * self.x[0] + b2 * self.x[1] - a1 * self.y[0] - a2 * self.y[1];
        self.x = [input, self.x[0]];
        self.y = [out, self.y[0]];
        out
    }
}

/// Two band-passes in series: a steeper band.
#[derive(Clone, Copy)]
struct Band([BandPass; 2]);
impl Band {
    fn tick(&mut self, input: f64) -> f64 {
        let first = self.0[0].tick(input);
        self.0[1].tick(first)
    }
}

/// A peak follower: rectified input, one-pole attack and release.
#[derive(Clone, Copy)]
struct Follower {
    attack: f64,
    release: f64,
    level: f64,
}
impl Follower {
    fn new(attack_s: f64, release_s: f64) -> Self {
        let pole = |s: f64| (-1.0 / (s * f64::from(RATE))).exp();
        Self {
            attack: pole(attack_s),
            release: pole(release_s),
            level: 0.0,
        }
    }
    fn tick(&mut self, input: f64) -> f64 {
        let x = input.abs();
        let pole = if x > self.level {
            self.attack
        } else {
            self.release
        };
        self.level = x + pole * (self.level - x);
        self.level
    }
}

#[derive(Clone, Copy)]
struct Settings {
    bands: usize,
    attack_s: f64,
    release_s: f64,
    unvoiced: bool,
}

/// The band centres, equally spaced in log frequency, and the Q that makes
/// neighbouring bands meet at their half-power points.
fn centres(bands: usize) -> (Vec<f64>, f64) {
    let ratio = (HIGH_HZ / LOW_HZ).powf(1.0 / bands as f64);
    let centres = (0..bands)
        .map(|i| LOW_HZ * ratio.powf(i as f64 + 0.5))
        .collect();
    (centres, ratio.sqrt() / (ratio - 1.0))
}

/// The carrier shaped, band by band, by the modulator's envelope. Each carrier band
/// is divided by its own envelope (whitened), so that the saw's falling spectrum
/// does not tilt the result. Also returns, per band, the modulator's and the
/// output's envelopes every millisecond, to compare articulation.
fn vocode(
    modulator: &[f32],
    carrier: &[f32],
    s: Settings,
) -> (Vec<f32>, Vec<Vec<f64>>, Vec<Vec<f64>>) {
    let (centres, q) = centres(s.bands);
    let band = |c: f64| Band([BandPass::new(c, q); 2]);
    let mut analysis: Vec<Band> = centres.iter().map(|&c| band(c)).collect();
    let mut synthesis: Vec<Band> = analysis.clone();
    let mut noise_bands: Vec<Band> = analysis.clone();
    let mut env_mod = vec![Follower::new(s.attack_s, s.release_s); s.bands];
    let mut env_car = vec![Follower::new(s.attack_s, s.release_s); s.bands];
    let mut env_out = vec![Follower::new(s.attack_s, s.release_s); s.bands];
    let mut out_bands: Vec<Band> = analysis.clone();
    let mut seed = SEED;
    let mut noise = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    };
    let step = RATE as usize / 1000;
    let (mut track_mod, mut track_out) = (vec![Vec::new(); s.bands], vec![Vec::new(); s.bands]);
    let mut out = Vec::with_capacity(modulator.len());
    for (i, (&m, &c)) in modulator.iter().zip(carrier).enumerate() {
        let n = noise();
        let mut sum = 0.0;
        for b in 0..s.bands {
            let level = env_mod[b].tick(analysis[b].tick(f64::from(m)));
            let carried = synthesis[b].tick(f64::from(c));
            let whitened = carried / (env_car[b].tick(carried) + 1e-4);
            let mut y = whitened * level;
            if s.unvoiced && centres[b] >= NOISE_FROM_HZ {
                y += noise_bands[b].tick(n) * level * 2.0;
            }
            sum += y;
        }
        let y = sum * 0.5;
        out.push(y as f32);
        // The output measured through the same bands as the modulator.
        for b in 0..s.bands {
            let e = env_out[b].tick(out_bands[b].tick(y));
            if i % step == 0 {
                track_out[b].push(e);
                track_mod[b].push(env_mod[b].level);
            }
        }
    }
    (out, track_mod, track_out)
}

/// The mean, over bands that carry energy, of the correlation between the
/// modulator's and the output's band envelopes: how much articulation survives.
fn articulation(track_mod: &[Vec<f64>], track_out: &[Vec<f64>]) -> f64 {
    let mut total = 0.0;
    let mut counted = 0;
    for (a, b) in track_mod.iter().zip(track_out) {
        let n = a.len() as f64;
        let (ma, mb) = (a.iter().sum::<f64>() / n, b.iter().sum::<f64>() / n);
        let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
        for (x, y) in a.iter().zip(b) {
            sab += (x - ma) * (y - mb);
            saa += (x - ma) * (x - ma);
            sbb += (y - mb) * (y - mb);
        }
        if saa > 1e-12 && sbb > 1e-12 {
            total += sab / (saa * sbb).sqrt();
            counted += 1;
        }
    }
    total / counted.max(1) as f64
}

/// The lag, in ms, that best aligns the output's broadband envelope with the
/// modulator's: the vocoder's effective delay.
fn delay_ms(track_mod: &[Vec<f64>], track_out: &[Vec<f64>]) -> usize {
    let sum = |t: &[Vec<f64>]| -> Vec<f64> {
        (0..t[0].len())
            .map(|i| t.iter().map(|b| b[i]).sum())
            .collect()
    };
    let (a, b) = (sum(track_mod), sum(track_out));
    (0..40)
        .max_by(|&x, &y| {
            let score =
                |lag: usize| -> f64 { a.iter().zip(&b[lag..]).map(|(p, q)| p * q).sum::<f64>() };
            score(x).total_cmp(&score(y))
        })
        .unwrap_or(0)
}

/// A band-limited saw: harmonics up to the Nyquist frequency, amplitude 1/k.
fn saw(hz: f64, frames: usize) -> Vec<f64> {
    let harmonics = (f64::from(RATE) / 2.0 / hz) as usize;
    (0..frames)
        .map(|i| {
            let t = i as f64 / f64::from(RATE);
            (1..=harmonics)
                .map(|k| (TAU * hz * k as f64 * t).sin() / k as f64)
                .sum::<f64>()
                * (2.0 / PI)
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
        let rms = audio.rms();
        let peak = audio.peak();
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

fn voice(preset: VoicePreset) -> audiobox::Result<Vec<f32>> {
    let profile = VoiceProfile::preset(preset);
    let plan = plan_gibberish(LINE, &profile, &GibberishOptions::default())?;
    let options = VoiceOptions {
        sample_rate: RATE,
        seed: SEED,
        ..VoiceOptions::default()
    };
    let audio = PreparedUtterance::new(&profile, &plan, &options)?.render()?;
    Ok(audio.all_channels()[0].clone())
}

fn main() -> audiobox::Result<()> {
    let dir = std::env::args()
        .nth(1)
        .map_or_else(|| Path::new("target").join("vocoder-study"), PathBuf::from);
    std::fs::create_dir_all(&dir)?;
    let mut out = Out {
        dir,
        report: "name,peak,rms,rms_gain,bands,attack_ms,release_ms,unvoiced,articulation,delay_ms,seconds_per_second\n"
            .into(),
    };
    let modulator = voice(VoicePreset::SoftRounded)?;
    let frames = modulator.len();
    // C minor, three saws, a third of full scale each.
    let chord: Vec<Vec<f64>> = [130.81, 155.56, 196.0]
        .iter()
        .map(|&hz| saw(hz, frames))
        .collect();
    let carrier: Vec<f32> = (0..frames)
        .map(|i| (chord.iter().map(|c| c[i]).sum::<f64>() / 3.0 * 0.5) as f32)
        .collect();
    out.save("modulator", &modulator, ",,,,,,")?;
    out.save("carrier", &carrier, ",,,,,,")?;
    out.save("robot", &voice(VoicePreset::Robot)?, ",,,,,,")?;

    let runs = [
        ("vocoded-8", 8, 0.005, 0.03, true),
        ("vocoded-16", 16, 0.005, 0.03, true),
        ("vocoded-32", 32, 0.005, 0.03, true),
        ("vocoded-16-voiced-only", 16, 0.005, 0.03, false),
        ("vocoded-16-fast", 16, 0.002, 0.01, true),
        ("vocoded-16-slow", 16, 0.015, 0.12, true),
    ];
    for (name, bands, attack_s, release_s, unvoiced) in runs {
        let settings = Settings {
            bands,
            attack_s,
            release_s,
            unvoiced,
        };
        let start = Instant::now();
        let (samples, track_mod, track_out) = vocode(&modulator, &carrier, settings);
        let elapsed = start.elapsed().as_secs_f64();
        let seconds = frames as f64 / f64::from(RATE);
        let extra = format!(
            "{bands},{},{},{unvoiced},{:.3},{},{:.4}",
            attack_s * 1000.0,
            release_s * 1000.0,
            articulation(&track_mod, &track_out),
            delay_ms(&track_mod, &track_out),
            elapsed / seconds,
        );
        out.save(name, &samples, &extra)?;
    }
    std::fs::write(out.dir.join("report.csv"), &out.report)?;
    print!("{}", out.report);
    Ok(())
}

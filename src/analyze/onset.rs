//! Onsets from spectral flux, and tempo candidates from their periodicity, each
//! with the evidence behind it: estimates to check, not a song's grid.
use super::measurements::reserve;
use crate::{Audio, Error, Limits, Result};

/// The most analysis frames one [`Audio::onsets`] keeps.
pub const MAX_ONSET_FRAMES: usize = 1 << 22;
/// The most work one [`Audio::onsets`] is allowed, as an estimate: analysis frames ×
/// `fft_size` × log₂ `fft_size`, as for [`super::MAX_SPECTRAL_WORK`].
pub const MAX_ONSET_WORK: u64 = 1 << 32;
/// The most work one [`Onsets::tempo`] is allowed, as an estimate: analysis frames ×
/// lags searched, plus candidates × periods tried × onsets.
pub const MAX_TEMPO_WORK: u64 = 1 << 32;
/// The most candidates one [`Onsets::tempo`] returns.
pub const MAX_TEMPO_CANDIDATES: usize = 16;

/// How [`Audio::onsets`] frames the signal and picks onsets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OnsetOptions {
    /// Samples per analysis frame: a power of two from 16 to 1048576, Hann-windowed.
    pub fft_size: usize,
    /// Frames between analysis frames, from 1 to `fft_size`. Analysis frame `i` is
    /// centred on input frame `i * hop`, the input zero-padded at both ends.
    pub hop: usize,
    /// One channel by index, or `None` for the mid signal: the mean of the channels,
    /// sample by sample.
    pub channel: Option<usize>,
    /// An analysis frame whose RMS is at or below this level, in dBFS (finite), is
    /// silent: it has no onset strength.
    pub silence_db: f64,
    /// The least onset strength of an onset, from 0 to 1, where 1 is the strongest
    /// frame of the input.
    pub threshold: f64,
    /// How far above the mean strength of the 0.1 s around it an onset's strength
    /// must be, from 0 to 1.
    pub delta: f64,
    /// The least time between two onsets, in seconds: finite and at least 0.
    pub min_interval_s: f64,
}

impl OnsetOptions {
    /// Frames of `fft_size` samples every `hop` frames on the mid signal, silent at or
    /// below −80 dBFS, with onsets at least 0.05 of the strongest frame and 0.05 above
    /// the mean around them, at least 50 ms apart. At 48 kHz, 2048 and 512 suit most
    /// music.
    pub fn new(fft_size: usize, hop: usize) -> Self {
        Self {
            fft_size,
            hop,
            channel: None,
            silence_db: -80.0,
            threshold: 0.05,
            delta: 0.05,
            min_interval_s: 0.05,
        }
    }
}

/// One onset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Onset {
    /// The input frame where the onset is placed: where the signal's energy, over
    /// [`Onsets::refine_frames`] samples, first passes a tenth of the way up its
    /// largest rise near the strength peak. For a click, the click's frame.
    pub frame: usize,
    /// The analysis frame of the strength peak; it is centred on input frame
    /// `peak * hop`.
    pub peak: usize,
    /// The strength at the peak, from 0 to 1.
    pub strength: f64,
    /// How far the strength at the peak stands above the mean of the 0.1 s around it.
    pub salience: f64,
}

/// Onsets of a signal and the onset strength they were picked from.
///
/// Positions are input frames from the start of the input, which is the whole
/// signal. Times in seconds are frames over `sample_rate`.
#[derive(Clone, Debug, PartialEq)]
pub struct Onsets {
    pub options: OnsetOptions,
    pub sample_rate: u32,
    /// Frames in the input.
    pub input_frames: usize,
    /// The length of the blocks onsets are placed with: `hop / 8`, at least 1.
    pub refine_frames: usize,
    /// Whether every analysis frame is silent; then there is no onset.
    pub silent: bool,
    /// The onset strength of each analysis frame, from 0 to 1, where 1 is the
    /// strongest: the rise of the log-compressed spectrum since the previous frame.
    pub strength: Vec<f64>,
    pub onsets: Vec<Onset>,
}

/// How [`Onsets::tempo`] searches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TempoOptions {
    /// The tempo range searched, in beats per minute: 0 < `min_bpm` < `max_bpm`,
    /// finite.
    pub min_bpm: f64,
    pub max_bpm: f64,
    /// The most candidates returned, 1 to [`MAX_TEMPO_CANDIDATES`].
    pub max_candidates: usize,
    /// The fewest onsets to estimate from, at least 2.
    pub min_onsets: usize,
}

impl Default for TempoOptions {
    /// From 60 to 200 BPM, at most 5 candidates, from at least 4 onsets.
    fn default() -> Self {
        Self {
            min_bpm: 60.0,
            max_bpm: 200.0,
            max_candidates: 5,
            min_onsets: 4,
        }
    }
}

/// Whether [`Onsets::tempo`] found candidates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TempoState {
    /// Every analysis frame is silent.
    Silent,
    /// Fewer onsets than `min_onsets`, or no periodicity in the tempo range.
    Insufficient,
    /// At least one candidate.
    Estimated,
}

/// How a candidate's tempo relates to the first candidate's, within 3%.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TempoRelation {
    /// The first candidate itself.
    First,
    /// Twice the first candidate's tempo: double time.
    Double,
    /// Half the first candidate's tempo: half time.
    Half,
    Other,
}

/// One tempo candidate and the evidence for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TempoCandidate {
    pub bpm: f64,
    /// The beat period, in input frames.
    pub period: f64,
    /// The first beat of the grid at or after the first onset's tolerance, in input
    /// frames: beats fall at `first_beat + k * period`.
    pub first_beat: f64,
    /// The share of onset strength on the grid, within a tenth of a period of a
    /// beat, from 0 to 1.
    pub onset_fit: f64,
    /// The share of the grid's beats, from the first onset to the last, that have an
    /// onset, from 0 to 1.
    pub beat_support: f64,
    /// `onset_fit * beat_support`: 1 when every onset is on a beat and every beat has
    /// an onset.
    pub confidence: f64,
    /// The onsets on the grid.
    pub onsets_on_grid: usize,
    pub relation: TempoRelation,
}

/// Tempo candidates, most confident first.
#[derive(Clone, Debug, PartialEq)]
pub struct Tempo {
    pub options: TempoOptions,
    pub state: TempoState,
    pub candidates: Vec<TempoCandidate>,
}

/// The compression of magnitudes before their rise is taken: `ln(1 + γ m)`.
const COMPRESSION: f64 = 100.0;

impl Audio {
    /// The onsets of a signal, picked from its spectral flux.
    ///
    /// Each analysis frame is Hann-windowed and transformed as
    /// [`Audio::spectral_timeline`] does. Its onset strength is the sum, over bins,
    /// of the rise of `ln(1 + 100 m)` since the previous frame, `m` a bin's
    /// tone-amplitude magnitude; silent frames have none. Strengths are divided by
    /// the largest. Frames whose window reaches past the end of the input have
    /// none, since the zeros after it would read as a change of spectrum. A frame is
    /// an onset when its strength is the largest within half of `min_interval_s`
    /// (at least one frame), at least `threshold`, at least `delta` above the mean
    /// of the 0.1 s around it, and `min_interval_s` after the previous onset.
    ///
    /// Each onset is then placed in the input, within half a frame of its peak and
    /// after the previous onset: the energy over [`Onsets::refine_frames`] samples
    /// is followed to its largest rise above its least so far, and the onset is the
    /// first frame of that rise past a tenth of the way up.
    ///
    /// It runs in O(frames × fft_size log fft_size) and keeps one strength per
    /// analysis frame; energies are summed locally. The FFT uses the platform's
    /// math, so strengths are for reports, not bit-identical across hosts; onset
    /// frames are stable where strengths are not near a threshold.
    ///
    /// A missing channel, non-finite samples and invalid options are
    /// `InvalidArgument`; more than [`MAX_ONSET_FRAMES`] analysis frames or
    /// [`MAX_ONSET_WORK`] work is `LimitExceeded`.
    ///
    /// ```
    /// use audiobox::analyze::{OnsetOptions, TempoOptions, TempoState};
    ///
    /// // A click every half second, 120 BPM, for 8 seconds.
    /// let mut clicks = vec![0.0f32; 8 * 48_000];
    /// for beat in 0..16 {
    ///     clicks[1_000 + beat * 24_000] = 1.0;
    /// }
    /// let audio = audiobox::Audio::new(vec![clicks], 48_000)?;
    /// let onsets = audio.onsets(&OnsetOptions::new(2048, 512))?;
    /// assert_eq!(onsets.onsets.len(), 16);
    /// assert_eq!(onsets.onsets[1].frame, 25_000);
    /// let tempo = onsets.tempo(&TempoOptions::default())?;
    /// assert_eq!(tempo.state, TempoState::Estimated);
    /// assert!((tempo.candidates[0].bpm - 120.0).abs() < 0.01);
    /// # Ok::<(), audiobox::Error>(())
    /// ```
    pub fn onsets(&self, options: &OnsetOptions) -> Result<Onsets> {
        let o = *options;
        super::check_fft(self.rate, o.fft_size)?;
        if o.fft_size < super::MIN_SPECTRAL_FFT {
            return Err(Error::invalid("Onset FFT size must be at least 16"));
        }
        if o.hop == 0 || o.hop > o.fft_size {
            return Err(Error::invalid("Onset hop must be 1 to the FFT size"));
        }
        if !o.silence_db.is_finite()
            || !(0.0..=1.0).contains(&o.threshold)
            || !(0.0..=1.0).contains(&o.delta)
            || !(o.min_interval_s.is_finite() && o.min_interval_s >= 0.0)
        {
            return Err(Error::invalid(
                "Onset silence must be finite, threshold and delta 0 to 1, and the interval finite and at least 0",
            ));
        }
        Limits::default().check(self.frames(), self.channels(), self.rate)?;
        let n = self.frames();
        let channels: &[Vec<f32>] = match o.channel {
            Some(c) => self
                .data
                .get(c..=c)
                .ok_or_else(|| Error::invalid("Onset channel does not exist"))?,
            None => &self.data,
        };
        if channels.iter().flatten().any(|s| !s.is_finite()) {
            return Err(Error::invalid("Onset samples must be finite"));
        }
        let count = n.div_ceil(o.hop);
        if count > MAX_ONSET_FRAMES {
            return Err(Error::limit("Too many onset analysis frames"));
        }
        if (count as u64)
            .checked_mul(o.fft_size as u64)
            .and_then(|w| w.checked_mul(u64::from(o.fft_size.trailing_zeros())))
            .is_none_or(|w| w > MAX_ONSET_WORK)
        {
            return Err(Error::limit("Onset analysis exceeds its work limit"));
        }
        let rate = f64::from(self.rate);
        let refine = (o.hop / 8).max(1);
        let mut out = Onsets {
            options: o,
            sample_rate: self.rate,
            input_frames: n,
            refine_frames: refine,
            silent: true,
            strength: Vec::new(),
            onsets: Vec::new(),
        };
        if n == 0 {
            return Ok(out);
        }
        let k = channels.len() as f64;
        let mut signal: Vec<f32> = reserve(n)?;
        signal.extend(
            (0..n).map(|i| (channels.iter().map(|c| f64::from(c[i])).sum::<f64>() / k) as f32),
        );
        // Energies are summed locally: a running sum over the whole input would lose a
        // quiet sound after a loud one to rounding.
        let between = |a: usize, b: usize| -> f64 {
            signal[a..b]
                .iter()
                .map(|&s| f64::from(s) * f64::from(s))
                .sum()
        };

        let (window, sum) = super::hann(o.fft_size);
        let mut real = vec![0.0; o.fft_size];
        let mut imag = vec![0.0; o.fft_size];
        let mut frame = vec![0.0f32; o.fft_size];
        let silent = {
            let s = super::from_db(o.silence_db);
            s * s
        };
        let half = o.fft_size / 2;
        let mut previous = vec![0.0f64; half + 1];
        let mut strength: Vec<f64> = reserve(count)?;
        for i in 0..count {
            let centre = i * o.hop;
            let first = centre.saturating_sub(half);
            let last = (centre + half).min(n);
            // The frame covers input `centre - half .. centre + half`, zero outside it.
            frame.fill(0.0);
            let offset = first + half - centre;
            frame[offset..offset + (last - first)].copy_from_slice(&signal[first..last]);
            let magnitudes = super::transform(&frame, &window, sum, &mut real, &mut imag);
            let mean_square = between(first, last) / o.fft_size as f64;
            let mut rise = 0.0;
            for (m, p) in magnitudes.iter().zip(previous.iter_mut()) {
                let level = (COMPRESSION * m).ln_1p();
                rise += (level - *p).max(0.0);
                *p = level;
            }
            if mean_square > silent {
                out.silent = false;
            }
            strength.push(if mean_square > silent && centre + half <= n {
                rise
            } else {
                0.0
            });
        }
        let peak = strength.iter().fold(0.0f64, |m, &v| m.max(v));
        if peak > 0.0 {
            strength.iter_mut().for_each(|s| *s /= peak);
        }

        // Picking: the largest nearby, above the threshold and the local mean.
        let frames_of = |seconds: f64| ((seconds * rate / o.hop as f64).round() as usize).max(1);
        // Clamped to the analysis length, so that a long interval cannot overflow.
        let around = frames_of(o.min_interval_s / 2.0).min(count);
        let mean_around = frames_of(0.05).min(count);
        // Rounded up, so that no two onsets are closer than asked.
        let min_interval = (o.min_interval_s * rate).ceil() as u64;
        // The largest strength within `around` frames before and after each frame,
        // in one pass each way.
        let before = trailing_max(strength.iter().copied(), around, count)?;
        let after = {
            let mut a = trailing_max(strength.iter().rev().copied(), around, count)?;
            a.reverse();
            a
        };
        let mut prefix: Vec<f64> = reserve(count + 1)?;
        prefix.push(0.0);
        let mut acc = 0.0;
        for &s in &strength {
            acc += s;
            prefix.push(acc);
        }
        let mut last_frame: Option<usize> = None;
        for i in 0..count {
            let s = strength[i];
            if peak <= 0.0 || s <= 0.0 || s < o.threshold {
                continue;
            }
            // The first of equal maxima.
            if before[i] >= s || after[i] > s {
                continue;
            }
            let (lo, hi) = (
                i.saturating_sub(mean_around),
                (i + mean_around + 1).min(count),
            );
            let mean = (prefix[hi] - prefix[lo]) / (hi - lo) as f64;
            if s < mean + o.delta {
                continue;
            }
            // Placing: within half a frame of the peak, after the previous onset.
            let centre = i * o.hop;
            let lo = centre
                .saturating_sub(half)
                .max(last_frame.map_or(0, |f| f + 1));
            let hi = (centre + half).min(n);
            let mut placed = centre.min(n - 1);
            if lo < hi {
                // Block energies from sums local to the search, starting a block
                // before it.
                let base = lo.saturating_sub(refine);
                let mut sums: Vec<f64> = reserve(hi - base + 1)?;
                sums.push(0.0);
                let mut acc = 0.0;
                for &x in &signal[base..hi] {
                    acc += f64::from(x) * f64::from(x);
                    sums.push(acc);
                }
                // Energy of the block of `refine` frames ending at `t`, inclusive.
                let block = |t: usize| {
                    let start = (t + 1).saturating_sub(refine).max(base);
                    (sums[t + 1 - base] - sums[start - base]).max(0.0)
                };
                // The largest rise of the block energy above its least so far, so
                // that the tail of an earlier sound does not count.
                let (mut least, mut best) = (f64::INFINITY, (0.0, lo, 0.0));
                for t in lo..hi {
                    let e = block(t);
                    least = least.min(e);
                    if e - least > best.0 {
                        best = (e - least, t, least);
                    }
                }
                let (rise, top, floor) = best;
                if rise > 0.0 {
                    // After the last frame below a tenth of the way up.
                    let goal = floor + 0.1 * rise;
                    placed = (lo..top)
                        .rev()
                        .find(|&u| block(u) < goal)
                        .map_or(lo, |u| u + 1);
                }
            }
            // The interval is kept between placed onsets.
            if last_frame.is_some_and(|f| placed <= f || ((placed - f) as u64) < min_interval) {
                continue;
            }
            last_frame = Some(placed);
            out.onsets.push(Onset {
                frame: placed,
                peak: i,
                strength: s,
                salience: s - mean,
            });
        }
        out.strength = strength;
        Ok(out)
    }
}

impl Onsets {
    /// Tempo candidates from the periodicity of the onset strength, each checked
    /// against the onsets.
    ///
    /// Candidate periods are the peaks of the autocorrelation of the onset strength,
    /// less its mean, between the lags of `max_bpm` and `min_bpm`. Each period is
    /// refined against the onsets: first where the onsets' phases at the period and
    /// its first four harmonics agree most, within 3%, then by a least-squares line
    /// through the onsets within a tenth of a period of a beat. Half and double the
    /// first candidate's tempo are tried as well; a candidate is kept only when its
    /// refined tempo lies in the range, up to a relative 1e-12 for rounding. A
    /// candidate's confidence is the share of onset strength on its grid times the
    /// share of its beats that have an onset, so that a half-time grid, which misses
    /// half the onsets, and a double-time grid, half of whose beats are empty, both
    /// score lower than the tempo the onsets follow; equal confidences list the
    /// faster tempo first.
    ///
    /// It is evidence, not a choice of a song's grid: a steady pulse is as
    /// consistent with half its tempo as with its tempo, and only `relation` and the
    /// scores tell them apart.
    ///
    /// Invalid options are `InvalidArgument`; more than [`MAX_TEMPO_WORK`] work is
    /// `LimitExceeded`.
    pub fn tempo(&self, options: &TempoOptions) -> Result<Tempo> {
        let o = *options;
        if !(o.min_bpm.is_finite()
            && o.max_bpm.is_finite()
            && o.min_bpm > 0.0
            && o.max_bpm > o.min_bpm)
        {
            return Err(Error::invalid("Tempo range must be 0 < min_bpm < max_bpm"));
        }
        if !(1..=MAX_TEMPO_CANDIDATES).contains(&o.max_candidates) || o.min_onsets < 2 {
            return Err(Error::invalid(
                "Tempo candidates must be 1 to 16, and onsets at least 2",
            ));
        }
        let mut out = Tempo {
            options: o,
            state: TempoState::Insufficient,
            candidates: Vec::new(),
        };
        if self.silent {
            out.state = TempoState::Silent;
            return Ok(out);
        }
        if self.onsets.len() < o.min_onsets {
            return Ok(out);
        }
        let rate = f64::from(self.sample_rate);
        let hop = self.options.hop as f64;
        let count = self.strength.len();
        let lag = |bpm: f64| 60.0 * rate / (bpm * hop);
        let lo = (lag(o.max_bpm).floor() as usize).max(1);
        let hi = (lag(o.min_bpm).ceil() as usize).min(count.saturating_sub(2));
        if lo > hi {
            return Ok(out);
        }
        let times: Vec<f64> = self.onsets.iter().map(|x| x.frame as f64).collect();
        let weights: Vec<f64> = self.onsets.iter().map(|x| x.strength).collect();
        // The autocorrelation is charged here; each refinement charges what it does.
        let mut budget = (count as u64)
            .checked_mul((hi - lo + 3) as u64)
            .and_then(|w| MAX_TEMPO_WORK.checked_sub(w))
            .ok_or_else(|| Error::limit("Tempo search exceeds its work limit"))?;
        // Autocorrelation of the strength less its mean, each lag over its overlap.
        let mean = self.strength.iter().sum::<f64>() / count as f64;
        let x: Vec<f64> = self.strength.iter().map(|s| s - mean).collect();
        let acf = |l: usize| -> f64 {
            let terms = count - l;
            x[..terms]
                .iter()
                .zip(&x[l..])
                .map(|(a, b)| a * b)
                .sum::<f64>()
                / terms as f64
        };
        let r: Vec<f64> = (lo - 1..=hi + 1).map(acf).collect();
        let mut peaks: Vec<(f64, f64)> = Vec::new();
        for j in 1..r.len() - 1 {
            if r[j] > 0.0 && r[j] > r[j - 1] && r[j] >= r[j + 1] {
                // The vertex of the parabola through the three lags.
                let d = r[j - 1] - 2.0 * r[j] + r[j + 1];
                let shift = if d < 0.0 {
                    (0.5 * (r[j - 1] - r[j + 1]) / d).clamp(-0.5, 0.5)
                } else {
                    0.0
                };
                peaks.push((r[j], (lo - 1 + j) as f64 + shift));
            }
        }
        if peaks.is_empty() {
            return Ok(out);
        }
        peaks.sort_by(|a, b| b.0.total_cmp(&a.0));
        peaks.truncate(2 * o.max_candidates);
        // Within the range, allowing for rounding at its ends.
        let slack = 1e-12;
        let in_range =
            |bpm: f64| bpm >= o.min_bpm * (1.0 - slack) && bpm <= o.max_bpm * (1.0 + slack);
        let mut found: Vec<TempoCandidate> = Vec::new();
        let mut add = |found: &mut Vec<TempoCandidate>, period: f64| -> Result<()> {
            let fitted = fit(&times, &weights, period, rate, &mut budget)?;
            if let Some(c) = fitted.filter(|c| {
                in_range(c.bpm) && !found.iter().any(|f| (f.bpm / c.bpm - 1.0).abs() < 0.03)
            }) {
                found.push(c);
            }
            Ok(())
        };
        for &(_, l) in &peaks {
            add(&mut found, l * hop)?;
        }
        let order = |found: &mut Vec<TempoCandidate>| {
            found.sort_by(|a, b| {
                b.confidence
                    .total_cmp(&a.confidence)
                    .then(b.bpm.total_cmp(&a.bpm))
            })
        };
        order(&mut found);
        if let Some(first) = found.first().copied() {
            add(&mut found, first.period / 2.0)?;
            add(&mut found, first.period * 2.0)?;
            order(&mut found);
        }
        found.truncate(o.max_candidates);
        if let Some(first) = found.first().map(|c| c.bpm) {
            for c in &mut found {
                let ratio = c.bpm / first;
                c.relation = if (ratio - 1.0).abs() < 0.03 {
                    TempoRelation::First
                } else if (ratio / 2.0 - 1.0).abs() < 0.03 {
                    TempoRelation::Double
                } else if (ratio * 2.0 - 1.0).abs() < 0.03 {
                    TempoRelation::Half
                } else {
                    TempoRelation::Other
                };
            }
            out.state = TempoState::Estimated;
        }
        out.candidates = found;
        Ok(out)
    }
}

/// For each of `count` values, the largest of the `width` values before it (0 when
/// there is none), with a monotonic queue: O(count).
fn trailing_max(values: impl Iterator<Item = f64>, width: usize, count: usize) -> Result<Vec<f64>> {
    let mut out: Vec<f64> = reserve(count)?;
    let mut queue: std::collections::VecDeque<(usize, f64)> = std::collections::VecDeque::new();
    for (i, v) in values.enumerate() {
        while queue.front().is_some_and(|&(j, _)| j + width < i) {
            queue.pop_front();
        }
        out.push(queue.front().map_or(0.0, |&(_, m)| m));
        while queue.back().is_some_and(|&(_, m)| m <= v) {
            queue.pop_back();
        }
        queue.push_back((i, v));
    }
    Ok(out)
}

/// How many onsets' times are tried as a grid's phase.
const PHASES: usize = 32;

/// The weighted resultant of the onsets' phases at `period` and its first four
/// harmonics: large where the onsets fall on a grid of that period.
fn coherence(times: &[f64], weights: &[f64], period: f64) -> f64 {
    (1..=4)
        .map(|h| {
            let w = std::f64::consts::TAU * h as f64 / period;
            let (mut s, mut c) = (0.0, 0.0);
            for (&t, &g) in times.iter().zip(weights) {
                let (sin, cos) = (w * t).sin_cos();
                s += g * sin;
                c += g * cos;
            }
            s.hypot(c)
        })
        .sum()
}

/// A grid of about `period` input frames fitted to the onsets, and its evidence.
///
/// Charges its work to `budget`, as onset passes: `LimitExceeded` when it would
/// overdraw it.
fn fit(
    times: &[f64],
    weights: &[f64],
    period: f64,
    rate: f64,
    budget: &mut u64,
) -> Result<Option<TempoCandidate>> {
    if !(period.is_finite() && period > 0.0) {
        return Ok(None);
    }
    let (first, last) = (times[0], times[times.len() - 1]);
    let span = (last - first).max(period);
    // Periods within 3%, spaced so that the grid drifts by at most an eighth of a
    // period over the span: 0.24 span / period of them each way.
    let step = period * period / (8.0 * span);
    let reach = (0.03 * period / step).ceil();
    // Coherence: the first period and each tried, at four harmonics. Then the mean
    // angle, the phases tried, two regressions and the final grid, with margin.
    let passes = (2.0 * reach + 2.0) * 4.0 + (PHASES + 12) as f64;
    let cost = passes * times.len() as f64;
    if !(cost.is_finite() && cost <= *budget as f64) {
        return Err(Error::limit("Tempo search exceeds its work limit"));
    }
    *budget -= cost as u64;
    let reach = reach as i64;
    let mut best = (coherence(times, weights, period), period);
    for i in -reach..=reach {
        let p = period + i as f64 * step;
        let c = coherence(times, weights, p);
        if c > best.0 {
            best = (c, p);
        }
    }
    let mut period = best.1;
    // The weighted mean angle of the onsets at the period.
    let w = std::f64::consts::TAU / period;
    let (s, c) = times
        .iter()
        .zip(weights)
        .fold((0.0, 0.0), |(s, c), (&t, &g)| {
            let (sin, cos) = (w * t).sin_cos();
            (s + g * sin, c + g * cos)
        });
    // The phase: of the mean angle and of the first onsets, the one that puts the
    // most onset strength near a beat. The mean angle alone fails a half-time grid,
    // where the onsets' angles cancel.
    let on_weight = |phase: f64, period: f64| -> f64 {
        times
            .iter()
            .zip(weights)
            .filter(|(t, _)| {
                let k = ((**t - phase) / period).round();
                (**t - phase - k * period).abs() <= period / 10.0
            })
            .map(|(_, g)| g)
            .sum()
    };
    let mut phase = s.atan2(c).rem_euclid(std::f64::consts::TAU) / w;
    let mut most = on_weight(phase, period);
    for &t in times.iter().take(PHASES) {
        let g = on_weight(t, period);
        if g > most {
            (most, phase) = (g, t);
        }
    }
    // Least squares through the onsets near a beat, twice.
    let near = |phase: f64, period: f64| -> Vec<(f64, f64)> {
        times
            .iter()
            .filter_map(|&t| {
                let k = ((t - phase) / period).round();
                ((t - phase - k * period).abs() <= period / 10.0).then_some((k, t))
            })
            .collect()
    };
    for _ in 0..2 {
        let points = near(phase, period);
        let n = points.len() as f64;
        let (mk, mt) = points
            .iter()
            .fold((0.0, 0.0), |(a, b), &(k, t)| (a + k / n, b + t / n));
        let (sxy, sxx) = points.iter().fold((0.0, 0.0), |(a, b), &(k, t)| {
            (a + (k - mk) * (t - mt), b + (k - mk) * (k - mk))
        });
        if sxx <= 0.0 {
            break;
        }
        let slope = sxy / sxx;
        if (slope / period - 1.0).abs() > 0.01 {
            break;
        }
        period = slope;
        phase = mt - slope * mk;
    }
    let tolerance = period / 10.0;
    let beat = |t: f64| ((t - phase) / period).round();
    let on = |t: f64| (t - phase - beat(t) * period).abs() <= tolerance;
    let total: f64 = weights.iter().sum();
    let on_weight = on_weight(phase, period);
    let first_k = ((first - tolerance - phase) / period).ceil();
    let last_k = ((last + tolerance - phase) / period).floor();
    if last_k < first_k {
        return Ok(None);
    }
    let beats = (last_k - first_k) as usize + 1;
    // The grid of the refined period is charged once it is known.
    if beats as u64 > *budget {
        return Err(Error::limit("Tempo search exceeds its work limit"));
    }
    *budget -= beats as u64;
    let mut hit = vec![false; beats];
    let mut onsets_on_grid = 0;
    for &t in times.iter().filter(|t| on(**t)) {
        onsets_on_grid += 1;
        let k = beat(t) - first_k;
        if k >= 0.0 && (k as usize) < beats {
            hit[k as usize] = true;
        }
    }
    let onset_fit = if total > 0.0 { on_weight / total } else { 0.0 };
    let beat_support = hit.iter().filter(|h| **h).count() as f64 / beats as f64;
    Ok(Some(TempoCandidate {
        bpm: 60.0 * rate / period,
        period,
        first_beat: phase + first_k * period,
        onset_fit,
        beat_support,
        confidence: onset_fit * beat_support,
        onsets_on_grid,
        relation: TempoRelation::Other,
    }))
}

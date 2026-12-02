//! Where two aligned signals carry energy in the same band at the same time: an
//! overlap indicator for mixing, not a psychoacoustic masking threshold.
use super::measurements::reserve;
use crate::{Audio, Error, Limits, Result};
use std::ops::Range;

/// The most bands of one [`Audio::spectral_overlap`].
pub const MAX_OVERLAP_BANDS: usize = 64;
/// The most analysis frames times bands one [`Audio::spectral_overlap`] keeps.
pub const MAX_OVERLAP_CELLS: usize = 1 << 22;
/// The most work one [`Audio::spectral_overlap`] is allowed, as an estimate:
/// analysis frames × `fft_size` × (2 signals × log₂ `fft_size`, as for
/// [`super::MAX_SPECTRAL_WORK`], plus the channels mixed into each frame).
pub const MAX_OVERLAP_WORK: u64 = 1 << 32;

/// How [`Audio::spectral_overlap`] frames, bands and gates the two signals.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlapOptions {
    /// Samples per analysis frame: a power of two from 16 to 1048576, Hann-windowed
    /// as [`super::spectrum`] does.
    pub fft_size: usize,
    /// Frames between the starts of analysis frames, at least 1.
    pub hop: usize,
    /// Bands, 1 to [`MAX_OVERLAP_BANDS`], equally spaced on the ERB-number scale
    /// (Glasberg and Moore: `21.4 log10(1 + 0.00437 f)`) from `min_hz` to `max_hz`.
    pub bands: usize,
    /// The lower edge of the lowest band, in Hz: finite and more than 0.
    pub min_hz: f64,
    /// The upper edge of the highest band, in Hz, at most the Nyquist frequency
    /// (a higher value is lowered to it) and above `min_hz`.
    pub max_hz: f64,
    /// One channel by index, present in both signals, or `None` for the mid
    /// signal: the mean of each signal's channels, sample by sample.
    pub channel: Option<usize>,
    /// A band of a frame is active in a signal when its energy is within this many
    /// decibels of that signal's most energetic band in any frame: finite and at most
    /// 0.
    pub floor_db: f64,
    /// An analysis frame whose RMS is at or below this level, in dBFS (finite), is
    /// silent in that signal: none of its bands is active there.
    pub silence_db: f64,
}

impl OverlapOptions {
    /// Frames of `fft_size` samples every `hop` frames, in 24 bands from 40 Hz to
    /// 16 kHz, on the mid signal, active within 60 dB of each signal's peak band and
    /// silent at or below −80 dBFS.
    pub fn new(fft_size: usize, hop: usize) -> Self {
        Self {
            fft_size,
            hop,
            bands: 24,
            min_hz: 40.0,
            max_hz: 16_000.0,
            channel: None,
            floor_db: -60.0,
            silence_db: -80.0,
        }
    }
}

/// One band: its edges in Hz, lower included, upper excluded but for the highest
/// band, and how many of the frame's FFT bins fall in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlapBand {
    pub lower_hz: f64,
    pub upper_hz: f64,
    /// A bin belongs to the band its centre frequency falls in; a band with no bin
    /// centre has none, and never has a result.
    pub bins: usize,
}

/// One band of one analysis frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OverlapCell {
    /// Each signal's energy in the band, in dB of tone amplitude squared: a sine of
    /// amplitude 1 whose energy falls in one band reads about 0 dB. `None` when the
    /// band is not active in that signal.
    pub a_db: Option<f64>,
    pub b_db: Option<f64>,
    /// When the band is active in both: the lower energy over the higher, from 0 to 1.
    /// 1 is equal energy; 0.1, one signal 10 dB above the other. `None` otherwise.
    pub overlap: Option<f64>,
}

/// Per analysis frame and band, how much two signals carry energy at once.
///
/// Analysis frame `i` starts at input frame `i * hop`. Only whole frames of the
/// length the two signals share are measured; an input shorter than one frame is a
/// single frame, zero-padded. `cells` holds the frames one after another, each of
/// `bands.len()` cells.
#[derive(Clone, Debug, PartialEq)]
pub struct SpectralOverlap {
    pub options: OverlapOptions,
    pub sample_rate: u32,
    /// Frames in the length the two signals share.
    pub input_frames: usize,
    pub bands: Vec<OverlapBand>,
    /// The input frame where each analysis frame starts.
    pub frame_starts: Vec<usize>,
    pub cells: Vec<OverlapCell>,
}

/// The overlap of one band over the analysis frames that start in a range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlapSummary {
    pub band: OverlapBand,
    /// Analysis frames that start in the range.
    pub frames: usize,
    /// Of those, the frames where the band is active in each signal, and in both.
    pub a_active: usize,
    pub b_active: usize,
    pub both_active: usize,
    /// The mean overlap of the frames active in both; `None` without one.
    pub mean_overlap: Option<f64>,
    /// Over the frames active in both: the sum of the lower energies over the sum of
    /// the higher ones, from 0 to 1, so that loud frames weigh more; `None` without
    /// one.
    pub energy_overlap: Option<f64>,
}

impl SpectralOverlap {
    /// The cells of analysis frame `i`, one per band.
    /// `None` past the last frame.
    pub fn frame(&self, i: usize) -> Option<&[OverlapCell]> {
        let n = self.bands.len();
        if i >= self.frame_starts.len() {
            return None;
        }
        let start = i.checked_mul(n)?;
        self.cells.get(start..start.checked_add(n)?)
    }

    /// Per band, the analysis frames that start in `range`, which lies within the
    /// input.
    pub fn summary(&self, range: Range<usize>) -> Result<Vec<OverlapSummary>> {
        if range.start > range.end || range.end > self.input_frames {
            return Err(Error::invalid("Summary range must lie within the input"));
        }
        // The fields are public: a result changed by hand must still hold one cell
        // per frame and band.
        if self.frame_starts.len().checked_mul(self.bands.len()) != Some(self.cells.len()) {
            return Err(Error::invalid(
                "Overlap cells must hold one cell per frame and band",
            ));
        }
        let selected: Vec<usize> = self
            .frame_starts
            .iter()
            .enumerate()
            .filter(|(_, s)| range.contains(s))
            .map(|(i, _)| i)
            .collect();
        Ok(self
            .bands
            .iter()
            .enumerate()
            .map(|(b, &band)| {
                let mut out = OverlapSummary {
                    band,
                    frames: selected.len(),
                    a_active: 0,
                    b_active: 0,
                    both_active: 0,
                    mean_overlap: None,
                    energy_overlap: None,
                };
                let (mut sum, mut lower, mut higher) = (0.0, 0.0, 0.0);
                for &i in &selected {
                    let cell = self.cells[i * self.bands.len() + b];
                    out.a_active += usize::from(cell.a_db.is_some());
                    out.b_active += usize::from(cell.b_db.is_some());
                    if let (Some(o), Some(a), Some(c)) = (cell.overlap, cell.a_db, cell.b_db) {
                        out.both_active += 1;
                        sum += o;
                        let (a, c) = (10f64.powf(a / 10.0), 10f64.powf(c / 10.0));
                        lower += a.min(c);
                        higher += a.max(c);
                    }
                }
                if out.both_active > 0 {
                    out.mean_overlap = Some(sum / out.both_active as f64);
                    out.energy_overlap = (higher > 0.0).then(|| (lower / higher).min(1.0));
                }
                out
            })
            .collect())
    }
}

/// The ERB number of a frequency in Hz, precise for low frequencies too.
fn erb_number(hz: f64) -> f64 {
    21.4 / std::f64::consts::LN_10 * (0.00437 * hz).ln_1p()
}

/// The frequency in Hz of an ERB number.
fn erb_hz(erb: f64) -> f64 {
    (erb * std::f64::consts::LN_10 / 21.4).exp_m1() / 0.00437
}

impl Audio {
    /// Where `self` (signal A) and `other` (signal B), aligned and at the same rate,
    /// carry energy in the same band at the same time.
    ///
    /// Each analysis frame of each signal is Hann-windowed and transformed as
    /// [`Audio::spectral_timeline`] does; a band's energy is the sum of its bins'
    /// squared magnitudes. A band is active in a signal when the frame is not silent
    /// and the band's energy is within `floor_db` of that signal's most energetic band
    /// in any frame. Where both are active, the overlap is the lower energy over the
    /// higher.
    ///
    /// This is an indicator of where to listen, not a masking threshold: it ignores
    /// the ear's spreading of masking across bands and in time, and loudness. It runs
    /// in O(frames × fft_size log fft_size) for each signal and keeps one cell per
    /// frame and band; the FFT uses the platform's math, so values are for reports,
    /// not bit-identical across hosts.
    ///
    /// Signals at different rates, a channel missing from either, non-finite
    /// samples and invalid options are `InvalidArgument`; more than [`MAX_OVERLAP_CELLS`]
    /// cells or [`MAX_OVERLAP_WORK`] work is `LimitExceeded`.
    ///
    /// ```
    /// use audiobox::analyze::OverlapOptions;
    ///
    /// let tone = |hz: f32| -> Vec<f32> {
    ///     (0..48_000)
    ///         .map(|i| (2.0 * std::f32::consts::PI * hz * i as f32 / 48_000.0).sin())
    ///         .collect()
    /// };
    /// let bass = audiobox::Audio::new(vec![tone(110.0)], 48_000)?;
    /// let lead = audiobox::Audio::new(vec![tone(3_000.0)], 48_000)?;
    /// let overlap = bass.spectral_overlap(&lead, &OverlapOptions::new(4096, 2048))?;
    /// // A bass and a lead far apart in register never share a band.
    /// let summary = overlap.summary(0..48_000)?;
    /// assert!(summary.iter().all(|band| band.both_active == 0));
    /// // A signal against itself overlaps fully wherever it sounds.
    /// let same = bass.spectral_overlap(&bass, &OverlapOptions::new(4096, 2048))?;
    /// let summary = same.summary(0..48_000)?;
    /// assert!(summary.iter().any(|band| band.both_active > 0));
    /// for band in summary.iter().filter(|band| band.both_active > 0) {
    ///     assert_eq!(band.mean_overlap, Some(1.0));
    /// }
    /// # Ok::<(), audiobox::Error>(())
    /// ```
    pub fn spectral_overlap(
        &self,
        other: &Audio,
        options: &OverlapOptions,
    ) -> Result<SpectralOverlap> {
        let o = *options;
        if self.rate != other.rate {
            return Err(Error::invalid("Overlap needs two signals at one rate"));
        }
        if o.hop == 0 {
            return Err(Error::invalid("Overlap hop must be at least one frame"));
        }
        if !(1..=MAX_OVERLAP_BANDS).contains(&o.bands) {
            return Err(Error::invalid("Overlap bands must be 1 to 64"));
        }
        if !o.floor_db.is_finite() || o.floor_db > 0.0 || !o.silence_db.is_finite() {
            return Err(Error::invalid(
                "Overlap floor must be finite and at most 0 dB, and silence finite",
            ));
        }
        let nyquist = f64::from(self.rate) / 2.0;
        if o.max_hz.is_nan() {
            return Err(Error::invalid(
                "Overlap bands need 0 < min_hz < max_hz, below the Nyquist frequency",
            ));
        }
        let max_hz = o.max_hz.min(nyquist);
        if !(o.min_hz.is_finite() && o.min_hz > 0.0 && max_hz.is_finite() && max_hz > o.min_hz) {
            return Err(Error::invalid(
                "Overlap bands need 0 < min_hz < max_hz, below the Nyquist frequency",
            ));
        }
        super::check_fft(self.rate, o.fft_size)?;
        if o.fft_size < super::MIN_SPECTRAL_FFT {
            return Err(Error::invalid("Overlap FFT size must be at least 16"));
        }
        Limits::default().check(self.frames(), self.channels(), self.rate)?;
        Limits::default().check(other.frames(), other.channels(), other.rate)?;
        let input_frames = self.frames().min(other.frames());
        let count = match input_frames {
            0 => 0,
            n if n < o.fft_size => 1,
            n => (n - o.fft_size) / o.hop + 1,
        };
        // Each analysis frame is mixed when it is read: no copy of the input is kept.
        fn signal(audio: &Audio, o: OverlapOptions) -> Result<&[Vec<f32>]> {
            let channels: &[Vec<f32>] = match o.channel {
                Some(c) => audio
                    .data
                    .get(c..=c)
                    .ok_or_else(|| Error::invalid("Overlap channel does not exist"))?,
                None => &audio.data,
            };
            if channels.iter().flatten().any(|s| !s.is_finite()) {
                return Err(Error::invalid("Overlap samples must be finite"));
            }
            Ok(channels)
        }
        if count
            .checked_mul(o.bands)
            .is_none_or(|c| c > MAX_OVERLAP_CELLS)
        {
            return Err(Error::limit("Too many overlap cells"));
        }
        // Each frame of each signal is mixed from its channels, then transformed.
        let mixed = match o.channel {
            Some(_) => 2,
            None => (self.channels() + other.channels()) as u64,
        };
        if (count as u64)
            .checked_mul(o.fft_size as u64)
            .and_then(|n| {
                n.checked_mul(2 * u64::from(o.fft_size.trailing_zeros()))?
                    .checked_add(n.checked_mul(mixed)?)
            })
            .is_none_or(|n| n > MAX_OVERLAP_WORK)
        {
            return Err(Error::limit("Overlap analysis exceeds its work limit"));
        }
        let (a, b) = (signal(self, o)?, signal(other, o)?);
        // Band edges equally spaced in ERB number; each bin goes to the band its
        // frequency falls in.
        let (low, high) = (erb_number(o.min_hz), erb_number(max_hz));
        let edges: Vec<f64> = (0..=o.bands)
            .map(|i| match i {
                0 => o.min_hz,
                i if i == o.bands => max_hz,
                i => erb_hz(low + (high - low) * i as f64 / o.bands as f64),
            })
            .collect();
        // Rounding must not leave a band empty or reversed.
        if edges
            .windows(2)
            .any(|e| e[0] >= e[1] || e[0].is_nan() || e[1].is_nan())
        {
            return Err(Error::invalid(
                "Overlap bands are too narrow to tell their edges apart",
            ));
        }
        let frequencies = super::frequencies(self.rate, o.fft_size);
        let band_of: Vec<Option<usize>> = frequencies
            .iter()
            .map(|&f| {
                if f < edges[0] || f > edges[o.bands] {
                    return None;
                }
                Some(
                    edges[1..]
                        .iter()
                        .position(|&e| f < e)
                        .unwrap_or(o.bands - 1),
                )
            })
            .collect();
        let bands: Vec<OverlapBand> = (0..o.bands)
            .map(|i| OverlapBand {
                lower_hz: edges[i],
                upper_hz: edges[i + 1],
                bins: band_of.iter().filter(|b| **b == Some(i)).count(),
            })
            .collect();
        // Each frame's band energies, for both signals, then the gates.
        let (window, sum) = super::hann(o.fft_size);
        let mut real = vec![0.0; o.fft_size];
        let mut imag = vec![0.0; o.fft_size];
        let silent = {
            let s = super::from_db(o.silence_db);
            s * s
        };
        let mut mixed = vec![0.0f32; o.fft_size];
        let mut energies = |channels: &[Vec<f32>],
                            real: &mut [f64],
                            imag: &mut [f64]|
         -> Result<Vec<Option<f64>>> {
            let mut out = reserve(count * o.bands)?;
            let n = channels.len() as f64;
            for start in (0..count).map(|i| i * o.hop) {
                let end = (start + o.fft_size).min(input_frames);
                let frame = &mut mixed[..end - start];
                for (i, m) in frame.iter_mut().enumerate() {
                    *m = (channels
                        .iter()
                        .map(|c| f64::from(c[start + i]))
                        .sum::<f64>()
                        / n) as f32;
                }
                let frame = &*frame;
                let mean_square = frame
                    .iter()
                    .map(|&s| f64::from(s) * f64::from(s))
                    .sum::<f64>()
                    / frame.len().max(1) as f64;
                if mean_square <= silent {
                    out.extend(std::iter::repeat_n(None, o.bands));
                    continue;
                }
                let magnitudes = super::transform(frame, &window, sum, real, imag);
                let mut band = vec![0.0; o.bands];
                for (m, b) in magnitudes.iter().zip(&band_of) {
                    if let Some(b) = b {
                        band[*b] += m * m;
                    }
                }
                out.extend(band.into_iter().map(Some));
            }
            Ok(out)
        };
        let ea = energies(a, &mut real, &mut imag)?;
        let eb = energies(b, &mut real, &mut imag)?;
        let peak = |e: &[Option<f64>]| e.iter().flatten().fold(0.0f64, |m, &v| m.max(v));
        let (pa, pb) = (peak(&ea), peak(&eb));
        // The floor is in dB of level: on energies, its square.
        let gate = super::from_db(o.floor_db).powi(2);
        let level = |e: Option<f64>, peak: f64| -> Option<f64> {
            let e = e?;
            (peak > 0.0 && e > 0.0 && e >= peak * gate).then(|| 10.0 * e.log10())
        };
        let mut cells = reserve(count * o.bands)?;
        for (i, (&x, &y)) in ea.iter().zip(&eb).enumerate() {
            let has_bins = bands[i % o.bands].bins > 0;
            let (a_db, b_db) = if has_bins {
                (level(x, pa), level(y, pb))
            } else {
                (None, None)
            };
            let overlap = match (a_db, b_db, x, y) {
                (Some(_), Some(_), Some(x), Some(y)) => Some(x.min(y) / x.max(y)),
                _ => None,
            };
            cells.push(OverlapCell {
                a_db,
                b_db,
                overlap,
            });
        }
        Ok(SpectralOverlap {
            options: OverlapOptions { max_hz, ..o },
            sample_rate: self.rate,
            input_frames,
            bands,
            frame_starts: (0..count).map(|i| i * o.hop).collect(),
            cells,
        })
    }
}

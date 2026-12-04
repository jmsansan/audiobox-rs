//! Zero-latency partitioned convolution with prepared impulse responses (#72).
use std::sync::Arc;

use super::within;
use crate::math::db_to_gain;
use crate::{Audio, Error, Result};

/// Taps convolved directly per sample, and the size of every later partition.
pub const CONVOLUTION_BLOCK: usize = 256;
/// The longest impulse response, in seconds at the mixer's rate.
pub const MAX_IMPULSE_SECONDS: u32 = 4;
/// Most impulse responses one mixer handle can hold.
pub const MAX_IMPULSES: usize = 64;

const B: usize = CONVOLUTION_BLOCK;
/// FFT size of the overlap-save partitions.
const N: usize = 2 * B;
/// Bins kept of a real signal's spectrum: DC through Nyquist.
const BINS: usize = B + 1;

/// An impulse response prepared with [`super::super::MixerHandle::add_impulse`],
/// valid only on the handle that issued it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ImpulseId {
    /// The issuing handle's tag, unique in the process.
    pub(super) owner: u32,
    pub(super) index: u32,
}

/// Convolution with a prepared impulse response (#72): a cabinet, a room, or any
/// recorded or synthetic response.
///
/// The response is used as given, without normalization: an impulse of 1 at
/// frame 0 passes the input unchanged. Normalize it offline first if wanted, for
/// example with `Audio::normalize`. The wet signal is `gain_db` times the
/// convolution, and the output is `dry × (1 - mix) + wet × mix`. There is no
/// latency: the first [`CONVOLUTION_BLOCK`] taps run as a direct convolution and
/// later taps in partitions computed ahead, so the wet signal is aligned with the
/// dry one. A mono response convolves every channel; a response with the mixer's
/// channel count convolves each channel with its own. Tails ring out after the
/// input stops, until the bus is paused or the chain is replaced. `mix` and
/// `gain_db` ramp with `set_effect`; the impulse is structural: replace it by
/// installing a new chain, which starts with silent history.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Convolution {
    pub impulse: ImpulseId,
    /// Wet proportion, 0..=1.
    pub mix: f32,
    /// Wet gain, -48..=24 dB.
    pub gain_db: f32,
}
impl Convolution {
    pub(super) fn values(self) -> Result<[f64; 6]> {
        within(self.mix as f64, 0.0, 1.0)?;
        within(self.gain_db as f64, -48.0, 24.0)?;
        Ok([self.mix as f64, self.gain_db as f64, 0.0, 0.0, 0.0, 0.0])
    }
}

/// Complex number as (re, im).
type Complex = (f64, f64);

/// Radix-2 FFT of size [`N`] with prepared twiddles and bit reversal.
pub(super) struct Fft {
    twiddles: Vec<Complex>,
    reversed: Vec<usize>,
}
impl Fft {
    fn new() -> Self {
        let bits = N.trailing_zeros();
        Self {
            twiddles: (0..N / 2)
                .map(|k| {
                    let angle = -2.0 * std::f64::consts::PI * k as f64 / N as f64;
                    (angle.cos(), angle.sin())
                })
                .collect(),
            reversed: (0..N)
                .map(|i| i.reverse_bits() >> (usize::BITS - bits))
                .collect(),
        }
    }
    /// In-place forward transform of `data`, of length [`N`].
    fn forward(&self, data: &mut [Complex]) {
        for i in 0..N {
            let j = self.reversed[i];
            if i < j {
                data.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= N {
            let step = N / len;
            for start in (0..N).step_by(len) {
                for k in 0..len / 2 {
                    let (wr, wi) = self.twiddles[k * step];
                    let (a, b) = (start + k, start + k + len / 2);
                    let (br, bi) = data[b];
                    let t = (br * wr - bi * wi, br * wi + bi * wr);
                    let (ar, ai) = data[a];
                    data[b] = (ar - t.0, ai - t.1);
                    data[a] = (ar + t.0, ai + t.1);
                }
            }
            len *= 2;
        }
    }
    /// The spectrum of real `samples` (zero-padded to [`N`]), bins 0..=B.
    fn real_spectrum(&self, samples: &[f64], scratch: &mut [Complex], out: &mut [Complex]) {
        for (i, s) in scratch.iter_mut().enumerate() {
            *s = (samples.get(i).copied().unwrap_or(0.0), 0.0);
        }
        self.forward(scratch);
        out.copy_from_slice(&scratch[..BINS]);
    }
    /// The real signal of a conjugate-symmetric spectrum given by bins 0..=B,
    /// into `scratch` (real parts, scaled).
    fn inverse_real(&self, bins: &[Complex], scratch: &mut [Complex]) {
        // The inverse is the conjugate of the forward transform of the conjugate.
        for k in 0..N {
            let (re, im) = if k <= B {
                bins[k]
            } else {
                let (r, i) = bins[N - k];
                (r, -i)
            };
            scratch[k] = (re, -im);
        }
        self.forward(scratch);
        for s in scratch.iter_mut() {
            *s = (s.0 / N as f64, 0.0);
        }
    }
}

/// An impulse response prepared off the audio thread: direct taps and the
/// spectra of the later partitions, per response channel.
pub(super) struct Impulse {
    channels: usize,
    /// Partitions, the first being the direct taps.
    partitions: usize,
    /// `[channel][tap]`, the first [`B`] taps, zero-padded.
    head: Vec<Vec<f64>>,
    /// `[channel][(partition - 1) * BINS + bin]` for partitions 1 and up.
    spectra: Vec<Vec<Complex>>,
    fft: Arc<Fft>,
}
impl Impulse {
    /// Validates and prepares `audio` for a mixer of `rate` and `channels`.
    pub(super) fn prepare(audio: &Audio, rate: u32, channels: usize) -> Result<Self> {
        if audio.sample_rate() != rate {
            return Err(Error::invalid(
                "An impulse response needs the mixer's sample rate: resample it first",
            ));
        }
        if audio.channels() != 1 && audio.channels() != channels {
            return Err(Error::invalid(
                "An impulse response needs one channel or the mixer's channel count",
            ));
        }
        let frames = audio.frames();
        if frames == 0 || frames > MAX_IMPULSE_SECONDS as usize * rate as usize {
            return Err(Error::invalid(
                "An impulse response needs 1 frame to 4 seconds",
            ));
        }
        let data: Vec<&[f32]> = (0..audio.channels())
            .map(|c| audio.channel_data(c))
            .collect::<Result<_>>()?;
        if data.iter().any(|d| d.iter().any(|s| !s.is_finite())) {
            return Err(Error::invalid("An impulse response needs finite samples"));
        }
        let fft = Arc::new(Fft::new());
        let partitions = frames.div_ceil(B);
        let mut scratch = vec![(0.0, 0.0); N];
        let mut head = Vec::with_capacity(data.len());
        let mut spectra = Vec::with_capacity(data.len());
        for taps in &data {
            let taps: Vec<f64> = taps.iter().map(|&s| s as f64).collect();
            let mut first = vec![0.0; B];
            let n = taps.len().min(B);
            first[..n].copy_from_slice(&taps[..n]);
            head.push(first);
            let mut channel = vec![(0.0, 0.0); (partitions - 1) * BINS];
            for p in 1..partitions {
                let part = &taps[p * B..taps.len().min((p + 1) * B)];
                fft.real_spectrum(part, &mut scratch, &mut channel[(p - 1) * BINS..p * BINS]);
            }
            spectra.push(channel);
        }
        Ok(Self {
            channels: data.len(),
            partitions,
            head,
            spectra,
            fft,
        })
    }
}

/// One installed convolution: input history, the spectra of past input blocks
/// and the partition output due over the current block, per mixer channel.
pub(super) struct ConvolutionState {
    impulse: Arc<Impulse>,
    channels: usize,
    /// Position within the current block.
    at: usize,
    /// `[channel][2 * B]`: the last B inputs, twice, for contiguous dot products.
    history: Vec<Vec<f64>>,
    /// Write position in `history`.
    cursor: usize,
    /// `[channel][2 * B]`: the previous and current input blocks.
    blocks: Vec<Vec<f64>>,
    /// `[channel][slot * BINS + bin]`: spectra of the last `partitions - 1`
    /// input-block pairs, a ring indexed by `ring`.
    past: Vec<Vec<Complex>>,
    ring: usize,
    /// `[channel][B]`: what the partitions contribute to the current block.
    due: Vec<Vec<f64>>,
    scratch: Vec<Complex>,
    sum: Vec<Complex>,
}
impl ConvolutionState {
    pub(super) fn new(impulse: Arc<Impulse>, channels: usize) -> Self {
        let slots = impulse.partitions - 1;
        Self {
            channels,
            at: 0,
            history: vec![vec![0.0; 2 * B]; channels],
            cursor: 0,
            blocks: vec![vec![0.0; 2 * B]; channels],
            past: vec![vec![(0.0, 0.0); slots * BINS]; channels],
            ring: 0,
            due: vec![vec![0.0; B]; channels],
            scratch: vec![(0.0, 0.0); N],
            sum: vec![(0.0, 0.0); BINS],
            impulse,
        }
    }

    /// One frame: `x` becomes the mix of dry and wet, with the lanes `p`
    /// (mix, gain in dB).
    #[allow(clippy::needless_range_loop)]
    pub(super) fn process(&mut self, x: &mut [f64; 8], p: [f64; 8]) {
        let (mix, gain) = (p[0], db_to_gain(p[1]));
        let impulse = &*self.impulse;
        for c in 0..self.channels {
            let history = &mut self.history[c];
            history[self.cursor] = x[c];
            history[self.cursor + B] = x[c];
            self.blocks[c][B + self.at] = x[c];
            // history[cursor + 1 ..= cursor + B] holds x[n - B + 1 ..= n] oldest
            // first; the head runs newest first.
            let recent = &history[self.cursor + 1..self.cursor + 1 + B];
            let head = &impulse.head[c.min(impulse.channels - 1)];
            let mut wet = self.due[c][self.at];
            for (h, s) in head.iter().zip(recent.iter().rev()) {
                wet += h * s;
            }
            x[c] = x[c] * (1.0 - mix) + wet * gain * mix;
        }
        self.cursor = (self.cursor + 1) % B;
        self.at += 1;
        if self.at == B {
            self.at = 0;
            self.end_block();
        }
    }

    /// After a full block: stores its spectrum and computes what the partitions
    /// contribute to the next block, from this and earlier blocks.
    fn end_block(&mut self) {
        let impulse = &*self.impulse;
        let slots = impulse.partitions - 1;
        for c in 0..self.channels {
            if slots > 0 {
                let ring = &mut self.past[c];
                let slot = &mut ring[self.ring * BINS..(self.ring + 1) * BINS];
                impulse
                    .fft
                    .real_spectrum(&self.blocks[c], &mut self.scratch, slot);
                // Partition p meets the block p - 1 before this one.
                self.sum.fill((0.0, 0.0));
                let spectra = &impulse.spectra[c.min(impulse.channels - 1)];
                for p in 1..=slots {
                    let block = (self.ring + slots + 1 - p) % slots;
                    let x = &ring[block * BINS..(block + 1) * BINS];
                    let h = &spectra[(p - 1) * BINS..p * BINS];
                    for ((s, &(xr, xi)), &(hr, hi)) in self.sum.iter_mut().zip(x).zip(h) {
                        s.0 += xr * hr - xi * hi;
                        s.1 += xr * hi + xi * hr;
                    }
                }
                impulse.fft.inverse_real(&self.sum, &mut self.scratch);
                for (d, s) in self.due[c].iter_mut().zip(&self.scratch[B..]) {
                    *d = s.0;
                }
            }
            let block = &mut self.blocks[c];
            block.copy_within(B.., 0);
        }
        if slots > 0 {
            self.ring = (self.ring + 1) % slots;
        }
    }
}

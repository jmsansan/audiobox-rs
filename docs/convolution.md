# Convolution

`Effect::Convolution` (#72) convolves a bus with a recorded or synthetic impulse
response: a speaker cabinet, a room, a hall, a plate, or any filter given as
taps. It uses the existing effect model: prepare the response once, install the
effect with `set_effects`, automate its mix with `set_effect`, and render it
offline or live.

```rust
use audiobox::mixer::effects::{Convolution, Effect};

let room = audiobox::Audio::new(vec![left_taps, right_taps], 48_000)?;
let impulse = handle.add_impulse(&room)?; // validated and prepared here
handle.set_effects(
    BusId::MASTER,
    &[Effect::Convolution(Convolution { impulse, mix: 0.3, gain_db: 0.0 })],
)?;
```

## Preparing responses

`MixerHandle::add_impulse(&Audio) -> ImpulseId` validates the response and does
all the preparation (conversion to `f64`, partitioning, transforms) on the
calling thread, never on the audio thread. The response must:

- have the mixer's sample rate (use `Audio::resample` first);
- have one channel, which convolves every mixer channel, or the mixer's channel
  count, which convolves each channel with its own;
- last from 1 frame to `MAX_IMPULSE_SECONDS` (4 s) at that rate.

Anything else returns `InvalidArgument`. A handle holds at most `MAX_IMPULSES`
(64) responses, which live as long as the handle; one prepared response can be
used by any number of effects at once. An `ImpulseId` belongs to the handle that
issued it: `set_effects` and `set_effect` refuse ids from another handle with
`InvalidArgument`.

The response is used as given, without normalization: a single tap of 1 at
frame 0 passes the input unchanged. Normalize it offline if wanted (the example
scales each channel to unit energy, so white noise keeps its level).

## Behaviour

The output is `dry × (1 - mix) + wet × mix`, where the wet signal is the
convolution scaled by `gain_db`. `mix` is 0..=1 and `gain_db` -48..=24 dB; both
ramp with `set_effect`, sample by sample. The response itself is structural: a
`set_effect` that changes it is refused when it applies, with
`MixerEvent::EffectsRejected`; install a new chain instead, which starts from
silent history (the old tail stops at once).

There is **no latency**. The first `CONVOLUTION_BLOCK` (256) taps run as a
direct convolution per sample; the rest is split into 256-tap partitions
convolved by overlap-save with 512-point transforms, using input blocks that are
complete before their output is due. The wet signal is therefore aligned with
the dry one, and the output does not depend on how frames are split into render
calls (tested bit for bit from 1 to 14 000 frames per call). Against a direct
convolution in `f64`, errors stay below 1e-5 on noise (the output is `f32`).
Tails ring out for the response's length after the input stops, and end
exactly with it.

## Cost

Per channel and sample: 256 multiply-adds for the head, plus per 256-sample
block two 512-point transforms and one complex multiply-add per partition and
bin. The block work runs inside the render call that completes the block, so a
long response costs most in that call; at 48 kHz a 4 s response has 750
partitions. Memory per installed effect and channel is about 16 bytes per tap of
input spectra, plus the prepared response (about 16 bytes per tap and response
channel, shared).

`examples/convolution.rs` renders listening fixtures (`dry`, `cabinet`, `room`,
`hall`) and measures the render cost of a stereo 48 kHz loop in 512-frame
blocks, in seconds of rendering per second of audio:

| Response | Length | Cost |
| --- | --- | --- |
| None | - | 0.0008 |
| Cabinet, mono | 20 ms | 0.031 |
| Room, stereo | 1.2 s | 0.060 |
| Hall, stereo | 4 s | 0.225 |

Rendering allocates nothing; the state is allocated when the chain is installed.

## Tests

`tests/convolution.rs` checks that a click reproduces the response from frame 0
for lengths around the partition size (1, 255, 256, 257, 1000 and 24 000 taps)
with nothing after the tail, noise against a direct convolution, the dry/wet
blend and gain, mono and per-channel responses on a stereo mixer, block-size
invariance, ramps of mix and gain (identical in any block size, dry before and
wet after), validation of responses and settings including ids from another
handle and the limit per handle, refused impulse changes, and allocation-free
rendering.

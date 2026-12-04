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
ramp with `set_effect`, sample by sample (the gain moves in dB). The response
itself is structural: a `set_effect` that changes it is refused when it applies,
with `MixerEvent::EffectsRejected`; install a new chain instead, which starts
from silent history (the old tail stops at once).

There is **no latency**. The first `CONVOLUTION_BLOCK` (256) taps run as a
direct convolution per sample; the rest is split into 256-tap partitions
convolved by overlap-save with 512-point transforms, using input blocks that are
complete before their output is due. The wet signal is therefore aligned with
the dry one, and the output does not depend on how frames are split into render
calls (tested bit for bit from 1 to 14 000 frames per call). On the test
fixtures (decaying-noise responses of up to 3000 taps on noise), errors against
a direct convolution in `f64` stay below 1e-5; the output is `f32`.

Tails ring out for the response's length after the input stops, and **end
exactly**: once a channel's last nonzero input is a full response length back,
its wet signal is exactly zero rather than transform roundoff.

`Channels::Mid`/`Side` (and left/right) scoping works as for other effects:
after `MidSide::Encode` and `Channels::Side`, only the side is convolved (with
the response's second channel, if it has two) and the mid passes unchanged. The
unselected channel is fed silence, so it costs almost nothing (see below).

## Cost

Per channel and sample: 256 multiply-adds for the head; per 256-frame block,
two 512-point transforms and one complex multiply-add per partition and bin. At
48 kHz a 4 s response has 750 partitions. The partition work is **spread over
the frames**: while a block plays, the partitions that need only completed
blocks accumulate a few per frame, and the frame completing a block adds only
the newest block against one partition and transforms the sum back (two
512-point transforms per channel). A render call's partition work is thus in
proportion to its frames, plus, for each block it completes, those transforms
and one partition. Long responses gain the most: for the 4 s hall a short call
carries a small share of a block's work. For a response of 257 to 512 taps there
is a single partition, so the frame completing a block still does all of that
block's partition work (a few microseconds), and short calls vary more around
the average.

A channel whose input has been exactly silent for the response's length skips
the head, and after two more blocks the partition work too, until sound
resumes: a silent bus, or the channel a scope leaves out, costs a few
operations per frame.

Memory per installed effect and channel is about 16 bytes per response tap
(stored input spectra), plus the prepared response (about 16 bytes per tap and
response channel, shared by every effect that uses it).

`examples/convolution.rs` renders listening fixtures (`dry`, `cabinet`, `room`,
`hall`) and measures a stereo 48 kHz loop. On the development machine (Ryzen 7
1700X, 2026-12-04): the cost in 512-frame calls, as seconds of rendering per
second of audio, and the longest 128-frame call (2.67 ms of audio), each the
best of three runs:

| Response | Length | Cost | Longest 128-frame call |
| --- | --- | --- | --- |
| None | - | 0.0009 | 0.009 ms |
| Cabinet, mono | 20 ms | 0.034 | 0.14 ms |
| Room, stereo | 1.2 s | 0.064 | 0.32 ms |
| Hall, stereo | 4 s | 0.239 | 1.08 ms |

A 4 s stereo hall takes about a quarter of a core; use shorter responses, or one
shared reverb bus fed by sends, for several sources.

Rendering allocates nothing; the state is allocated when the chain is installed.
Replaced chains, and with them their references to prepared responses, are
returned to the control thread and freed by `MixerHandle::poll_event`. As with
other effects, a chain still installed when the `Mixer` itself is dropped is
freed by that drop, so a real-time host should drop the `Mixer` off the audio
thread.

## Tests

`tests/convolution.rs` checks that a click reproduces the response from frame 0
for lengths around the partition size (1, 255, 256, 257, 1000 and 24 000 taps)
with exact zeros after the tail, exact zeros after loud final taps and input
resuming after silence at every phase around the skip points (against a direct
convolution), noise against a direct convolution, the dry/wet blend and gain,
mono and per-channel responses on a stereo mixer, a side-scoped convolution
between mid/side stages with the mid untouched, block-size invariance, ramps of
mix and gain (identical in any block size, dry before, wet after and the blend
during the fade), validation of responses and settings including ids from
another handle and the limit per handle, refused impulse changes, and
allocation-free rendering.

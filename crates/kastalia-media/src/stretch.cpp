/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// C functions over Signalsmith Stretch for interleaved stereo floats. Every function is noexcept,
// so a failed allocation ends the process instead of unwinding into Rust.

#include "signalsmith-stretch/signalsmith-stretch.h"

namespace {

constexpr int CHANNELS = 2;

using Stretch = signalsmith::stretch::SignalsmithStretch<float>;

// One channel of an interleaved buffer, indexed by frame.
template <class Sample>
struct Channel {
  Sample *samples;
  Sample &operator[](int frame) const { return samples[frame * CHANNELS]; }
};

template <class Sample>
struct Interleaved {
  Sample *samples;
  Channel<Sample> operator[](int channel) const { return {samples + channel}; }
};

}  // namespace

extern "C" {

Stretch *kastalia_stretch_new(float rate) noexcept {
  auto *stretch = new Stretch(0L);
  stretch->presetDefault(CHANNELS, rate);
  return stretch;
}

void kastalia_stretch_free(Stretch *stretch) noexcept { delete stretch; }

// The input frames kastalia_stretch_seek needs at this speed.
int kastalia_stretch_seek_length(const Stretch *stretch, float speed) noexcept { return stretch->outputSeekLength(speed); }

// Starts afresh, so the next output frame plays the first input frame. Input continues after `frames`.
void kastalia_stretch_seek(Stretch *stretch, const float *input, int frames) noexcept {
  stretch->outputSeek(Interleaved<const float>{input}, frames);
}

void kastalia_stretch_process(Stretch *stretch, const float *input, int input_frames, float *output, int output_frames) noexcept {
  stretch->process(Interleaved<const float>{input}, input_frames, Interleaved<float>{output}, output_frames);
}

// Writes what is left after the last input and resets.
void kastalia_stretch_flush(Stretch *stretch, float *output, int frames, float speed) noexcept {
  stretch->flush(Interleaved<float>{output}, frames, speed);
}
}

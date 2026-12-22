/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Whisper log-mel spectrogram.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::sync::Arc;

// Third Party Imports
use candle_transformers::models::whisper::{HOP_LENGTH, N_FFT, N_FRAMES};
use rustfft::{Fft, FftPlanner, num_complex::Complex32};

// Local Imports

/* === Constants === */

pub(super) const BINS: usize = 80;
const WIDTH: usize = N_FFT / 2 + 1;
// Little-endian f32 weights, MIT OR Apache-2.0, from Candle's Whisper example.
// https://github.com/huggingface/candle/blob/59f8e903ca80a32ea7f8514b39748fc979e69e82/candle-examples/examples/whisper/melfilters.bytes
const FILTERS: &[u8; BINS * WIDTH * 4] = include_bytes!("melfilters.bytes");

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

pub(super) struct Mel {
    fft: Arc<dyn Fft<f32>>,
    hann: [f32; N_FFT],
    filters: Vec<Vec<(usize, f32)>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Mel {
    pub(super) fn new() -> Self {
        let fft = FftPlanner::new().plan_fft_forward(N_FFT);
        let hann = std::array::from_fn(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N_FFT as f32).cos());
        // Each triangular filter covers only a few FFT bins.
        let filters = FILTERS
            .as_chunks::<{ WIDTH * 4 }>()
            .0
            .iter()
            .map(|row| {
                row.as_chunks::<4>()
                    .0
                    .iter()
                    .enumerate()
                    .filter_map(|(i, bytes)| {
                        let weight = f32::from_le_bytes(*bytes);
                        (weight != 0.0).then_some((i, weight))
                    })
                    .collect()
            })
            .collect();
        Self { fft, hann, filters }
    }

    pub(super) fn compute(&self, samples: &[f32]) -> Vec<f32> {
        // Center each 25 ms Hann window, reflecting at the start and padding
        // the clip to 30 s with silence. Silent frames have log10(1e-10).
        let mut mel = vec![-10.0f32; BINS * N_FRAMES];
        let mut peak = -10.0f32;
        let mut frame = [Complex32::default(); N_FFT];
        let mut scratch = vec![Complex32::default(); self.fft.get_inplace_scratch_len()];
        let frames = (samples.len() + N_FFT / 2).div_ceil(HOP_LENGTH).min(N_FRAMES);
        for t in 0..frames {
            for (i, value) in frame.iter_mut().enumerate() {
                let index = (t * HOP_LENGTH + i).abs_diff(N_FFT / 2);
                *value = Complex32::from(samples.get(index).copied().unwrap_or_default() * self.hann[i]);
            }
            self.fft.process_with_scratch(&mut frame, &mut scratch);
            let power: [f32; WIDTH] = std::array::from_fn(|i| frame[i].norm_sqr());
            for (bin, filter) in self.filters.iter().enumerate() {
                let energy: f32 = filter.iter().map(|&(i, w)| power[i] * w).sum();
                let log = energy.max(1e-10).log10();
                peak = peak.max(log);
                mel[bin * N_FRAMES + t] = log;
            }
        }
        for value in &mut mel {
            *value = value.max(peak - 8.0) / 4.0 + 1.0;
        }
        mel
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centered_unit_impulse_has_flat_power() {
        // At frame 2 every FFT magnitude is one, so energy is the filter row sum.
        let mut input = [0.; 321];
        input[320] = 1.;
        let mel = Mel::new().compute(&input);
        for (bin, expected) in [(0, 0.5988866), (39, 0.5922805), (79, 0.5991603)] {
            assert!((mel[bin * N_FRAMES + 2] - expected).abs() < 1e-5);
        }
        assert!(mel[1] < mel[2] && mel[1] > mel[0]);
        assert_eq!(mel[0], mel[N_FRAMES - 1]);
    }
}

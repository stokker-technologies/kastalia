/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Mono PCM conversion for speech recognition.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports
use cpal::{FromSample, Sample};

// Local Imports
use crate::{Error, Recording, Result};

/* === Constants === */

pub(super) const RATE: u32 = 16_000;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Mono signed 16-bit audio for speech recognition.
#[derive(Debug, PartialEq, Eq)]
pub struct Pcm {
    pub pcm: Vec<i16>,
    /// Always 16 kHz for both attachments and microphone input.
    pub sample_rate: u32,
}

pub(super) struct Converter {
    filter: Option<LowPass>,
    samples: Vec<i16>,
    limit: usize,
    channels: usize,
    rate: u32,
    previous: Option<f32>,
    // Position of the next output sample relative to the previous input frame, in 1/RATE frames.
    phase: u64,
}

// Odd length gives a symmetric kernel with a single centre tap.
const TAPS: usize = 63;

struct LowPass {
    kernel: [f32; TAPS],
    history: [f32; TAPS],
    primed: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl LowPass {
    // Hamming-windowed sinc. Leave a transition band below the 8 kHz output Nyquist frequency.
    fn new(rate: u32) -> Self {
        use std::f64::consts::PI;
        let cutoff = 7000. / f64::from(rate);
        let mut kernel = std::array::from_fn(|i| {
            let x = PI * (i as f64 - (TAPS / 2) as f64);
            let sinc = if x == 0. { 2. * cutoff } else { (2. * cutoff * x).sin() / x };
            let window = 0.54 - 0.46 * (2. * PI * i as f64 / (TAPS - 1) as f64).cos();
            (sinc * window) as f32
        });
        let gain: f32 = kernel.iter().sum();
        for tap in &mut kernel {
            *tap /= gain;
        }
        Self {
            kernel,
            history: [0.; TAPS],
            primed: false,
        }
    }

    fn push(&mut self, sample: f32) -> f32 {
        if !self.primed {
            self.history.fill(sample);
            self.primed = true;
        }
        self.history.copy_within(1.., 0);
        self.history[TAPS - 1] = sample;
        self.history.iter().zip(&self.kernel).map(|(x, tap)| x * tap).sum()
    }
}

impl Converter {
    pub(super) fn new(channels: usize, rate: u32, limit: usize) -> Result<Self> {
        if channels == 0 || rate == 0 {
            return Err(Error::UnsupportedInputConfig);
        }
        let mut samples = Vec::new();
        samples.try_reserve_exact(limit).map_err(|_| Error::InvalidCaptureDuration)?;
        Ok(Self {
            filter: (rate > RATE).then(|| LowPass::new(rate)),
            samples,
            limit,
            channels,
            rate,
            previous: None,
            phase: 0,
        })
    }

    pub(super) fn full(&self) -> bool {
        self.samples.len() == self.limit
    }

    /// Keep interpolation continuous across packet boundaries. Return the peak of this block.
    pub(super) fn push<T: Sample>(&mut self, input: &[T]) -> f32
    where
        f32: FromSample<T>,
    {
        let mut peak = 0f32;
        for frame in input.chunks_exact(self.channels) {
            if self.full() {
                break;
            }
            let mono = frame.iter().map(|&sample| f32::from_sample(sample)).sum::<f32>() / self.channels as f32;
            peak = peak.max(mono.abs());
            let mono = self.filter.as_mut().map_or(mono, |filter| filter.push(mono));
            if let Some(previous) = self.previous.replace(mono) {
                while self.phase <= u64::from(RATE) && !self.full() {
                    let fraction = self.phase as f32 / RATE as f32;
                    self.emit(previous + (mono - previous) * fraction);
                }
                if !self.full() {
                    self.phase -= u64::from(RATE);
                }
            } else {
                self.emit(mono);
            }
        }
        peak.min(1.)
    }

    fn emit(&mut self, sample: f32) {
        self.samples.push((sample * 32768.).round() as i16);
        self.phase += u64::from(self.rate);
    }

    pub(super) fn finish(mut self) -> Pcm {
        // Hold the last sample for the remaining fraction of a frame when upsampling.
        if let Some(last) = self.previous {
            while self.phase < u64::from(RATE) && !self.full() {
                self.emit(last);
            }
        }
        Pcm { pcm: self.samples, sample_rate: RATE }
    }
}

/* === Public Functions === */

/// Decode any playable attachment, stopping at 61 seconds so the recognizer can reject overlong clips.
pub fn decode_for_speech(path: impl AsRef<Path>) -> Result<Pcm> {
    let mut recording = Recording::open(path)?;
    let format = recording.format();
    let mut converter = Converter::new(format.channels, format.rate, 61 * RATE as usize)?;
    while !converter.full() {
        let Some(chunk) = recording.read()? else { break };
        converter.push(&chunk.samples);
    }
    Ok(converter.finish())
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_peak() {
        let mut converter = Converter::new(2, RATE, 5).unwrap();
        assert_eq!(converter.push(&[-1., 1., 0., -0.5f32]), 0.25);
        assert_eq!(converter.push(&[2., 2., -1., -1.]), 1.);
        assert_eq!(converter.push(&[0i16, 0]), 0.);
        assert_eq!(converter.finish().pcm, [0, -8192, i16::MAX, i16::MIN, 0]);
    }

    #[test]
    fn packet_boundaries() {
        let mut converter = Converter::new(1, 8000, 10).unwrap();
        converter.push(&[0i16, 1000]);
        converter.push(&[2000i16]);
        assert_eq!(converter.finish().pcm, [0, 500, 1000, 1500, 2000, 2000]);

        let mut converter = Converter::new(1, 44100, 16001).unwrap();
        for packet in vec![1000i16; 44100].chunks(137) {
            converter.push(packet);
        }
        assert_eq!(converter.finish().pcm, vec![1000; 16000]);
    }

    #[test]
    fn downsampling_rejects_aliases() {
        let rms = |frequency: f32| {
            let mut converter = Converter::new(1, 48000, 16000).unwrap();
            let tone: Vec<_> = (0..48000).map(|i| (std::f32::consts::TAU * frequency * (i as f32 / 48000.)).sin()).collect();
            for packet in tone.chunks(173) {
                converter.push(packet);
            }
            let pcm = converter.finish().pcm;
            assert_eq!(pcm.len(), 16000);
            (pcm.iter().map(|&s| f32::from(s).powi(2)).sum::<f32>() / pcm.len() as f32).sqrt()
        };
        let speech = rms(1000.);
        assert!(speech > 22000.);
        assert!(rms(12000.) < speech * 0.01);
    }

    #[test]
    fn sample_limit() {
        let mut converter = Converter::new(1, 48000, 2).unwrap();
        assert_eq!(converter.push(&[0., 0., 0., 0.5, 1., 1.]), 0.5);
        assert!(converter.full());
        let samples = converter.finish().pcm;
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0], 0);
        assert!(samples[1].abs() < 100);
    }
}

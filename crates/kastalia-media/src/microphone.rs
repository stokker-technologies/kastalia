/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Bounded microphone capture on the default input device.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// Third Party Imports
use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

// Local Imports
use crate::{
    Error, Pcm, Result,
    pcm::{Converter, RATE},
};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Default input device on the system audio host.
pub struct Microphone;

/// A local recording in progress. Dropping the handle closes the stream and discards the audio.
#[must_use]
pub struct Capture {
    started: Instant,
    max: Duration,
    input: Arc<Input>,
    worker: Option<JoinHandle<Result<Pcm>>>,
}

struct Input {
    // Only the callback accesses the buffer until the worker has closed the stream.
    buffer: Mutex<Option<Converter>>,
    peak: AtomicU32,
    ended: OnceLock<Duration>,
    stop: SyncSender<Result<()>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Microphone {
    /// Start recording for up to `max`. Call on a worker thread as macOS may prompt for access.
    pub fn start(max: Duration) -> Result<Capture> {
        Self::start_while(max, || true)?.ok_or(Error::InputDevice)
    }

    /// Like [`Self::start`], but skip opening the device if the caller cancels during a permission prompt.
    pub fn start_while(max: Duration, active: impl Fn() -> bool) -> Result<Option<Capture>> {
        let limit = sample_limit(max)?;
        if !active() {
            return Ok(None);
        }
        #[cfg(target_os = "macos")]
        {
            crate::native::authorize_microphone()?;
            if !active() {
                return Ok(None);
            }
        }
        let device = cpal::default_host().default_input_device().ok_or(Error::NoInputDevice)?;
        let config = device.default_input_config().map_err(input_error)?;
        let converter = Converter::new(config.channels() as usize, config.sample_rate(), limit)?;
        if !active() {
            return Ok(None);
        }
        let capture = Capture::begin(max, converter, |input| {
            let stream = match config.sample_format() {
                SampleFormat::F32 => input.stream::<f32>(device, config),
                SampleFormat::F64 => input.stream::<f64>(device, config),
                SampleFormat::I8 => input.stream::<i8>(device, config),
                SampleFormat::I16 => input.stream::<i16>(device, config),
                SampleFormat::I24 => input.stream::<cpal::I24>(device, config),
                SampleFormat::I32 => input.stream::<i32>(device, config),
                SampleFormat::I64 => input.stream::<i64>(device, config),
                SampleFormat::U8 => input.stream::<u8>(device, config),
                SampleFormat::U16 => input.stream::<u16>(device, config),
                SampleFormat::U24 => input.stream::<cpal::U24>(device, config),
                SampleFormat::U32 => input.stream::<u32>(device, config),
                SampleFormat::U64 => input.stream::<u64>(device, config),
                _ => Err(Error::UnsupportedInputConfig),
            }?;
            if active() {
                stream.play().map_err(input_error)?;
            }
            Ok(stream)
        })?;
        Ok(active().then_some(capture))
    }
}

impl Input {
    fn stream<T: SizedSample>(self: &Arc<Self>, device: cpal::Device, config: cpal::SupportedStreamConfig) -> Result<cpal::Stream>
    where
        f32: FromSample<T>,
    {
        let input = self.clone();
        let stop = self.stop.clone();
        device
            .build_input_stream(
                config.config(),
                move |data: &[T], _| input.record(data),
                move |error| {
                    if !matches!(error.kind(), cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::Xrun) {
                        let _ = stop.try_send(Err(input_error(error)));
                    }
                },
                None,
            )
            .map_err(input_error)
    }

    fn record<T: SizedSample>(&self, data: &[T])
    where
        f32: FromSample<T>,
    {
        let Ok(mut buffer) = self.buffer.try_lock() else { return };
        let Some(converter) = buffer.as_mut() else { return };
        let peak = converter.push(data);
        self.peak.store(peak.to_bits(), Ordering::Relaxed);
        if converter.full() {
            let _ = self.stop.try_send(Ok(()));
        }
    }
}

impl Capture {
    fn begin<S: Send + 'static>(max: Duration, converter: Converter, open: impl FnOnce(&Arc<Input>) -> Result<S>) -> Result<Self> {
        let (stop, end) = mpsc::sync_channel(1);
        let input = Arc::new(Input {
            buffer: Mutex::new(Some(converter)),
            peak: AtomicU32::new(0),
            ended: OnceLock::new(),
            stop,
        });
        let stream = open(&input)?;
        let started = Instant::now();
        let state = input.clone();
        // Tear down off the audio callback, even when the device stops delivering samples.
        let worker = thread::Builder::new()
            .name("microphone".into())
            .spawn(move || {
                let result = end.recv_timeout(max.saturating_sub(started.elapsed())).unwrap_or(Ok(()));
                let _ = state.ended.set(started.elapsed().min(max));
                drop(stream);
                result?;
                let converter = state.buffer.lock().map_err(|_| Error::InputDevice)?.take().ok_or(Error::InputDevice)?;
                Ok(converter.finish())
            })
            .map_err(|_| Error::InputDevice)?;
        Ok(Self {
            started,
            max,
            input,
            worker: Some(worker),
        })
    }

    /// True after reaching the limit or encountering a device error. Call [`Self::stop`] for the result.
    pub fn is_finished(&self) -> bool {
        self.input.ended.get().is_some()
    }

    /// Absolute peak of the latest input block from zero to one, or zero after capture ends.
    pub fn level(&self) -> f32 {
        if self.is_finished() { 0. } else { f32::from_bits(self.input.peak.load(Ordering::Relaxed)) }
    }

    /// Time since capture started, frozen when capture ends.
    pub fn elapsed(&self) -> Duration {
        self.input.ended.get().copied().unwrap_or_else(|| self.started.elapsed().min(self.max))
    }

    /// Close the microphone and return mono, signed 16-bit audio at 16 kHz. Joins the device worker.
    pub fn stop(mut self) -> Result<Pcm> {
        let _ = self.input.stop.try_send(Ok(()));
        self.worker.take().unwrap().join().map_err(|_| Error::InputDevice)?
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Cancellation only signals the device worker. It owns and disposes of the stream
        // and buffer, even if the caller disappears during a slow driver shutdown.
        if self.worker.is_some() {
            let _ = self.input.stop.try_send(Ok(()));
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn sample_limit(max: Duration) -> Result<usize> {
    let samples = max.as_nanos() * u128::from(RATE) / 1_000_000_000;
    usize::try_from(samples).ok().filter(|&n| n > 0).ok_or(Error::InvalidCaptureDuration)
}

fn input_error(error: cpal::Error) -> Error {
    use cpal::ErrorKind::*;
    match error.kind() {
        DeviceNotAvailable | HostUnavailable => Error::NoInputDevice,
        PermissionDenied => Error::MicrophonePermissionDenied,
        InvalidInput | UnsupportedConfig | UnsupportedOperation => Error::UnsupportedInputConfig,
        _ => Error::InputDevice,
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_limit() {
        assert!(sample_limit(Duration::ZERO).is_err());
        assert!(sample_limit(Duration::MAX).is_err());
        let limit = sample_limit(Duration::from_micros(250)).unwrap();
        // Closing the fake stream disconnects the receiver. No audio hardware or sleeps.
        let (stream, closed) = mpsc::channel::<()>();
        let capture = Capture::begin(Duration::from_secs(60), Converter::new(1, RATE, limit).unwrap(), |_| Ok(stream)).unwrap();
        capture.input.record(&[0i16, -16384]);
        assert_eq!(capture.level(), 0.5);
        assert!(!capture.is_finished());
        capture.input.record(&[1i16, 2, 3, 4]);
        assert!(closed.recv().is_err());
        assert!(capture.is_finished());
        assert_eq!(capture.level(), 0.);
        assert_eq!(capture.elapsed(), *capture.input.ended.get().unwrap());
        let audio = capture.stop().unwrap();
        assert_eq!(audio.sample_rate, 16000);
        assert_eq!(audio.pcm, [0, -16384, 1, 2]);
    }

    #[test]
    fn cancel_capture() {
        // The fake driver's destructor waits until the caller has returned from cancellation.
        struct SlowStream(mpsc::Receiver<()>, mpsc::Sender<bool>);
        impl Drop for SlowStream {
            fn drop(&mut self) {
                let released = self.0.recv_timeout(Duration::from_secs(2)).is_ok();
                self.1.send(released).unwrap();
            }
        }
        let (release, wait) = mpsc::channel();
        let (done, closed) = mpsc::channel();
        let capture =
            Capture::begin(Duration::from_secs(60), Converter::new(1, RATE, 100).unwrap(), |_| Ok(SlowStream(wait, done))).unwrap();
        drop(capture);
        release.send(()).unwrap();
        assert!(closed.recv_timeout(Duration::from_secs(2)).unwrap());
    }

    #[test]
    fn device_errors() {
        use cpal::ErrorKind::*;
        assert!(matches!(input_error(cpal::Error::new(PermissionDenied)), Error::MicrophonePermissionDenied));
        assert!(matches!(input_error(cpal::Error::new(DeviceNotAvailable)), Error::NoInputDevice));
        assert!(matches!(input_error(cpal::Error::new(UnsupportedConfig)), Error::UnsupportedInputConfig));
    }
}

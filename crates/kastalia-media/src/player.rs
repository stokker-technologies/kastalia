/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A single producer feeds a real-time consumer.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

// Third Party Imports
use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rtrb::{Consumer, RingBuffer};
use rubato::{Async, FixedAsync, Resampler, SincInterpolationParameters, audioadapter_buffers::direct::InterleavedSlice};

// Local Imports
use crate::{Error, Format, Recording, Result};

/* === Constants === */

const BLOCK: usize = 512;
const WAIT: Duration = Duration::from_millis(20);
const PAUSED_WAIT: Duration = Duration::from_millis(250);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One playback session. Dropping the handle stops the worker and closes its stream.
pub struct Player {
    commands: Sender<Command>,
    pub events: Receiver<Event>,
    state: Arc<State>,
}

#[derive(Default)]
struct State {
    playing: AtomicBool,
    stopped: AtomicBool,
    failed: AtomicBool,
    delivered: AtomicU64,
}

struct Callback {
    frames: Consumer<[f32; 2]>,
    state: Arc<State>,
}

struct Device(cpal::Device, cpal::SupportedStreamConfig);

/* === Enums === */

#[derive(Debug)]
pub enum Event {
    Ready(Format),
    Ended,
    Failed(Error),
}

enum Command {
    PlaybackChanged,
    Stop,
}

/* === Traits === */

trait Output {
    type Stream;
    fn rate(&self) -> u32;
    fn start(self, callback: Callback) -> Result<Self::Stream>;
}

/* === Implementations === */

impl Player {
    /// Open paused. The worker reports initialization through the event channel.
    pub fn open(path: impl Into<PathBuf>) -> Self {
        Self::spawn(path.into(), Device::open)
    }

    fn spawn<O: Output>(path: PathBuf, output: impl FnOnce() -> Result<O> + Send + 'static) -> Self {
        let (commands, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let state = Arc::new(State::default());
        let shared = state.clone();
        thread::spawn(move || {
            if let Err(error) = run(path, output, rx, &tx, shared) {
                let _ = tx.send(Event::Failed(error));
            }
        });
        Self { commands, events, state }
    }

    /// Resume consuming the buffered frames.
    pub fn play(&self) {
        self.state.playing.store(true, Ordering::Release);
        let _ = self.commands.send(Command::PlaybackChanged);
    }

    /// Hold the next frame and output silence.
    pub fn pause(&self) {
        self.state.playing.store(false, Ordering::Release);
        let _ = self.commands.send(Command::PlaybackChanged);
    }

    /// Silence the callback and let the worker close the stream.
    pub fn stop(self) {
        drop(self)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.state.playing.store(false, Ordering::Release);
        self.state.stopped.store(true, Ordering::Release);
        let _ = self.commands.send(Command::Stop);
    }
}

impl Callback {
    fn fill<T: SizedSample + FromSample<f32>>(&mut self, data: &mut [T], channels: usize) {
        data.fill(T::EQUILIBRIUM);
        if !self.state.playing.load(Ordering::Acquire) {
            return;
        }
        let mut count = 0;
        for frame in data.chunks_exact_mut(channels) {
            let Ok([left, right]) = self.frames.pop() else { break };
            if channels == 1 {
                frame[0] = T::from_sample((left + right) * 0.5)
            } else {
                frame[0] = T::from_sample(left);
                frame[1] = T::from_sample(right);
            }
            count += 1;
        }
        self.state.delivered.fetch_add(count, Ordering::Release);
    }
}

impl Device {
    fn open() -> Result<Self> {
        let device = cpal::default_host().default_output_device().ok_or(Error::NoDevice)?;
        let config = device.default_output_config().map_err(|_| Error::Device)?;
        Ok(Self(device, config))
    }

    fn stream<T: SizedSample + FromSample<f32>>(self, mut callback: Callback) -> Result<cpal::Stream> {
        let channels = self.1.channels() as usize;
        if channels == 0 {
            return Err(Error::Device);
        }
        let state = callback.state.clone();
        let stream = self
            .0
            .build_output_stream(
                self.1.config(),
                move |data: &mut [T], _| callback.fill(data, channels),
                move |error| {
                    if stops_stream(error.kind()) {
                        state.failed.store(true, Ordering::Release);
                    }
                },
                None,
            )
            .map_err(|_| Error::Device)?;
        stream.play().map_err(|_| Error::Device)?;
        Ok(stream)
    }
}

impl Output for Device {
    type Stream = cpal::Stream;
    fn rate(&self) -> u32 {
        self.1.sample_rate()
    }
    fn start(self, callback: Callback) -> Result<Self::Stream> {
        match self.1.sample_format() {
            SampleFormat::F32 => self.stream::<f32>(callback),
            SampleFormat::F64 => self.stream::<f64>(callback),
            SampleFormat::I8 => self.stream::<i8>(callback),
            SampleFormat::I16 => self.stream::<i16>(callback),
            SampleFormat::I24 => self.stream::<cpal::I24>(callback),
            SampleFormat::I32 => self.stream::<i32>(callback),
            SampleFormat::I64 => self.stream::<i64>(callback),
            SampleFormat::U8 => self.stream::<u8>(callback),
            SampleFormat::U16 => self.stream::<u16>(callback),
            SampleFormat::U24 => self.stream::<cpal::U24>(callback),
            SampleFormat::U32 => self.stream::<u32>(callback),
            SampleFormat::U64 => self.stream::<u64>(callback),
            _ => Err(Error::Device),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn stops_stream(kind: cpal::ErrorKind) -> bool {
    use cpal::ErrorKind::*;
    matches!(kind, DeviceNotAvailable | HostUnavailable | PermissionDenied | ResourceExhausted | StreamInvalidated | BackendError | Other)
}

fn resampler(ratio: f64) -> Result<Async<f32>> {
    // Rubato Scales The Windowed Sinc Cutoff To The Lower Nyquist Frequency
    Async::new_sinc(ratio, 1., &SincInterpolationParameters::default(), BLOCK, 2, FixedAsync::Input).map_err(|_| Error::Device)
}

fn run<O: Output>(
    path: PathBuf, output: impl FnOnce() -> Result<O>, commands: Receiver<Command>, events: &Sender<Event>, state: Arc<State>,
) -> Result<()> {
    let mut recording = Recording::open(path)?;
    let format = recording.format;
    if state.stopped.load(Ordering::Acquire) {
        return Ok(());
    }
    let output = output()?;
    if state.stopped.load(Ordering::Acquire) {
        return Ok(());
    }
    let rate = output.rate();
    if !(8000..=384000).contains(&rate) {
        return Err(Error::Device);
    }
    let (mut producer, frames) = RingBuffer::new(rate as usize / 3);

    let _stream = output.start(Callback { frames, state: state.clone() })?;
    let ratio = rate as f64 / format.rate as f64;
    let mut converter = if rate == format.rate { None } else { Some(resampler(ratio)?) };
    let mut skip = converter.as_ref().map_or(0, Resampler::output_delay);
    let mut input = Vec::new();
    let mut scratch = vec![0.; 2 * converter.as_ref().map_or(0, Resampler::output_frames_max)];
    let mut pending = Vec::new().into_iter();
    let mut total = 0u64;
    let mut written = 0u64;
    let mut eof = false;
    let _ = events.send(Event::Ready(format));
    loop {
        if state.stopped.load(Ordering::Acquire) {
            return Ok(());
        }
        if state.failed.load(Ordering::Acquire) {
            return Err(Error::Device);
        }
        let target = (total as f64 * ratio).round() as u64;
        let done = eof && written >= target;
        if done && state.delivered.load(Ordering::Acquire) == written {
            if written == 0 {
                return Err(Error::Damaged);
            }
            let _ = events.send(Event::Ended);
            return Ok(());
        }
        let wait = if !done && !producer.is_full() {
            Duration::ZERO
        } else if state.playing.load(Ordering::Acquire) {
            WAIT
        } else {
            PAUSED_WAIT
        };
        match commands.recv_timeout(wait) {
            Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Ok(Command::PlaybackChanged) | Err(RecvTimeoutError::Timeout) => {}
        }
        if done || producer.is_full() {
            continue;
        }
        if pending.len() == 0 {
            while input.len() < BLOCK * 2 && !eof {
                if let Some(chunk) = recording.read()? {
                    for frame in chunk.samples.chunks_exact(format.channels) {
                        input.extend(mix(frame));
                        total += 1;
                    }
                } else {
                    eof = true
                }
            }
            if let Some(converter) = &mut converter {
                input.resize(input.len().max(BLOCK * 2), 0.);
                let src = InterleavedSlice::new(&input, 2, BLOCK).map_err(|_| Error::Device)?;
                let mut dst = InterleavedSlice::new_mut(&mut scratch, 2, converter.output_frames_max()).map_err(|_| Error::Device)?;
                let (_, n) = converter.process_into_buffer(&src, &mut dst, None).map_err(|_| Error::Device)?;
                input.drain(..BLOCK * 2);
                let start = skip.min(n);
                skip -= start;
                pending = scratch[start * 2..n * 2].as_chunks::<2>().0.to_vec().into_iter();
            } else {
                pending = input.as_chunks::<2>().0.to_vec().into_iter();
                input.clear();
            }
        }
        let remaining = ((total as f64 * ratio).round() as u64).saturating_sub(written);
        for frame in pending.by_ref().take(producer.slots().min(remaining as usize)) {
            producer.push(frame.map(|s| if s.is_finite() { s.clamp(-1., 1.) } else { 0. })).map_err(|_| Error::Device)?;
            written += 1;
        }
    }
}

fn mix(frame: &[f32]) -> [f32; 2] {
    match *frame {
        [m] => [m, m],
        [l, r] => [l, r],
        [l, r, sl, sr] => [(l + 0.7 * sl) / 1.7, (r + 0.7 * sr) / 1.7],
        [l, r, c, ref rest @ ..] => {
            // Omit LFE And Share The Centre Between Front Channels
            let surround = if rest.len() >= 3 { &rest[1..] } else { rest };
            let mut out = [l + 0.707 * c, r + 0.707 * c];
            for (i, &sample) in surround.iter().enumerate() {
                out[i % 2] += 0.707 * sample;
            }
            out.map(|s| s / (1.707 + 0.707 * surround.len().div_ceil(2) as f32))
        }
        _ => [0.; 2],
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Standard Library Imports
    use std::time::Instant;

    // Local Imports
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(5);

    struct Fake(u32, Sender<Callback>);
    impl Output for Fake {
        type Stream = ();
        fn rate(&self) -> u32 {
            self.0
        }
        fn start(self, callback: Callback) -> Result<()> {
            self.1.send(callback).map_err(|_| Error::Device)
        }
    }

    fn start(rate: u32) -> (Player, Callback) {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sine.flac");
        let (tx, rx) = mpsc::channel();
        let player = Player::spawn(path, move || Ok(Fake(rate, tx)));
        assert!(matches!(player.events.recv_timeout(TIMEOUT), Ok(Event::Ready(Format { rate: 44100, .. }))));
        (player, rx.recv_timeout(TIMEOUT).unwrap())
    }

    fn wait(mut ready: impl FnMut() -> bool) {
        let start = Instant::now();
        while !ready() {
            assert!(start.elapsed() < TIMEOUT);
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn resample_pause_and_drain() {
        let (player, mut callback) = start(48000);
        wait(|| callback.frames.slots() >= 1000);
        player.play();
        wait(|| callback.state.playing.load(Ordering::Acquire));
        let mut samples = vec![0f32; 48000];
        callback.fill(&mut samples[..1000], 1);
        player.pause();
        assert!(!callback.state.playing.load(Ordering::Acquire));
        let mut silence = [0u16; 128];
        callback.fill(&mut silence, 2);
        assert_eq!(silence, [32768; 128]);
        assert_eq!(callback.state.delivered.load(Ordering::Acquire), 1000);
        player.play();
        wait(|| callback.state.playing.load(Ordering::Acquire));
        for batch in samples[1000..47999].chunks_mut(1000) {
            wait(|| callback.frames.slots() >= batch.len());
            callback.fill(batch, 1);
        }
        wait(|| !callback.frames.is_empty());
        assert!(player.events.recv_timeout(WAIT * 3).is_err());
        callback.fill(&mut samples[47999..], 1);
        assert!(matches!(player.events.recv_timeout(TIMEOUT), Ok(Event::Ended)));
        let crossings = samples.windows(2).filter(|w| w[0] <= 0. && w[1] > 0.).count();
        assert!(crossings.abs_diff(440) <= 2, "{crossings}");
        assert!(callback.frames.is_empty());
    }

    #[test]
    fn drop_while_full() {
        let (player, mut callback) = start(44100);
        player.play();
        wait(|| callback.frames.slots() == 14700);
        let start = Instant::now();
        drop(player);
        assert!(start.elapsed() < Duration::from_millis(500));
        let mut silence = [1f32; 64];
        callback.fill(&mut silence, 2);
        assert_eq!(silence, [0.; 64]);
        assert_eq!(callback.frames.slots(), 14700);
    }

    #[test]
    fn callback_errors() {
        use cpal::ErrorKind::*;
        for kind in [Xrun, RealtimeDenied, DeviceChanged, DeviceBusy] {
            assert!(!stops_stream(kind));
        }
        for kind in [DeviceNotAvailable, StreamInvalidated, BackendError, HostUnavailable, PermissionDenied, ResourceExhausted, Other] {
            assert!(stops_stream(kind));
        }
    }

    #[test]
    fn drop_during_slow_open() {
        struct Slow(Sender<()>, Receiver<()>);
        impl Output for Slow {
            type Stream = Sender<()>;
            fn rate(&self) -> u32 {
                44100
            }
            fn start(self, callback: Callback) -> Result<Self::Stream> {
                self.0.send(()).unwrap();
                self.1.recv_timeout(TIMEOUT).unwrap();
                assert!(!callback.state.playing.load(Ordering::Acquire));
                Ok(self.0)
            }
        }
        let (started, stream) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sine.flac");
        let player = Player::spawn(path, move || Ok(Slow(started, gate)));
        player.play();
        stream.recv_timeout(TIMEOUT).unwrap();
        let start = Instant::now();
        drop(player);
        assert!(start.elapsed() < Duration::from_millis(100));
        release.send(()).unwrap();
        assert_eq!(stream.recv_timeout(Duration::from_secs(1)), Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn downsample_rejects_aliases() {
        for frequency in [1000., 30000.] {
            let mut converter = resampler(44100. / 96000.).unwrap();
            let cap = converter.output_frames_max();
            let mut scratch = vec![0f32; cap * 2];
            let mut power = 0.;
            let mut count = 0;
            for block in 0..40 {
                let input: Vec<_> = (block * BLOCK..(block + 1) * BLOCK)
                    .flat_map(|i| [(std::f64::consts::TAU * frequency * i as f64 / 96000.).sin() as f32; 2])
                    .collect();
                let src = InterleavedSlice::new(&input, 2, BLOCK).unwrap();
                let mut dst = InterleavedSlice::new_mut(&mut scratch, 2, cap).unwrap();
                let (_, frames) = converter.process_into_buffer(&src, &mut dst, None).unwrap();
                if block > 1 {
                    power += scratch[..frames * 2].iter().map(|&s| f64::from(s).powi(2)).sum::<f64>();
                    count += frames;
                }
            }
            let db = 10. * (power / count as f64).log10();
            eprintln!("{frequency} Hz gain {db:.3} dB");
            if frequency > 22050. { assert!(db <= -60.) } else { assert!(db.abs() <= 0.5) }
        }
    }

    #[test]
    fn lost_device() {
        let (player, callback) = start(44100);
        callback.state.failed.store(true, Ordering::Release);
        assert!(matches!(player.events.recv_timeout(TIMEOUT), Ok(Event::Failed(Error::Device))));
    }

    #[test]
    fn channel_layouts() {
        assert_eq!(mix(&[0.3]), [0.3; 2]);
        assert_eq!(mix(&[0.2, -0.3]), [0.2, -0.3]);
        assert_eq!(mix(&[0., 0., 0., 1., 0., 0.]), [0.; 2]);
        let centre = mix(&[0., 0., 1., 0., 0., 0.]);
        assert!(centre[0] > 0. && centre[0] == centre[1]);
        let sides = mix(&[0., 0., 0., 0., 1., 0., 1., 0.]);
        assert!(sides[0] > 0. && sides[1] == 0.);
    }
}

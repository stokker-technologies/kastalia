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
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

// Third Party Imports
use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use rtrb::{Consumer, RingBuffer};
use rubato::{Async, FixedAsync, Resampler, SincInterpolationParameters, audioadapter_buffers::direct::InterleavedSlice};

// Local Imports
use crate::{Error, Format, Recording, Result, stretch::Stretch};

/* === Constants === */

const BLOCK: usize = 512;
const WAIT: Duration = Duration::from_millis(20);
const IDLE: Duration = Duration::from_secs(2);
const MAX_LATENCY: Duration = Duration::from_millis(500);

/// Playback rates offered by the player controls.
pub const SPEEDS: [f32; 9] = [0.5, 0.75, 1., 1.25, 1.5, 1.75, 2., 2.5, 3.];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One playback session. Dropping the handle stops the worker and closes its stream.
pub struct Player {
    commands: SyncSender<()>,
    pub events: Receiver<Event>,
    state: Arc<State>,
}

#[derive(Default)]
struct State {
    playing: AtomicBool,
    stopped: AtomicBool,
    failed: AtomicBool,
    ended: Mutex<bool>,
    wake: OnceLock<SyncSender<()>>,
    generation: AtomicU64,
    target: AtomicU64,
    duration: AtomicU64,
    speed: AtomicU32,
    volume: AtomicU32,
    frozen: AtomicU64,
    timeline: OnceLock<Timeline>,
    origin: OnceLock<Instant>,
    #[cfg(test)]
    advance: AtomicU64,
    #[cfg(test)]
    before_store: OnceLock<fn(&State)>,
    #[cfg(test)]
    interrupt_at: AtomicU64,
}

/// A shareable read handle independent of the event receiver.
#[derive(Clone)]
pub struct Clock(Arc<State>);

struct Timeline {
    rate: u32,
    history: Vec<AtomicU64>,
    heard: AtomicU64,
    filling: AtomicBool,
    sequence: AtomicU64,
    snapshots: [Snapshot; 2],
}

#[derive(Default)]
struct Snapshot {
    delivered: AtomicU64,
    deadline: AtomicU64,
    generation: AtomicU64,
}

struct Frame {
    samples: [f32; 2],
    position: u64,
    generation: u64,
    speed: f32,
}

struct Callback {
    frames: Consumer<Frame>,
    state: Arc<State>,
    generation: u64,
    gain: f32,
    fading: bool,
    last: [f32; 2],
    speed: f32,
    correction: [f32; 2],
    blend: usize,
}

struct Device(cpal::Device, cpal::SupportedStreamConfig);

struct Source {
    rate: u32,
    ratio: f64,
    converter: Option<Async<f32>>,
    skip: usize,
    input: Vec<f32>,
    scratch: Vec<f32>,
    total: u64,
    converted: u64,
    eof: bool,
    ready: VecDeque<[f32; 2]>,
    stretch: Option<Stretch>,
    speed: f32,
    cursor: f64,
}

/* === Enums === */

#[derive(Debug)]
pub enum Event {
    Ready(Format),
    Ended,
    Failed(Error),
}

/* === Traits === */

trait Output {
    type Stream;
    fn active(stream: &Self::Stream, playing: bool) -> Result<()>;
    fn rate(&self) -> u32;
    fn start(self, callback: Callback) -> Result<Self::Stream>;
}

/* === Implementations === */

impl Player {
    /// Open paused. The worker reports initialization through the event channel.
    pub fn open(path: impl Into<PathBuf>) -> Self {
        Self::open_at(path, Duration::ZERO, 1., 1.)
    }

    /// Open paused with the controls saved before a device failure.
    pub fn open_at(path: impl Into<PathBuf>, position: Duration, speed: f32, volume: f32) -> Self {
        Self::spawn(path.into(), Device::open, position, speed, volume)
    }

    fn spawn<O: Output>(
        path: PathBuf, output: impl FnOnce() -> Result<O> + Send + 'static, position: Duration, speed: f32, volume: f32,
    ) -> Self {
        let (commands, rx) = mpsc::sync_channel(1);
        let (tx, events) = mpsc::channel();
        let state = Arc::new(State::default());
        state.wake.set(commands.clone()).unwrap();
        state.origin.set(Instant::now()).unwrap();
        state.duration.store(u64::MAX, Ordering::Release);
        state.target.store(nanos(position), Ordering::Release);
        state.frozen.store(nanos(position), Ordering::Release);
        state.speed.store(clamp_speed(speed).to_bits(), Ordering::Release);
        state.volume.store(clamp_volume(volume).to_bits(), Ordering::Release);
        let shared = state.clone();
        thread::spawn(move || {
            if let Err(error) = run(path, output, rx, &tx, shared.clone()) {
                shared.freeze();
                let _ = tx.send(Event::Failed(error));
            }
        });
        Self { commands, events, state }
    }

    /// Transfer the event receiver to a thread that waits in recv.
    pub fn take_events(&mut self) -> Receiver<Event> {
        std::mem::replace(&mut self.events, mpsc::channel().1)
    }

    /// Resume consuming the buffered frames.
    pub fn play(&self) {
        let mut ended = self.state.ended.lock().unwrap();
        if *ended {
            self.state.request_seek(Duration::ZERO, &mut ended);
        }
        #[cfg(test)]
        if let Some(hook) = self.state.before_store.get() {
            hook(&self.state);
        }
        self.state.playing.store(true, Ordering::Release);
        let _ = self.commands.try_send(());
    }

    /// Hold the next frame and output silence.
    pub fn pause(&self) {
        self.state.freeze();
        let _ = self.commands.try_send(());
    }

    /// Read the audible media time without waiting for the worker.
    pub fn position(&self) -> Duration {
        Duration::from_nanos(self.state.position())
    }

    /// Share the audible clock with another thread.
    pub fn clock(&self) -> Clock {
        Clock(self.state.clone())
    }

    /// Replace any outstanding seek and preserve the playback state.
    pub fn seek(&self, position: Duration) {
        let mut ended = self.state.ended.lock().unwrap();
        self.state.request_seek(position, &mut ended);
        let _ = self.commands.try_send(());
    }

    /// Square the slider value for finer control at low listening levels.
    pub fn set_volume(&self, volume: f32) {
        self.state.volume.store(clamp_volume(volume).to_bits(), Ordering::Release);
    }

    /// Change pitch-preserving playback speed between 0.5 and 3 times normal.
    pub fn set_speed(&self, speed: f32) {
        self.state.speed.store(clamp_speed(speed).to_bits(), Ordering::Release);
        let _ = self.commands.try_send(());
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
        let _ = self.commands.try_send(());
    }
}

impl State {
    fn now(&self) -> u64 {
        #[cfg(not(test))]
        let now = nanos(self.origin.get().unwrap().elapsed());
        #[cfg(test)]
        let now = self.advance.load(Ordering::Acquire);
        now
    }

    fn device_failed(&self) {
        self.failed.store(true, Ordering::Release);
        let _ = self.wake.get().unwrap().try_send(());
    }

    fn request_seek(&self, position: Duration, ended: &mut bool) {
        let target = nanos(position).min(self.duration.load(Ordering::Acquire));
        self.target.store(target, Ordering::Release);
        self.frozen.store(target, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
        *ended = false;
    }

    fn freeze(&self) {
        let _ended = self.ended.lock().unwrap();
        if self.playing.load(Ordering::Acquire) {
            let position = self.position();
            #[cfg(test)]
            if let Some(hook) = self.before_store.get() {
                hook(self);
            }
            self.frozen.store(position, Ordering::Release);
            self.playing.store(false, Ordering::Release);
        }
    }

    fn position(&self) -> u64 {
        let generation = self.generation.load(Ordering::Acquire);
        let fallback = self.frozen.load(Ordering::Acquire).min(self.duration.load(Ordering::Acquire));
        if !self.playing.load(Ordering::Acquire) {
            return fallback;
        }
        let Some(map) = self.timeline.get() else { return fallback };
        loop {
            let seq = map.sequence.load(Ordering::Acquire);
            let snapshot = &map.snapshots[seq as usize % 2];
            if snapshot.generation.load(Ordering::Acquire) != generation {
                return fallback;
            }
            let end = snapshot.delivered.load(Ordering::Acquire);
            let latency = snapshot.deadline.load(Ordering::Acquire).saturating_sub(self.now());
            let pending = (latency * u64::from(map.rate) + 500_000_000) / 1_000_000_000;
            let index = end.saturating_sub(pending);
            let index = index.max(map.heard.fetch_max(index, Ordering::AcqRel));
            let value = map.history[index as usize % map.history.len()].load(Ordering::Acquire);
            if seq == map.sequence.load(Ordering::Acquire) {
                return value.max(fallback);
            }
        }
    }
}

impl Clock {
    /// Return the same media time as the player.
    pub fn position(&self) -> Duration {
        Duration::from_nanos(self.0.position())
    }
}

impl Callback {
    fn fill<T: SizedSample + FromSample<f32>>(&mut self, data: &mut [T], channels: usize, latency: Duration) {
        data.fill(T::EQUILIBRIUM);
        let state = &self.state;
        if state.stopped.load(Ordering::Acquire) {
            return;
        }
        let map = state.timeline.get().unwrap();
        let ramp = map.rate as usize / 200;
        let step = 1. / ramp as f32;
        let generation = state.generation.load(Ordering::Acquire);
        let seq = map.sequence.load(Ordering::Acquire);
        let previous = &map.snapshots[seq as usize % 2];
        let mut end = previous.delivered.load(Ordering::Acquire);
        let start = end;

        if self.generation != generation {
            self.generation = generation;
            self.fading = self.gain > 0.;
            self.blend = 0;
        }
        while self.frames.peek().is_ok_and(|f| f.generation < generation) {
            let _ = self.frames.pop();
        }
        let playing = state.playing.load(Ordering::Acquire);
        let volume = f32::from_bits(state.volume.load(Ordering::Acquire));

        // Limit Writes To The Spare History Beyond The Previous Latency Window
        map.filling.store(true, Ordering::Release);
        for frame in data.chunks_exact_mut(channels).take(map.rate as usize / 2) {
            #[cfg(test)]
            if state.interrupt_at.load(Ordering::Relaxed) == end + 1 {
                state.interrupt_at.store(0, Ordering::Relaxed);
                state.generation.fetch_add(1, Ordering::Release);
            }
            // Only Media Frames Advance The Clock. Hold The Last Sample During A Fade.
            let available = playing
                && !self.fading
                && generation == state.generation.load(Ordering::Acquire)
                && self.frames.peek().is_ok_and(|next| next.generation == generation);
            if available {
                let next = self.frames.pop().unwrap();
                end += 1;
                map.history[end as usize % map.history.len()].store(next.position, Ordering::Release);
                if self.speed != next.speed && self.gain > 0. {
                    self.correction = std::array::from_fn(|i| self.last[i] - next.samples[i]);
                    self.blend = ramp;
                }
                self.speed = next.speed;
                self.last = next.samples;
                if self.blend > 0 {
                    for (sample, offset) in self.last.iter_mut().zip(self.correction) {
                        *sample = (*sample + offset * self.blend as f32 * step).clamp(-1., 1.);
                    }
                    self.blend -= 1;
                }
                let target = volume * volume;
                self.gain += (target - self.gain).clamp(-step, step);
            } else {
                if self.gain == 0. {
                    break;
                }
                self.gain = (self.gain - step).max(0.);
                if self.gain < step * 0.01 {
                    self.gain = 0.;
                }
                self.fading = self.gain > 0.;
            }
            let [left, right] = self.last.map(|s| s * self.gain);
            if channels == 1 {
                frame[0] = T::from_sample((left + right) * 0.5)
            } else {
                frame[0] = T::from_sample(left);
                frame[1] = T::from_sample(right);
            }
        }
        if end != start {
            // Publish A Complete Snapshot Without Making Readers Wait For The Callback
            let snapshot = &map.snapshots[(seq + 1) as usize % 2];
            if previous.generation.load(Ordering::Acquire) != generation {
                map.history[start as usize % map.history.len()].store(state.target.load(Ordering::Acquire), Ordering::Release);
                map.heard.fetch_max(start, Ordering::AcqRel);
            }
            snapshot.generation.store(generation, Ordering::Release);
            let delay = if latency <= MAX_LATENCY { nanos(latency) } else { 0 };
            snapshot.deadline.store(state.now() + delay, Ordering::Release);
            snapshot.delivered.store(end, Ordering::Release);
            map.sequence.store(seq + 1, Ordering::Release);
        }
        map.filling.store(false, Ordering::Release);
    }
}

impl Drop for Callback {
    fn drop(&mut self) {
        if !self.state.stopped.load(Ordering::Acquire) {
            self.state.device_failed();
        }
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
                move |data: &mut [T], info| {
                    let ts = info.timestamp();
                    callback.fill(data, channels, ts.playback.duration_since(ts.callback))
                },
                move |error| {
                    if stops_stream(error.kind()) {
                        state.device_failed();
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
    fn active(stream: &Self::Stream, playing: bool) -> Result<()> {
        if playing { stream.play() } else { stream.pause() }.map_err(|_| Error::Device)
    }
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

impl Source {
    fn new(format: Format, rate: u32) -> Result<Self> {
        let ratio = rate as f64 / format.rate as f64;
        let converter = if rate == format.rate { None } else { Some(resampler(ratio)?) };
        Ok(Self {
            rate,
            ratio,
            skip: converter.as_ref().map_or(0, Resampler::output_delay),
            scratch: vec![0.; 2 * converter.as_ref().map_or(0, Resampler::output_frames_max)],
            converter,
            input: Vec::new(),
            total: 0,
            converted: 0,
            eof: false,
            ready: Default::default(),
            stretch: None,
            speed: 1.,
            cursor: 0.,
        })
    }

    fn buffer(&mut self, recording: &mut Recording, count: usize) -> Result<()> {
        let channels = recording.format.channels;
        while self.ready.len() < count {
            while self.input.len() < BLOCK * 2 && !self.eof {
                if let Some(chunk) = recording.read()? {
                    for frame in chunk.samples.chunks_exact(channels) {
                        self.input.extend(mix(frame));
                        self.total += 1;
                    }
                } else {
                    self.eof = true;
                }
            }
            let remaining = ((self.total as f64 * self.ratio).round() as u64).saturating_sub(self.converted);
            if self.eof && remaining == 0 {
                break;
            }
            if let Some(converter) = &mut self.converter {
                self.input.resize(self.input.len().max(BLOCK * 2), 0.);
                let src = InterleavedSlice::new(&self.input, 2, BLOCK).map_err(|_| Error::Device)?;
                let mut dst = InterleavedSlice::new_mut(&mut self.scratch, 2, converter.output_frames_max()).map_err(|_| Error::Device)?;
                let (_, n) = converter.process_into_buffer(&src, &mut dst, None).map_err(|_| Error::Device)?;
                self.input.drain(..BLOCK * 2);
                let start = self.skip.min(n);
                self.skip -= start;
                let len = (n - start).min(remaining as usize);
                self.ready.extend(self.scratch[start * 2..(start + len) * 2].as_chunks::<2>().0);
                self.converted += len as u64;
            } else {
                self.ready.extend(self.input.as_chunks::<2>().0);
                self.converted = self.total;
                self.input.clear();
            }
        }
        Ok(())
    }

    fn render(&mut self, recording: &mut Recording, speed: f32) -> Result<Vec<([f32; 2], Duration)>> {
        let changed = self.speed != speed;
        if changed {
            self.speed = speed;
            self.stretch = (speed != 1.).then(|| Stretch::new(self.rate, speed));
        }
        // Retain The Lookahead So A New Speed Can Start At The Same Media Cursor
        let lead = self.stretch.as_ref().map_or(0, Stretch::lead);
        let step = f64::from(speed);
        let block = BLOCK.min(self.rate as usize / 50);
        let consumed = (self.cursor + block as f64 * step).round() as usize - self.cursor.round() as usize;
        self.buffer(recording, lead + consumed)?;
        let available = self.ready.len();
        if available == 0 {
            return Ok(Vec::new());
        }
        let final_block = available < lead + consumed;
        let data = self.ready.make_contiguous();
        let mut output = vec![[0.; 2]; block];
        if let Some(stretch) = &mut self.stretch {
            if changed {
                let mut prefix = data[..lead.min(available)].to_vec();
                prefix.resize(lead, [0.; 2]);
                stretch.seek(&prefix);
            }
            if !final_block {
                stretch.process(&data[lead..lead + consumed], &mut output);
            } else {
                let extra = available.saturating_sub(lead);
                let head = (extra as f64 / step).round().max(f64::from(extra > 0)) as usize;
                let tail = (lead as f64 / step).ceil() as usize;
                output.resize(head + tail, [0.; 2]);
                if head > 0 {
                    stretch.process(&data[lead..], &mut output[..head]);
                }
                stretch.flush(&mut output[head..]);
                output.truncate((available as f64 / step).round().max(1.) as usize);
            }
        } else {
            output.truncate(available);
            let len = output.len();
            output.copy_from_slice(&data[..len]);
        }
        let start = self.cursor;
        let length = output.len() as f64 * step;
        self.cursor = if final_block { start.round() + available as f64 } else { start + length };
        let frames = output.len();
        let count = (self.cursor.round() - start.round()) as usize;
        self.ready.drain(..count);
        Ok(output
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                let time = if i + 1 == frames { self.cursor } else { (start + (i + 1) as f64 * step).min(self.cursor) };
                (s, Duration::from_secs_f64(time / self.rate as f64))
            })
            .collect())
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

fn nanos(value: Duration) -> u64 {
    value.as_nanos().min(u64::MAX as u128) as u64
}

fn clamp_speed(value: f32) -> f32 {
    if value.is_nan() { 1. } else { value.clamp(0.5, 3.) }
}

fn clamp_volume(value: f32) -> f32 {
    if value.is_nan() { 0. } else { value.clamp(0., 1.) }
}

fn run<O: Output>(
    path: PathBuf, output: impl FnOnce() -> Result<O>, commands: Receiver<()>, events: &Sender<Event>, state: Arc<State>,
) -> Result<()> {
    let mut recording = Recording::open(path)?;
    let format = recording.format;
    if let Some(duration) = format.duration {
        state.duration.store(nanos(duration), Ordering::Release);
        state.target.fetch_min(nanos(duration), Ordering::AcqRel);
        state.frozen.fetch_min(nanos(duration), Ordering::AcqRel);
    }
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
    // Keep Old Audio For At Most 125 ms To Leave Room For Device Latency
    let capacity = rate as usize / 8;
    let (mut producer, frames) = RingBuffer::new(capacity);
    let map = state.timeline.get_or_init(|| Timeline {
        rate,
        history: (0..=rate).map(|_| AtomicU64::default()).collect(),
        heard: AtomicU64::default(),
        sequence: AtomicU64::default(),
        filling: AtomicBool::default(),
        snapshots: std::array::from_fn(|_| Snapshot {
            generation: AtomicU64::new(u64::MAX),
            ..Default::default()
        }),
    });
    let stream = output.start(Callback {
        frames,
        state: state.clone(),
        generation: 0,
        gain: 0.,
        fading: false,
        last: [0.; 2],
        speed: 1.,
        correction: [0.; 2],
        blend: 0,
    })?;
    let mut idle_since = None;
    let mut active = true;
    let mut idle = false;
    let mut generation = 0;
    let mut source = Source::new(format, rate)?;
    let mut origin = Duration::ZERO;
    let mut pending = Vec::new().into_iter();
    let mut done = false;
    let mut initialized = false;
    let mut announced = false;
    let mut last = 0;
    let _ = events.send(Event::Ready(format));
    loop {
        if state.stopped.load(Ordering::Acquire) {
            return Ok(());
        }
        if state.failed.load(Ordering::Acquire) {
            return Err(Error::Device);
        }
        let current = state.generation.load(Ordering::Acquire);
        if !initialized || generation != current {
            generation = current;
            let target = Duration::from_nanos(state.target.load(Ordering::Acquire));
            if target.is_zero() && generation == 0 {
                origin = target;
            } else {
                let cancelled = || state.stopped.load(Ordering::Acquire) || generation != state.generation.load(Ordering::Acquire);
                let landing = recording.seek_until(target, cancelled);
                if cancelled() {
                    continue;
                }
                origin = landing?;
            }
            done = recording.pending.is_none() || format.duration == Some(target);
            last = nanos(origin);
            if initialized {
                source = Source::new(format, rate)?;
            }
            initialized = true;
            pending = Vec::new().into_iter();
            announced = false;
            continue;
        }
        if done
            && !announced
            && (last == nanos(origin)
                || (state.playing.load(Ordering::Acquire)
                    && producer.slots() == capacity
                    && !map.filling.load(Ordering::Acquire)
                    && state.now() >= map.snapshots[map.sequence.load(Ordering::Acquire) as usize % 2].deadline.load(Ordering::Acquire)))
        {
            let mut ended = state.ended.lock().unwrap();
            if state.generation.load(Ordering::Acquire) != generation || (last != nanos(origin) && !state.playing.load(Ordering::Acquire)) {
                continue;
            }
            state.frozen.store(last, Ordering::Release);
            state.playing.store(false, Ordering::Release);
            *ended = true;
            announced = true;
            let _ = events.send(Event::Ended);
        }
        if state.playing.load(Ordering::Acquire) {
            idle_since = None;
            idle = false;
            if !active {
                O::active(&stream, true)?;
                active = true;
            }
        } else if !idle && state.now().saturating_sub(*idle_since.get_or_insert_with(|| state.now())) >= nanos(IDLE) {
            // Some Devices Must Keep Running Silently Until Playback Resumes
            active = O::active(&stream, false).is_err();
            idle = true;
        }
        if done || producer.is_full() {
            if !idle {
                let _ = commands.recv_timeout(WAIT);
            } else if commands.recv().is_err() {
                return Ok(());
            }
            continue;
        }
        if pending.len() == 0 {
            let speed = f32::from_bits(state.speed.load(Ordering::Acquire));
            pending = source.render(&mut recording, speed)?.into_iter();
            done = pending.len() == 0;
        }
        for (samples, offset) in pending.by_ref().take(producer.slots()) {
            last = nanos(origin.saturating_add(offset)).min(state.duration.load(Ordering::Acquire));
            producer
                .push(Frame {
                    samples: samples.map(|s| if s.is_finite() { s.clamp(-1., 1.) } else { 0. }),
                    generation,
                    speed: source.speed,
                    position: last,
                })
                .map_err(|_| Error::Device)?;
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
    use std::sync::mpsc::RecvTimeoutError;

    // Local Imports
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(5);

    struct Fake(u32, Sender<Callback>);
    impl Output for Fake {
        type Stream = ();
        fn active(_: &(), _: bool) -> Result<()> {
            Ok(())
        }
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
        let player = Player::spawn(path, move || Ok(Fake(rate, tx)), Duration::ZERO, 1., 1.);
        assert!(matches!(player.events.recv_timeout(TIMEOUT), Ok(Event::Ready(Format { rate: 44100, .. }))));
        (player, rx.recv_timeout(TIMEOUT).unwrap())
    }

    #[track_caller]
    fn wait(mut ready: impl FnMut() -> bool) {
        let start = Instant::now();
        while !ready() {
            assert!(start.elapsed() < TIMEOUT);
            thread::yield_now();
        }
    }

    fn wav(samples: impl Iterator<Item = i16>) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audio");
        let data: Vec<_> = samples.flat_map(i16::to_le_bytes).collect();
        let len = data.len() as u32;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + len).to_le_bytes());
        bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        bytes.extend(48000u32.to_le_bytes());
        bytes.extend(96000u32.to_le_bytes());
        bytes.extend(b"\x02\0\x10\0data");
        bytes.extend(len.to_le_bytes());
        bytes.extend(data);
        std::fs::write(&path, bytes).unwrap();
        (dir, path)
    }

    fn open_wav(path: PathBuf) -> (Player, Callback) {
        let (tx, rx) = mpsc::channel();
        let player = Player::spawn(path, move || Ok(Fake(48000, tx)), Duration::ZERO, 1., 1.);
        assert!(matches!(player.events.recv_timeout(TIMEOUT), Ok(Event::Ready(_))));
        let callback = rx.recv_timeout(TIMEOUT).unwrap();
        wait(|| callback.frames.slots() == 6000);
        (player, callback)
    }

    #[test]
    fn idle_refusal() {
        struct Refuse(Sender<bool>, Sender<Callback>);
        impl Output for Refuse {
            type Stream = Sender<bool>;
            fn rate(&self) -> u32 {
                48000
            }
            fn active(stream: &Self::Stream, playing: bool) -> Result<()> {
                stream.send(playing).unwrap();
                Err(Error::Device)
            }
            fn start(self, callback: Callback) -> Result<Self::Stream> {
                self.1.send(callback).unwrap();
                Ok(self.0)
            }
        }
        let (_dir, path) = wav((0..48000).map(|_| 16000));
        let (tx, rx) = mpsc::channel();
        let (send, recv) = mpsc::channel();
        let player = Player::spawn(path, move || Ok(Refuse(tx, send)), Duration::ZERO, 1., 1.);
        let mut callback = recv.recv_timeout(TIMEOUT).unwrap();
        wait(|| callback.frames.slots() == 6000);
        player.state.advance.store(nanos(IDLE), Ordering::Release);
        assert!(!rx.recv_timeout(TIMEOUT).unwrap());
        callback.fill(&mut [0f32; 480], 1, Duration::ZERO);
        player.play();
        callback.fill(&mut [0f32; 480], 1, Duration::ZERO);
        wait(|| callback.frames.slots() == 6000 || player.events.try_iter().any(|e| matches!(e, Event::Failed(_))));
        assert_eq!(callback.frames.slots(), 6000);
        assert!(rx.try_recv().is_err());
        player.pause();
        wait(|| {
            player.state.advance.fetch_add(nanos(WAIT), Ordering::Release);
            rx.try_recv() == Ok(false)
        });
    }

    #[test]
    fn seek_fade() {
        let (_dir, path) = wav((0..48000).map(|i| if i < 24000 { 16384 } else { -16384 }));
        let (player, mut callback) = open_wav(path);
        player.play();
        callback.fill(&mut [0f32; 480], 1, Duration::ZERO);
        player.seek(Duration::from_millis(700));
        wait(|| {
            callback.fill::<f32>(&mut [], 1, Duration::ZERO);
            callback.frames.slots() >= 512 && callback.frames.peek().is_ok_and(|f| f.generation == 1)
        });
        let mut fade = [0f32; 256];
        callback.fill(&mut fade, 1, Duration::ZERO);
        assert!(fade[0] > 0.497);
        assert!(fade.windows(2).all(|w| (w[1] - w[0]).abs() < 0.003));
        assert!(fade[239].abs() < 0.003);
        assert_eq!(player.position(), crate::time(33600 + 16, 48000));
        wait(|| callback.frames.slots() >= 480);
        let mut data = [0f32; 480];
        callback.fill(&mut data, 1, Duration::ZERO);
        assert!(data.windows(2).all(|w| (w[1] - w[0]).abs() < 0.003));
        assert_eq!(data[479], -0.5);
    }

    #[test]
    fn mid_callback_seek() {
        let (_dir, path) = wav((0..48000).map(|_| 16384));
        let (player, mut callback) = open_wav(path);
        player.play();
        player.state.interrupt_at.store(481, Ordering::Release);
        let mut data = [0f32; 800];
        callback.fill(&mut data, 1, Duration::ZERO);
        assert_eq!(data[479], 0.5);
        assert!(data.windows(2).all(|w| (w[1] - w[0]).abs() < 0.003));
        assert_eq!(data[799], 0.);
        let map = player.state.timeline.get().unwrap();
        assert_eq!(map.snapshots[1].delivered.load(Ordering::Acquire), 480);
    }

    #[test]
    fn underrun() {
        let (_dir, path) = wav((0..48000).map(|_| 16384));
        let (player, mut callback) = open_wav(path);
        let (mut tx, frames) = RingBuffer::new(480);
        callback.frames = frames;
        player.play();
        let mut data = [0f32; 800];
        for sign in [1., -1.] {
            for _ in 0..480 {
                assert!(
                    tx.push(Frame {
                        samples: [sign * 0.5; 2],
                        generation: 0,
                        speed: 1.,
                        position: 1
                    })
                    .is_ok()
                );
            }
            callback.fill(&mut data, 1, Duration::ZERO);
            assert!(data[0].abs() < 0.003);
            assert_eq!(data[479], sign * 0.5);
            assert!(data.windows(2).all(|w| (w[1] - w[0]).abs() < 0.003));
            assert_eq!(data[799], 0.);
        }
    }

    #[test]
    fn shorter_than_declared() {
        let (_dir, path) = wav((0..48000).map(|_| 16384));
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(44 + 48000).unwrap();
        let (player, mut callback) = open_wav(path);
        player.seek(Duration::from_secs(2));
        assert!(matches!(player.events.recv_timeout(TIMEOUT), Ok(Event::Ended)));
        assert_eq!(player.position(), Duration::from_millis(500));
        player.seek(Duration::from_millis(100));
        player.play();
        wait(|| {
            let mut data = [0f32; 480];
            callback.fill(&mut data, 1, Duration::ZERO);
            data.iter().any(|s| *s > 0.)
        });
    }

    #[test]
    fn play_and_end() {
        let (player, _callback) = start(44100);
        // Model The Worker Announcing End Immediately Before The Store
        player
            .state
            .before_store
            .set(|state| {
                if let Ok(mut ended) = state.ended.try_lock() {
                    *ended = true;
                    state.playing.store(false, Ordering::Release);
                }
            })
            .unwrap();
        player.play();
        assert!(!*player.state.ended.lock().unwrap() || !player.state.playing.load(Ordering::Acquire));
    }

    #[test]
    fn freeze_and_seek() {
        let (player, _callback) = start(44100);
        player.play();
        // Model A Seek Between Reading The Clock And Freezing It
        player
            .state
            .before_store
            .set(|state| {
                if let Ok(_guard) = state.ended.try_lock() {
                    state.target.store(123, Ordering::Release);
                    state.frozen.store(123, Ordering::Release);
                    state.generation.fetch_add(1, Ordering::Release);
                }
            })
            .unwrap();
        player.pause();
        assert_eq!(player.position().as_nanos(), u128::from(player.state.target.load(Ordering::Acquire)));
    }

    #[test]
    fn idle_stream() {
        struct Monitor(Sender<bool>, Sender<Callback>);
        impl Output for Monitor {
            type Stream = Sender<bool>;
            fn rate(&self) -> u32 {
                48000
            }
            fn active(stream: &Self::Stream, playing: bool) -> Result<()> {
                stream.send(playing).map_err(|_| Error::Device)
            }
            fn start(self, callback: Callback) -> Result<Self::Stream> {
                self.1.send(callback).unwrap();
                Ok(self.0)
            }
        }
        let (_dir, path) = wav((0..48000).map(|_| 16000));
        let (tx, rx) = mpsc::channel();
        let (send, recv) = mpsc::channel();
        let player = Player::spawn(path, move || Ok(Monitor(tx, send)), Duration::ZERO, 1., 1.);
        let callback = recv.recv_timeout(TIMEOUT).unwrap();
        wait(|| callback.frames.slots() == 6000);
        player.state.advance.store(nanos(IDLE), Ordering::Release);
        assert!(!rx.recv_timeout(TIMEOUT).unwrap());
        player.play();
        assert!(rx.recv_timeout(TIMEOUT).unwrap());
        player.pause();
        player.state.advance.store(nanos(IDLE * 2), Ordering::Release);
        wait(|| {
            player.state.advance.fetch_add(nanos(WAIT), Ordering::Release);
            rx.try_recv() == Ok(false)
        });
        drop(player);
        assert_eq!(rx.recv_timeout(TIMEOUT), Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn buffered_speed_change() {
        let (_dir, path) = wav((0..48000).map(|_| 16000));
        let (player, mut callback) = open_wav(path);
        player.set_speed(2.);
        player.play();
        callback.fill(&mut [0f32; 6000], 1, Duration::ZERO);
        assert_eq!(player.position(), Duration::from_millis(125));
        wait(|| callback.frames.slots() >= 2000);
        let mut old = 0;
        while callback.frames.peek().unwrap().speed == 1. {
            callback.fill(&mut [0f32; 1], 1, Duration::ZERO);
            old += 1;
            assert!(old <= BLOCK as u64);
        }
        callback.fill(&mut [0f32; 960], 1, Duration::from_millis(10));
        assert_eq!(player.position(), crate::time(6000 + old + 960, 48000));
        player.state.advance.store(10_000_000, Ordering::Release);
        assert_eq!(player.position(), crate::time(6000 + old + 1920, 48000));
    }

    #[test]
    fn audible_clock() {
        let (_dir, path) = wav((0..48000).map(|_| 16000));
        let (player, mut callback) = open_wav(path);
        player.play();
        let ms = Duration::from_millis;
        callback.fill(&mut [0f32; 960], 1, ms(10));
        assert_eq!(player.position(), ms(10));
        player.state.advance.store(nanos(ms(4)), Ordering::Release);
        assert_eq!(player.clock().position(), ms(14));
        player.pause();
        player.state.advance.store(nanos(ms(50)), Ordering::Release);
        assert_eq!(player.position(), ms(14));
        player.play();
        for i in 1..=1000 {
            callback.fill(&mut [0f32; 1], 1, ms(700));
            assert_eq!(player.position(), crate::time(960 + i, 48000));
        }
        callback.fill(&mut vec![0f32; 96000], 1, Duration::ZERO);
        let position = player.position();
        player.state.advance.fetch_add(nanos(ms(500)), Ordering::Release);
        assert_eq!(player.position(), position);
    }

    #[test]
    fn seek_and_replay() {
        let (_dir, path) = wav((0..48000).map(|i| if i < 24000 { 16000 } else { -16000 }));
        let (player, mut callback) = open_wav(path);
        let ms = Duration::from_millis;
        for i in 1..=100 {
            player.seek(ms(7 * i));
        }
        assert_eq!(player.position(), ms(700));
        let mut data = [0f32; 480];
        callback.fill(&mut data, 1, Duration::ZERO);
        assert_eq!(data, [0.; 480]);
        player.play();
        for (target, sign) in [(700, -1.), (100, 1.), (800, -1.), (0, 1.)] {
            if target != 700 {
                player.seek(ms(target));
                callback.fill(&mut [0f32; 240], 1, Duration::ZERO);
            }
            wait(|| {
                callback.fill(&mut data[..0], 1, Duration::ZERO);
                if callback.frames.slots() < 480 {
                    return false;
                }
                callback.fill(&mut data, 1, Duration::ZERO);
                assert!(data.iter().all(|s| s * sign >= 0.));
                data[479] != 0.
            });
            assert_eq!(player.position(), ms(target + 10));
        }
        player.seek(ms(2000));
        assert_eq!(player.position(), ms(1000));
        assert!(matches!(player.events.recv_timeout(TIMEOUT), Ok(Event::Ended)));
        callback.fill(&mut [0f32; 240], 1, Duration::ZERO);
        player.seek(ms(990));
        player.play();
        wait(|| {
            callback.fill(&mut data[..0], 1, Duration::ZERO);
            callback.frames.slots() >= 480
                && callback.frames.peek().is_ok_and(|f| f.generation == player.state.generation.load(Ordering::Acquire))
        });
        callback.fill(&mut data, 1, Duration::ZERO);
        assert!(data[479] < 0.);
        assert!(matches!(player.events.recv_timeout(TIMEOUT), Ok(Event::Ended)));
        assert_eq!(player.position(), ms(1000));
        callback.fill(&mut [0f32; 240], 1, Duration::ZERO);
        player.play();
        wait(|| callback.frames.slots() >= data.len());
        callback.fill(&mut data, 1, Duration::ZERO);
        assert!(data[479] > 0.);
        assert_eq!(player.position(), ms(10));
    }

    #[test]
    fn level_and_ramps() {
        let (_dir, path) = wav((0..48000).map(|_| 16384));
        let (player, mut callback) = open_wav(path);
        player.play();
        let mut previous = 0.;
        for (level, expected) in [(2., 0.5), (0.5, 0.125), (-1., 0.), (f32::INFINITY, 0.5), (f32::NAN, 0.)] {
            player.set_volume(level);
            let mut data = [0f32; 480];
            callback.fill(&mut data, 1, Duration::ZERO);
            for sample in data {
                assert!((sample - previous).abs() < 0.003);
                previous = sample;
            }
            assert_eq!(previous, expected);
        }
        assert_eq!(clamp_speed(f32::NAN), 1.);
        assert_eq!(clamp_speed(f32::INFINITY), 3.);
        assert_eq!(clamp_speed(0.), 0.5);
    }

    fn stretched(path: &std::path::Path, speed: f32) -> Vec<([f32; 2], Duration)> {
        let mut recording = Recording::open(path).unwrap();
        let mut source = Source::new(recording.format, 48000).unwrap();
        let mut out = Vec::new();
        loop {
            let chunk = source.render(&mut recording, speed).unwrap();
            if chunk.is_empty() {
                return out;
            }
            out.extend(chunk);
        }
    }

    #[test]
    fn pitch_and_transients() {
        let (_tone, tone) = wav((0..96000).map(|i| (16000. * (std::f64::consts::TAU * 440. * i as f64 / 48000.).sin()) as i16));
        let (_clicks, clicks) = wav((0..96000).map(|i| if i % 24000 == 12000 { 30000 } else { 0 }));
        let (_short, short) = wav((0..480).map(|_| 16000));
        for speed in [0.5, 1.5, 2., 3.] {
            let out = stretched(&tone, speed);
            assert!(out.len().abs_diff((96000. / speed) as usize) < 1440);
            let centre = &out[2400..out.len() - 2400];
            let cycles = centre.windows(2).filter(|w| w[0].0[0] <= 0. && w[1].0[0] > 0.).count();
            let hz = cycles as f64 * 48000. / centre.len() as f64;
            assert!((hz - 440.).abs() < 4.4, "{speed} {hz}");
            let clicks = stretched(&clicks, speed);
            for i in [250, 750, 1250, 1750] {
                let mark = Duration::from_millis(i);
                let (peak, time) = clicks
                    .iter()
                    .filter(|(_, t)| t.abs_diff(mark) < Duration::from_millis(200))
                    .max_by(|a, b| a.0[0].abs().total_cmp(&b.0[0].abs()))
                    .unwrap();
                assert!(peak[0].abs() > 0.001 && time.abs_diff(mark) < Duration::from_millis(30), "{speed} {peak:?} {mark:?} {time:?}");
            }
            let short = stretched(&short, speed);
            assert_eq!(short.len(), (480. / speed) as usize);
            assert!(short.iter().any(|s| s.0[0].abs() > 0.01));
        }
    }

    #[test]
    fn resample_pause_and_drain() {
        let (player, mut callback) = start(48000);
        wait(|| callback.frames.slots() >= 1000);
        player.play();
        wait(|| callback.state.playing.load(Ordering::Acquire));
        let mut samples = vec![0f32; 48000];
        callback.fill(&mut samples[..1000], 1, Duration::ZERO);
        player.pause();
        assert!(!callback.state.playing.load(Ordering::Acquire));
        let mut silence = [0u16; 512];
        callback.fill(&mut silence, 2, Duration::ZERO);
        assert_eq!(silence[500..], [32768; 12]);
        assert_eq!(player.position(), crate::time(1000, 48000));
        player.play();
        wait(|| callback.state.playing.load(Ordering::Acquire));
        for batch in samples[1000..47999].chunks_mut(1000) {
            wait(|| callback.frames.slots() >= batch.len());
            callback.fill(batch, 1, Duration::ZERO);
        }
        wait(|| !callback.frames.is_empty());
        assert!(player.events.recv_timeout(WAIT * 3).is_err());
        callback.fill(&mut samples[47999..], 1, Duration::ZERO);
        assert!(matches!(player.events.recv_timeout(TIMEOUT), Ok(Event::Ended)));
        let crossings = samples.windows(2).filter(|w| w[0] <= 0. && w[1] > 0.).count();
        assert!(crossings.abs_diff(440) <= 2, "{crossings}");
        assert!(callback.frames.is_empty());
    }

    #[test]
    fn drop_while_full() {
        let (player, mut callback) = start(44100);
        player.play();
        wait(|| callback.frames.slots() == 5512);
        let start = Instant::now();
        drop(player);
        assert!(start.elapsed() < Duration::from_millis(500));
        let mut silence = [1f32; 64];
        callback.fill(&mut silence, 2, Duration::ZERO);
        assert_eq!(silence, [0.; 64]);
        assert_eq!(callback.frames.slots(), 5512);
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
            fn active(_: &Sender<()>, _: bool) -> Result<()> {
                Ok(())
            }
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
        let player = Player::spawn(path, move || Ok(Slow(started, gate)), Duration::ZERO, 1., 1.);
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
    fn closed_stream_and_reopen() {
        let (_dir, path) = wav((0..48000).map(|_| 16000));
        let (mut player, mut callback) = open_wav(path.clone());
        let events = player.take_events();
        player.play();
        callback.fill(&mut [0f32; 480], 1, Duration::ZERO);
        drop(callback);
        assert!(matches!(events.recv_timeout(TIMEOUT), Ok(Event::Failed(Error::Device))));
        let position = player.position();
        assert_eq!(position, Duration::from_millis(10));
        let (tx, rx) = mpsc::channel();
        let reopened = Player::spawn(path, move || Ok(Fake(48000, tx)), position, 2., 0.5);
        assert!(matches!(reopened.events.recv_timeout(TIMEOUT), Ok(Event::Ready(_))));
        let mut callback = rx.recv_timeout(TIMEOUT).unwrap();
        wait(|| callback.frames.slots() >= 480);
        assert_eq!(reopened.position(), position);
        reopened.play();
        callback.fill(&mut [0f32; 480], 1, Duration::ZERO);
        assert_eq!(reopened.position(), Duration::from_millis(30));
        assert_eq!(callback.gain, 0.25);
    }

    #[test]
    fn lost_device() {
        let (player, callback) = start(44100);
        callback.state.device_failed();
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

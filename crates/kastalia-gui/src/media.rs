/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Playback and recording information for one window.

/* === Modules === */

mod positions;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, key};
use crate::components::{h_stack, v_stack};
use crate::problem::{Fix, Problem};
use crate::settings::Playback;
use crate::theme::{Palette, mono_family, ui, zoom};
use kastalia_domain::{File, NodeId, file_block, markup, recording};
#[cfg(not(test))]
use kastalia_media::Player;
use kastalia_media::{Error, Event, Recording, SPEEDS};
use positions::Positions;
#[cfg(test)]
use tests::Player;

/* === Constants === */

const PROBES: usize = 2;
const UNAVAILABLE: &str = "This recording cannot be played. Check its file block for details.";

/* === Macros === */

gpui_kit::actions!(kastalia, [InsertTimestamp]);

/* === Type Aliases === */

type Probe = Result<Option<Duration>, Error>;

/* === Structs === */

/// Session settings and the only open output stream in the window.
pub(crate) struct MediaPlayer {
    loaded: Option<Loaded>,
    preview: Option<Preview>,
    positions: Positions,
    cues: HashMap<String, Duration>,
    speed: f32,
    volume: f32,
    audible: f32,
    timer: Option<Task<()>>,
    events: Option<Task<()>>,
    probes: HashMap<String, Option<Probe>>,
    pending: VecDeque<(String, PathBuf)>,
    running: usize,
}

#[derive(Clone)]
struct Track {
    block: NodeId,
    file: File,
    path: PathBuf,
}

/// A drag belongs to one slider, but both views display its time.
struct Preview {
    slider: EntityId,
    hash: String,
    at: Duration,
    resume: bool,
}

struct Loaded {
    track: Track,
    player: Player,
    state: State,
}

/// Only controls subscribe to playback changes.
struct Refresh(Option<NodeId>);

#[derive(IntoElement)]
struct Mount {
    player: Entity<MediaPlayer>,
    owner: WeakEntity<Outliner>,
    track: Option<Track>,
    palette: Palette,
}

struct Controls {
    mount: Mount,
    seek: Entity<SliderState>,
    volume: Entity<SliderState>,
    width: f32,
}

/* === Enums === */

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Opening,
    Playing,
    Paused,
    Ended,
    Failed,
}

/* === Traits === */

impl EventEmitter<Refresh> for MediaPlayer {}

/* === Implementations === */

impl Track {
    /// Whether this is the recording `other` is, in the same block.
    fn is(&self, other: &Self) -> bool {
        self.block == other.block && self.file.hash == other.file.hash
    }
}

impl MediaPlayer {
    pub(crate) fn new(settings: Playback, path: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let positions = Positions::shared(path, settings.remember_positions, cx);
        cx.on_app_quit(|this, cx| {
            this.close(cx);
            async {}
        })
        .detach();
        cx.on_release(|this, cx| this.checkpoint(cx)).detach();
        Self {
            loaded: None,
            preview: None,
            positions,
            cues: HashMap::new(),
            speed: settings.speed,
            volume: settings.volume,
            audible: if settings.volume == 0. { 1. } else { settings.volume },
            timer: None,
            events: None,
            probes: HashMap::new(),
            pending: VecDeque::new(),
            running: 0,
        }
    }

    fn checkpoint(&self, cx: &App) {
        if let Some(loaded) = &self.loaded {
            let file = &loaded.track.file;
            let at = if loaded.state == State::Ended { Duration::ZERO } else { loaded.player.position() };
            self.positions.remember(&file.hash, at, self.duration(file), cx);
        }
    }

    /// Forgets what was read from the recording stored under `hash`.
    pub(crate) fn forget(&mut self, hash: &str) {
        self.probes.remove(hash);
    }

    fn duration(&self, file: &File) -> Option<Duration> {
        self.probes.get(&file.hash)?.as_ref()?.as_ref().ok().copied().flatten()
    }

    pub(crate) fn duration_label(&self, file: &File) -> Option<String> {
        self.duration(file).map(time)
    }

    fn probe(&mut self, owner: WeakEntity<Outliner>, cx: &mut Context<Self>) {
        while self.running < PROBES {
            let Some((hash, path)) = self.pending.pop_front() else { break };
            self.running += 1;
            let owner = owner.clone();
            cx.spawn(async move |this, cx| {
                let result = cx.background_spawn(async move { Recording::open(path).map(|r| r.format().duration) }).await;
                this.update(cx, |this, cx| {
                    this.running -= 1;
                    if let Some(slot @ None) = this.probes.get_mut(&hash) {
                        *slot = Some(result);
                    }
                    this.probe(owner.clone(), cx);
                    cx.emit(Refresh(None));
                })
                .ok();
                owner.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
        }
    }

    fn position(&self, file: &File) -> Duration {
        if let Some(preview) = self.preview.as_ref().filter(|p| p.hash == file.hash) {
            return preview.at;
        }
        if let Some(loaded) = self.loaded.as_ref().filter(|l| l.track.file.hash == file.hash) {
            if loaded.state == State::Ended {
                return self.duration(file).unwrap_or_else(|| loaded.player.position());
            }
            return loaded.player.position();
        }
        self.cues.get(&file.hash).copied().unwrap_or_else(|| self.positions.get(&file.hash))
    }

    /// Keep the clock running independently until the user releases the thumb.
    fn scrub(&mut self, slider: EntityId, file: &File, event: &SliderEvent, cx: &mut Context<Self>) {
        match event {
            SliderEvent::Change(value) => {
                let at = Duration::from_secs_f32(value.end());
                if let Some(preview) = self.preview.as_mut().filter(|p| p.slider == slider && p.hash == file.hash) {
                    preview.at = at;
                } else {
                    let resume = self
                        .loaded
                        .as_ref()
                        .is_some_and(|l| l.track.file.hash == file.hash && matches!(l.state, State::Opening | State::Playing));
                    self.preview = Some(Preview {
                        slider,
                        hash: file.hash.clone(),
                        at,
                        resume,
                    });
                }
                cx.emit(Refresh(None));
            }
            SliderEvent::Release(_) => {
                // The Slider May Have Redrawn Between the Last Change and Release.
                let Some(preview) = self.preview.take_if(|p| p.slider == slider && p.hash == file.hash) else { return };
                self.seek(file, preview.at, cx);
                if preview.resume
                    && let Some(loaded) = self.loaded.as_mut().filter(|l| l.state == State::Paused)
                {
                    loaded.player.play();
                    loaded.state = State::Playing;
                    self.tick(cx);
                }
            }
        }
    }

    fn cancel_preview(&mut self, slider: EntityId, cx: &mut Context<Self>) {
        if self.preview.as_ref().is_some_and(|p| p.slider == slider) {
            self.preview = None;
            cx.emit(Refresh(None));
        }
    }

    fn seek(&mut self, file: &File, at: Duration, cx: &mut Context<Self>) {
        let at = self.duration(file).map_or(at, |length| at.min(length));
        self.cues.insert(file.hash.clone(), at);
        if let Some(loaded) = self.loaded.as_mut().filter(|l| l.track.file.hash == file.hash) {
            loaded.player.seek(at);
            if loaded.state == State::Ended {
                loaded.state = State::Paused;
            }
        }
        cx.emit(Refresh(None));
    }

    fn set_volume(&mut self, value: f32, cx: &mut Context<Self>) {
        if crate::policy::get().locked("playback.volume").is_some() {
            return;
        }
        self.volume = value;
        if value > 0. {
            self.audible = value;
        }
        if let Some(loaded) = &self.loaded {
            loaded.player.set_volume(value);
        }
        cx.emit(Refresh(None));
    }

    fn set_speed(&mut self, value: f32, cx: &mut Context<Self>) {
        self.speed = value;
        if let Some(loaded) = &self.loaded {
            loaded.player.set_speed(value);
        }
        cx.emit(Refresh(None));
    }

    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        self.preview = None;
        if let Some(loaded) = &self.loaded {
            loaded.player.pause();
            self.checkpoint(cx);
            self.cues.remove(&loaded.track.file.hash);
        }
        self.loaded = None;
        self.timer = None;
        self.events = None;
        cx.emit(Refresh(None));
    }

    fn toggle(&mut self, track: Track, owner: WeakEntity<Outliner>, cx: &mut Context<Self>) {
        self.preview = None;
        if let Some(loaded) = self.loaded.as_mut().filter(|l| l.track.is(&track) && l.state != State::Failed) {
            if matches!(loaded.state, State::Playing | State::Opening) {
                loaded.player.pause();
                loaded.state = State::Paused;
                self.timer = None;
                self.checkpoint(cx);
            } else {
                if loaded.state == State::Ended {
                    loaded.player.seek(Duration::ZERO);
                }
                loaded.player.play();
                loaded.state = State::Playing;
                self.tick(cx);
            }
        } else {
            let retry = self.loaded.as_ref().filter(|l| l.track.is(&track)).map(|l| l.player.position());
            self.start(track, retry, owner, cx);
        }
        cx.emit(Refresh(None));
    }

    fn start(&mut self, track: Track, at: Option<Duration>, owner: WeakEntity<Outliner>, cx: &mut Context<Self>) {
        self.close(cx);
        let at = at.unwrap_or_else(|| self.position(&track.file));
        let mut player = Player::open_at(track.path.clone(), at, self.speed, self.volume);
        let events = player.take_events();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let forward = move || {
            while let Ok(event) = events.recv() {
                if tx.send(event).is_err() {
                    break;
                }
            }
        };
        // GPUI's Test Scheduler Refuses Wakes From Other Threads, So Tests Hand Events In Themselves.
        if !cfg!(test) {
            std::thread::spawn(forward);
        }
        // Dropping the Task on Replacement Discards Events From the Old Stream.
        self.events = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = rx.recv().await {
                if this.update(cx, |this, cx| this.event(event, &owner, cx)).is_err() {
                    break;
                }
            }
        }));
        player.play();
        self.loaded = Some(Loaded { track, player, state: State::Opening });
    }

    fn event(&mut self, event: Event, owner: &WeakEntity<Outliner>, cx: &mut Context<Self>) {
        let Some(loaded) = &mut self.loaded else { return };
        match event {
            Event::Ready(format) => {
                self.probes.insert(loaded.track.file.hash.clone(), Some(Ok(format.duration)));
                if loaded.state == State::Opening {
                    loaded.state = State::Playing;
                    self.tick(cx);
                }
            }
            Event::Ended => {
                loaded.state = State::Ended;
                self.checkpoint(cx);
                self.timer = None;
            }
            Event::Failed(Error::Device | Error::NoDevice) => {
                // The Worker Freezes the Clock Before Reporting Device Loss.
                self.preview = None;
                loaded.state = State::Failed;
                self.checkpoint(cx);
                self.timer = None;
            }
            Event::Failed(error) => {
                self.probes.insert(loaded.track.file.hash.clone(), Some(Err(error)));
                self.close(cx);
                owner
                    .update(cx, |this, cx| {
                        this.inform(UNAVAILABLE);
                        cx.notify();
                    })
                    .ok();
            }
        }
        cx.emit(Refresh(None));
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let block = self.loaded.as_ref().unwrap().track.block;
        self.timer = Some(cx.spawn(async move |this, cx| {
            let mut ticks = 0;
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                ticks += 1;
                if this
                    .update(cx, |this, cx| {
                        if ticks == 150 {
                            this.checkpoint(cx);
                            ticks = 0;
                        }
                        cx.emit(Refresh(Some(block)));
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
}

impl MediaPlayer {
    /// Plays on as `new` asks, where it differs from `old`.
    pub(crate) fn adopt(&mut self, old: Playback, new: Playback, cx: &mut Context<Self>) {
        if old.volume != new.volume {
            self.set_volume(new.volume, cx);
        }
        if old.speed != new.speed {
            self.set_speed(new.speed, cx);
        }
        if old.remember_positions != new.remember_positions {
            self.positions.enable(new.remember_positions, cx);
        }
    }
}

impl Outliner {
    pub(crate) fn playback_speed(&mut self, rate: f32, cx: &mut Context<Self>) {
        if crate::policy::get().locked("playback.speed").is_some() {
            return;
        }
        self.media.update(cx, |player, cx| player.set_speed(rate, cx));
        self.settings.playback.speed = rate;
        self.save_settings();
        cx.notify();
    }

    fn playback_volume(&mut self, cx: &mut Context<Self>) {
        self.settings.playback.volume = self.media.read(cx).volume;
        self.save_settings();
    }

    pub(crate) fn remember_positions(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if crate::policy::get().locked("playback.remember_positions").is_some() {
            return;
        }
        self.settings.playback.remember_positions = enabled;
        self.media.read(cx).positions.enable(enabled, cx);
        self.save_settings();
        cx.notify();
    }

    /// Resolve the source only when the timestamp is activated.
    pub(crate) fn play_timestamp(&mut self, block: NodeId, millis: u64, target: Option<NodeId>, cx: &mut Context<Self>) {
        use recording::Binding;

        let source = self.workspace.read(|graph| match recording::bind(graph, block, target) {
            Binding::Recording(id) => graph.node(id).and_then(recording::recording_of).map(|file| (id, file)).ok_or(UNAVAILABLE),
            Binding::NoRecording => Err("There is no recording before this timestamp on the page."),
            Binding::MissingTarget => Err("The block this timestamp names was deleted or is not in this graph."),
            Binding::NotRecording => Err("The block this timestamp names holds no recording."),
        });
        let track = source.and_then(|(block, file)| {
            if self.file_problem(Some(&file), cx).is_some() {
                return Err(UNAVAILABLE);
            }
            if video(&file) {
                return Err("Videos play in the system player for now. Right-click the file and choose Open.");
            }
            let path = self.workspace.blobs().local_path(&file.hash).map_err(|_| UNAVAILABLE)?;
            Ok(Track { block, file, path })
        });
        let track = match track {
            Ok(track) => track,
            Err(message) => {
                self.inform(message);
                return cx.notify();
            }
        };
        let owner = cx.entity().downgrade();
        self.media.update(cx, |p, cx| {
            let at = Duration::from_millis(millis);
            let at = p.duration(&track.file).map_or(at, |end| at.min(end));
            p.preview = None;
            if let Some(loaded) = p.loaded.as_mut().filter(|l| l.track.is(&track) && l.state != State::Failed) {
                loaded.player.seek(at);
                if matches!(loaded.state, State::Paused | State::Ended) {
                    loaded.player.play();
                    loaded.state = State::Playing;
                    p.tick(cx);
                }
            } else {
                p.start(track, Some(at), owner, cx);
            }
            cx.emit(Refresh(None));
        });
    }

    /// Whether a recording is loaded whose time Insert Timestamp can write.
    pub(crate) fn has_recording(&self, cx: &App) -> bool {
        self.media.read(cx).loaded.as_ref().is_some_and(|loaded| loaded.state != State::Failed)
    }

    pub(crate) fn on_insert_timestamp(&mut self, _: &InsertTimestamp, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_none() || self.code_box.language.focus_handle(cx).is_focused(window) {
            return;
        }
        if !self.insert_timestamp(self.editor.read(cx).selected_range(), window, cx) {
            self.inform("Play a recording first to insert its time.");
            cx.notify();
        }
    }

    /// Replace the selection or slash command through the focused input's typing history.
    pub(crate) fn insert_timestamp(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(block) = self.editing else { return false };
        let Some(loaded) = self.media.read(cx).loaded.as_ref().filter(|l| l.state != State::Failed) else { return false };
        let at = loaded.player.position();
        if self.code_box.open.is_some() {
            self.code_box.editor.update(cx, |code, cx| code.replace(time(at), window, cx));
            self.mirror_code(window, cx);
        } else {
            let id = loaded.track.block;
            let implicit = self.workspace.read(|graph| recording::bind(graph, block, None));
            // A Recording Other Than the One the Block Binds To Is Named by Its Label.
            let label = match (implicit != recording::Binding::Recording(id)).then(|| self.workspace.ensure_label(id)) {
                Some(result) => match self.report(result) {
                    Some(label) => Some(label),
                    None => return false,
                },
                None => None,
            };
            let text = timestamp_text(&self.editor.read(cx).value(), range.clone(), at, label.as_deref());
            self.editor.update(cx, |editor, cx| {
                editor.set_selected_range(range, cx);
                editor.replace(text, window, cx);
            });
            self.editor_changed(cx);
        }
        self.schedule_autosave(window, cx);
        cx.notify();
        true
    }

    /// Check the source even when its page is no longer visible.
    pub(crate) fn check_recording(&self, cx: &mut Context<Self>) {
        if let Some(loaded) = &self.media.read(cx).loaded {
            let track = &loaded.track;
            let valid = self.workspace.read(|graph| {
                graph
                    .node(track.block)
                    .is_some_and(|node| file_block::files(node).iter().any(|file| audio(file) && file.hash == track.file.hash))
            });
            if !valid {
                self.media.update(cx, |p, cx| p.close(cx));
            }
        }
    }

    pub(crate) fn recording_problem(&self, file: &File, path: PathBuf, cx: &mut Context<Self>) -> Option<Problem> {
        if !audio(file) && !video(file) {
            return None;
        }
        match self.media.read(cx).probes.get(&file.hash) {
            Some(Some(Err(error))) if audio(file) || matches!(error, Error::Read(_)) => Some(problem(file, error)),
            Some(_) => None,
            None => {
                let owner = cx.entity().downgrade();
                self.media.update(cx, |p, cx| {
                    p.probes.insert(file.hash.clone(), None);
                    p.pending.push_back((file.hash.clone(), path));
                    p.probe(owner, cx);
                });
                None
            }
        }
    }

    /// Return to the recording without opening its source editor or changing folds.
    fn show_recording(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.workspace.read(|g| g.page_of(block)) else { return };
        self.stream.reveal(block);
        if self.workspace.read(|g| g.visible(page).iter().any(|(id, _)| *id == block)) {
            self.open(page, window, cx);
        } else {
            self.zoom_into(block, window, cx);
        }
    }

    /// The player of the recording `file` in `block`, shown under the block's text.
    pub(crate) fn audio_tile(&self, block: NodeId, file: File, cx: &mut Context<Self>) -> AnyElement {
        let Ok(path) = self.workspace.blobs().local_path(&file.hash) else { return div().into_any_element() };
        let palette = self.palette;
        v_stack()
            .id(("audio", key(block)))
            .test_support()
            .relative()
            .my_2()
            .w_full()
            .max_w(ui(860.))
            .overflow_hidden()
            .rounded_md()
            .border_1()
            .border_color(if self.selected_now.contains(&block) { palette.accent } else { palette.rule })
            .bg(palette.plate)
            .child(div().w_full().pl_1().pr_3().py_1().child(Mount {
                player: self.media.clone(),
                owner: cx.entity().downgrade(),
                track: Some(Track { block, file, path }),
                palette,
            }))
            .into_any_element()
    }

    pub(crate) fn compact_player(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(
            Mount {
                player: self.media.clone(),
                owner: cx.entity().downgrade(),
                track: None,
                palette: self.palette,
            }
            .into_any_element(),
        )
    }
}

impl RenderOnce for Mount {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.track.as_ref().map_or(("compact", 0), |t| ("controls", key(t.block)));
        // GPUI Notifies the Enclosing View for Changes to Keyed State.
        // Key Only the Handle, So Playback Invalidates the Controls Alone.
        let handle = window.use_keyed_state(id, cx, |window, cx| {
            cx.new(|cx| {
                let seek = cx.new(|_| SliderState::new().max(1.).step(0.1));
                let volume = cx.new(|_| SliderState::new().max(1.).step(0.05));
                cx.subscribe(&self.player, |this: &mut Controls, _, change: &Refresh, cx| {
                    if change.0.is_none() || this.mount.track.as_ref().is_none_or(|t| Some(t.block) == change.0) {
                        cx.notify();
                    }
                })
                .detach();
                cx.observe_window_activation(window, |this: &mut Controls, window, cx| {
                    if !window.is_window_active() {
                        this.cancel_preview(cx);
                    }
                })
                .detach();
                cx.on_release(|this: &mut Controls, cx| this.cancel_preview(cx)).detach();
                cx.subscribe(&seek, |this: &mut Controls, slider, event, cx| {
                    if let Some(track) = this.track(cx).cloned() {
                        this.mount.player.update(cx, |p, cx| p.scrub(slider.entity_id(), &track.file, event, cx));
                    }
                })
                .detach();
                cx.subscribe(&volume, |this: &mut Controls, _, event, cx| match event {
                    SliderEvent::Change(value) => this.mount.player.update(cx, |p, cx| p.set_volume(value.end(), cx)),
                    SliderEvent::Release(_) => {
                        this.mount.owner.update(cx, Outliner::playback_volume).ok();
                    }
                })
                .detach();
                Controls {
                    mount: Mount {
                        player: self.player.clone(),
                        owner: self.owner.clone(),
                        track: None,
                        palette: self.palette,
                    },
                    seek,
                    volume,
                    width: 0.,
                }
            })
        });
        let view = handle.read(cx).clone();
        view.update(cx, |v, _| v.mount = self);
        view
    }
}

impl Controls {
    fn cancel_preview(&self, cx: &mut App) {
        self.mount.player.update(cx, |p, cx| p.cancel_preview(self.seek.entity_id(), cx));
    }

    fn track<'a>(&'a self, cx: &'a App) -> Option<&'a Track> {
        self.mount.track.as_ref().or_else(|| self.mount.player.read(cx).loaded.as_ref().map(|l| &l.track))
    }
}

impl Render for Controls {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(track) = self.track(cx).cloned() else { return div().into_any_element() };
        let block = track.block;
        let compact = self.mount.track.is_none();
        let palette = self.mount.palette;
        let owner = self.mount.owner.clone();
        let jump = owner.clone();
        let player = self.mount.player.clone();
        let model = player.read(cx);
        let state = model.loaded.as_ref().filter(|l| l.track.is(&track)).map(|l| l.state);
        let playing = matches!(state, Some(State::Opening | State::Playing));
        let failed = state == Some(State::Failed);
        let position = model.position(&track.file);
        let duration = model.duration(&track.file);
        let speed = model.speed;
        let volume = model.volume;
        let muted = volume == 0.;
        let name = track.file.name.clone();
        let length = duration.unwrap_or_default().as_secs_f32().max(0.1);
        if !model.preview.as_ref().is_some_and(|p| p.slider == self.seek.entity_id()) {
            sync(&self.seek, position.as_secs_f32().min(length), length, window, cx);
        }
        sync(&self.volume, volume, 1., window, cx);
        let seek = self.seek.clone();
        let toggle = player.clone();
        let menu = owner.clone();
        let mute = owner.clone();
        let view = cx.entity().downgrade();
        let scale = zoom(cx);
        let label = if failed {
            "Retry"
        } else if playing {
            "Pause"
        } else {
            "Play"
        };
        let id = if compact { "compact-play" } else { "audio-play" };
        let button = Button::new((id, key(block)))
            .ghost()
            .small()
            .tooltip(label)
            .accessibility_label(label)
            .map(|b| if failed { b.label(label) } else { b.icon(symbol(if playing { "pause" } else { "play" })) })
            .on_click(move |_, _, cx| toggle.update(cx, |p, cx| p.toggle(track.clone(), owner.clone(), cx)));
        let total = duration.map(time).unwrap_or_else(|| "–:––".into());
        let wide = total.len() > 5 || position.as_secs() >= 3600;
        h_stack()
            .id(if compact { "compact-bar" } else { "audio-bar" })
            .relative()
            .w_full()
            .min_w_0()
            .gap_1()
            .text_color(palette.ink)
            .capture_any_mouse_down(|_, window, _| window.prevent_default())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let visible = window.content_mask().bounds.intersects(&bounds);
                        let width = bounds.size.width.as_f32() / scale;
                        view.update(cx, |this, cx| {
                            if !visible {
                                this.cancel_preview(cx);
                            }
                            if (this.width - width).abs() > 0.5 {
                                this.width = width;
                                cx.notify();
                            }
                        })
                        .ok();
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .when(compact, |row| row.border_t_1().border_color(palette.rule).bg(palette.plate).px_2().py_1())
            .child(button)
            .when(failed, |row| row.child(div().text_size(ui(12.)).text_color(palette.danger).child("No sound device")))
            .when(compact, |row| {
                row.child(
                    div().min_w_0().max_w(relative(0.33)).overflow_hidden().child(
                        Button::new("recording")
                            .small()
                            .ghost()
                            .label(name.clone())
                            .tooltip(name)
                            .accessibility_label("Go to Recording")
                            .on_click(move |_, window, cx| {
                                jump.update(cx, |this, cx| this.show_recording(block, window, cx)).ok();
                            }),
                    ),
                )
            })
            .when(!failed, |row| {
                row.child(
                    div()
                        .font_family(mono_family())
                        .flex_shrink_0()
                        .text_size(ui(11.))
                        .text_color(palette.muted)
                        .w(ui(if wide { 144. } else { 94. }))
                        .text_center()
                        .child(format!("{} / {total}", time(position))),
                )
                .child(
                    div()
                        .id("seek")
                        .test_support()
                        .min_w(ui(32.))
                        .flex_1()
                        .capture_key_down(move |event, window, cx| {
                            if event.keystroke.modifiers != Modifiers::default() {
                                return;
                            }
                            let delta = match event.keystroke.key.as_str() {
                                "left" | "down" => -5.,
                                "right" | "up" => 5.,
                                _ => return,
                            };
                            cx.stop_propagation();
                            seek.update(cx, |s, cx| s.step_thumb(false, delta, window, cx));
                        })
                        .child(
                            Slider::new(&self.seek)
                                .tab_stop(true)
                                .disabled(duration.is_none_or(|d| d.is_zero()))
                                .accessibility_label("Seek"),
                        ),
                )
            })
            .when(!failed && self.width >= 265., |row| {
                row.child(
                    Button::new("speed")
                        .ghost()
                        .small()
                        .label(format!("{speed}×"))
                        .accessibility_label("Playback Speed")
                        .tooltip("Playback Speed")
                        .dropdown_menu(move |mut popup, _, _| {
                            for rate in SPEEDS {
                                let owner = menu.clone();
                                popup =
                                    popup.item(PopupMenuItem::new(format!("{rate}×")).checked(speed == rate).on_click(move |_, _, cx| {
                                        owner.update(cx, |this, cx| this.playback_speed(rate, cx)).ok();
                                    }));
                            }
                            popup
                        }),
                )
            })
            .when(!compact && !failed && self.width >= 395., |row| {
                let label = if muted { "Unmute" } else { "Mute" };
                row.child(
                    Button::new("mute")
                        .ghost()
                        .small()
                        .icon(symbol(if muted { "volume-x" } else { "volume-2" }))
                        .tooltip(label)
                        .accessibility_label(label)
                        .on_click(move |_, _, cx| {
                            mute.update(cx, |this, cx| {
                                this.media.update(cx, |p, cx| p.set_volume(if muted { p.audible } else { 0. }, cx));
                                this.playback_volume(cx);
                            })
                            .ok();
                        }),
                )
                .child(div().id("volume").w(ui(64.)).child(Slider::new(&self.volume).tab_stop(true).accessibility_label("Volume")))
            })
            .when(compact, |row| {
                row.child(
                    Button::new("close-player")
                        .ghost()
                        .small()
                        .icon(symbol("x"))
                        .tooltip("Close Player")
                        .accessibility_label("Close Player")
                        .on_click(move |_, _, cx| player.update(cx, |p, cx| p.close(cx))),
                )
            })
            .into_any_element()
    }
}

/* === Public Functions === */

pub(crate) fn audio(file: &File) -> bool {
    file.media_type().get(..6).is_some_and(|prefix| prefix.eq_ignore_ascii_case("audio/"))
}
pub(crate) fn video(file: &File) -> bool {
    file.media_type().get(..6).is_some_and(|prefix| prefix.eq_ignore_ascii_case("video/"))
}

/* === Private Functions === */

fn symbol(name: &str) -> Icon {
    Icon::empty().path(format!("icons/{name}.svg"))
}

fn sync(slider: &Entity<SliderState>, value: f32, max: f32, window: &mut Window, cx: &mut App) {
    slider.update(cx, |slider, cx| {
        if slider.max_value() != max {
            slider.set_max(max, window, cx);
        }
        if slider.value().end() != value {
            slider.set_value(value, window, cx);
        }
    });
}

/// Check the resulting block so escaped hashes, raw spans and math keep their meaning.
fn timestamp_text(source: &str, range: Range<usize>, at: Duration, target: Option<&str>) -> String {
    let mut call = markup::timestamp(at.as_secs() * 1000, target);
    if source[range.end..].starts_with(|c: char| c.is_alphanumeric() || matches!(c, '[' | '(')) {
        call.push(' ');
    }
    let mut candidate = source.to_owned();
    candidate.replace_range(range.clone(), &call);
    let parses = |text: &str, offset| {
        markup::parse(text).iter().any(|run| run.source.start == offset && matches!(run.kind, markup::InlineKind::Timestamp { .. }))
    };
    if parses(&candidate, range.start) {
        return call;
    }
    if source[..range.start].ends_with('\\') {
        candidate.insert(range.start, ' ');
        if parses(&candidate, range.start + 1) {
            return format!(" {call}");
        }
    }
    time(at)
}

fn time(value: Duration) -> String {
    let seconds = value.as_secs();
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn problem(file: &File, error: &Error) -> Problem {
    match error {
        Error::Codec(codec) => codec_problem(file, codec),
        Error::Read(_) => unreadable(file),
        _ => damaged(file),
    }
}

fn codec_problem(file: &File, codec: &str) -> Problem {
    let step = if cfg!(windows) {
        "On Windows N, install the Media Feature Pack from Optional Features and restart Windows."
    } else if cfg!(target_os = "linux") {
        "On Debian or Ubuntu, install gstreamer1.0-plugins-good and gstreamer1.0-libav. On Fedora, install gstreamer1-plugins-good and gstreamer1-plugin-libav."
    } else {
        "On macOS, open the file in an app that can export its audio."
    };
    Problem::new(format!("{codec} Codec Unavailable"))
        .detail(format!("This system cannot decode {}.", file.name))
        .step(step)
        .step("Convert the recording to WAV or MP3 and drop it in again.")
        .fix(Fix::OpenFile(file.hash.clone()))
}

fn damaged(file: &File) -> Problem {
    Problem::new("This Recording Cannot Be Played")
        .detail(format!("{} contains no readable audio.", file.name))
        .step("Open the file in another app to check the sound.")
        .step("Export the audio again and drop the new file here.")
        .fix(Fix::OpenFile(file.hash.clone()))
}

fn unreadable(file: &File) -> Problem {
    Problem::new("This Recording Cannot Be Read")
        .detail(file.name.clone())
        .step("Check that you have permission to read the file.")
        .step("Drop a readable copy into the outline.")
        .fix(Fix::OpenFile(file.hash.clone()))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Standard Library Imports
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    // Third Party Imports
    use gpui_kit::base::Root;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Entity, TestAppContext, WindowHandle};

    // Local Imports
    use super::{Error, Event, MediaPlayer, Outliner, State, key, problem};
    use crate::app::{
        Caret, Route,
        tests::{act, click_timestamp, open, secondary},
    };
    use kastalia_domain::{File, InsertBlock, NodeId, file_block, markup};
    use kastalia_media::Format;

    /// The test stream records commands and never touches the system output.
    pub(super) struct Player {
        position: Cell<Duration>,
        seeks: Cell<usize>,
        playing: Rc<Cell<bool>>,
        speed: Cell<f32>,
        volume: Cell<f32>,
    }

    impl Player {
        pub(super) fn open_at(path: std::path::PathBuf, position: Duration, speed: f32, volume: f32) -> Self {
            assert!(path.is_file());
            Self {
                position: Cell::new(position),
                seeks: Cell::new(0),
                playing: Rc::default(),
                speed: Cell::new(speed),
                volume: Cell::new(volume),
            }
        }

        pub(super) fn take_events(&mut self) -> std::sync::mpsc::Receiver<Event> {
            std::sync::mpsc::channel().1
        }

        pub(super) fn position(&self) -> Duration {
            self.position.get()
        }
        pub(super) fn seek(&self, at: Duration) {
            self.seeks.set(self.seeks.get() + 1);
            self.position.set(at);
        }
        pub(super) fn play(&self) {
            self.playing.set(true);
        }
        pub(super) fn pause(&self) {
            self.playing.set(false);
        }
        pub(super) fn set_volume(&self, volume: f32) {
            self.volume.set(volume);
        }
        pub(super) fn set_speed(&self, speed: f32) {
            self.speed.set(speed);
        }
    }

    fn wav(sample: u8) -> Vec<u8> {
        let mut bytes = b"RIFF".to_vec();
        bytes.extend(16036u32.to_le_bytes());
        bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        bytes.extend(8000u32.to_le_bytes());
        bytes.extend(16000u32.to_le_bytes());
        bytes.extend(b"\x02\0\x10\0data");
        bytes.extend(16000u32.to_le_bytes());
        bytes.resize(16044, sample);
        bytes
    }

    struct Session {
        window: WindowHandle<Root>,
        view: Entity<Outliner>,
        player: Entity<MediaPlayer>,
        parent: NodeId,
        blocks: Vec<NodeId>,
        file: File,
    }

    fn session(cx: &mut TestAppContext) -> Session {
        let (window, view) = open(cx);
        let (parent, blocks, file, player) = view.update(cx, |this, cx| {
            let today = this.workspace.today().unwrap();
            let parent = this.workspace.read(|g| g.node(today).unwrap().children[0]);
            let blocks = this
                .workspace
                .add_files(
                    parent,
                    &[
                        ("a.txt".into(), vec![1]),
                        ("one.wav".into(), wav(0)),
                        ("two.wav".into(), wav(1)),
                        ("b.txt".into(), vec![2]),
                        ("same.wav".into(), wav(0)),
                    ],
                )
                .unwrap();
            let file = this.workspace.read(|g| file_block::file_of(g.node(blocks[1]).unwrap()).unwrap());
            cx.notify();
            (parent, blocks, file, this.media.clone())
        });
        cx.run_until_parked();
        Session {
            window,
            view,
            player,
            parent,
            blocks,
            file,
        }
    }

    #[gpui_kit::test]
    fn timestamp_clicks_keep_the_editor_and_history(cx: &mut TestAppContext) {
        let (window, view) = open(cx);
        let (parent, first, nested, second, sibling, remote, explicit) = view.update(cx, |this, cx| {
            let page = this.workspace.today().unwrap();
            let parent = this.workspace.read(|g| g.node(page).unwrap().children[0]);
            let other = this.workspace.page("Audio").unwrap();
            let remote = this.workspace.add_files(other, &[("away.wav".into(), wav(3))]).unwrap()[0];
            let files = this.workspace.add_files(parent, &[("one.wav".into(), wav(0)), ("two.wav".into(), wav(1))]).unwrap();
            let nested = note(this, files[0], "#time(0:00.25)");
            let sibling = note(this, parent, "#time(1:40)");
            let label = this.workspace.ensure_label(remote).unwrap();
            let explicit = note(this, parent, &markup::timestamp(600, Some(&label)));
            cx.notify();
            (parent, files[0], nested, files[1], sibling, remote, explicit)
        });
        act(window, cx, |window, cx| view.update(cx, |this, cx| this.edit(parent, Caret::End, window, cx)));
        act(window, cx, |window, cx| window.input("draft", cx));
        let before = view.read_with(cx, |this, _| (this.workspace.revision(), this.route));
        for (block, recording, millis) in [(nested, first, 250), (nested, first, 250), (sibling, second, 1000), (explicit, remote, 600)] {
            act(window, cx, |window, cx| {
                let focus = window.focused(cx).unwrap();
                click_timestamp(window, block, cx);
                assert_eq!(window.focused(cx), Some(focus));
            });
            view.read_with(cx, |this, cx| {
                assert_eq!(this.editing, Some(parent));
                assert_eq!(this.editor.read(cx).value().as_ref(), "draft");
                assert_eq!(this.workspace.revision(), before.0);
                assert_eq!(this.route, before.1);
                let loaded = this.media.read(cx).loaded.as_ref().unwrap();
                assert_eq!(loaded.track.block, recording);
                assert_eq!(loaded.player.position(), Duration::from_millis(millis));
                assert!(loaded.player.playing.get());
            });
        }
        view.update(cx, |this, _| {
            assert!(this.workspace.undo().unwrap());
            assert!(this.workspace.read(|g| g.node(explicit).is_none()));
        });
    }

    fn note(this: &mut Outliner, parent: NodeId, content: &str) -> NodeId {
        let block = this.workspace.allocate();
        let order = this.workspace.read(|g| g.order_at(parent, g.node(parent).unwrap().children.len(), None));
        this.workspace
            .apply(InsertBlock {
                block,
                parent,
                order,
                content: content.into(),
            })
            .unwrap();
        block
    }

    #[gpui_kit::test]
    fn embedded_timestamp_uses_its_source_page(cx: &mut TestAppContext) {
        let (window, view) = open(cx);
        let (parent, recording, timestamp) = view.update(cx, |this, cx| {
            let page = this.workspace.today().unwrap();
            let parent = this.workspace.read(|g| g.node(page).unwrap().children[0]);
            let source = this.workspace.page("Other").unwrap();
            let recording = this.workspace.add_files(source, &[("source.wav".into(), wav(0))]).unwrap()[0];
            let timestamp = note(this, source, "#time(0:00.25)");
            let label = this.workspace.ensure_label(timestamp).unwrap();
            note(this, parent, &markup::block_embed(&label));
            cx.notify();
            (parent, recording, timestamp)
        });
        act(window, cx, |window, cx| view.update(cx, |this, cx| this.edit(parent, Caret::End, window, cx)));
        act(window, cx, |window, cx| {
            let focus = window.focused(cx);
            click_timestamp(window, timestamp, cx);
            assert_eq!(window.focused(cx), focus);
        });
        view.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(parent));
            assert_eq!(this.edit_host, None);
            assert_eq!(this.media.read(cx).loaded.as_ref().unwrap().track.block, recording);
        });
    }

    #[gpui_kit::test]
    fn timestamp_notices_explain_each_refusal(cx: &mut TestAppContext) {
        let (window, view) = open(cx);
        let (block, video, broken) = view.update(cx, |this, cx| {
            let page = this.workspace.today().unwrap();
            let block = this.workspace.read(|g| g.node(page).unwrap().children[0]);
            let files = this.workspace.add_files(block, &[("film.mp4".into(), wav(1)), ("bad.wav".into(), vec![1, 2])]).unwrap();
            cx.notify();
            (block, files[0], files[1])
        });
        act(window, cx, |window, cx| view.update(cx, |this, cx| this.edit(block, Caret::End, window, cx)));
        act(window, cx, |window, cx| window.press(&secondary("shift-t"), cx));
        view.update(cx, |this, cx| {
            assert!(this.notice.as_ref().unwrap().contains("Play a recording first"));
            assert!(this.editor.read(cx).value().is_empty());
            for (target, reason) in [
                (None, "no recording before"),
                (Some(NodeId(17)), "deleted or is not in this graph"),
                (Some(block), "holds no recording"),
                (Some(video), "choose Open"),
                (Some(broken), "cannot be played"),
            ] {
                this.play_timestamp(block, 100, target, cx);
                assert!(this.notice.as_ref().unwrap().contains(reason), "{:?}", this.notice);
                assert!(this.media.read(cx).loaded.is_none());
            }
        });
    }

    #[gpui_kit::test]
    fn inserting_the_time_is_one_typing_edit(cx: &mut TestAppContext) {
        let Session { window, view, player, parent, blocks, .. } = session(cx);
        let block = view.update(cx, |this, cx| {
            let block = note(this, blocks[1], "take thisword");
            cx.notify();
            block
        });
        act(window, cx, |window, cx| window.click(("audio-play", key(blocks[1])), cx));
        player.update(cx, |p, cx| {
            let track = p.loaded.as_ref().unwrap().track.clone();
            p.toggle(track, view.downgrade(), cx);
            p.loaded.as_ref().unwrap().player.seek(Duration::from_millis(100999));
        });
        act(window, cx, |window, cx| view.update(cx, |this, cx| this.edit(block, Caret::End, window, cx)));
        view.update(cx, |this, cx| this.editor.update(cx, |editor, cx| editor.set_selected_range(5..9, cx)));
        act(window, cx, |window, cx| {
            let focus = window.focused(cx).unwrap();
            window.press(&secondary("shift-t"), cx);
            assert_eq!(window.focused(cx), Some(focus));
        });
        view.read_with(cx, |this, cx| {
            let editor = this.editor.read(cx);
            assert_eq!(editor.value().as_ref(), "take #time(1:40) word");
            assert_eq!(editor.cursor(), "take #time(1:40) ".len());
        });
        act(window, cx, |window, cx| window.press(&secondary("z"), cx));
        view.read_with(cx, |this, cx| assert_eq!(this.editor.read(cx).value().as_ref(), "take thisword"));
        act(window, cx, |window, cx| view.update(cx, |this, cx| this.edit(parent, Caret::End, window, cx)));
        act(window, cx, |window, cx| window.input("/timestamp", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        view.read_with(cx, |this, cx| {
            assert_eq!(this.editor.read(cx).value().as_ref(), markup::timestamp(100000, this.workspace.index().label_of(blocks[1])));
            let loaded = this.media.read(cx).loaded.as_ref().unwrap();
            assert_eq!(loaded.state, State::Paused);
            assert_eq!(loaded.player.position(), Duration::from_millis(100999));
        });
    }

    #[test]
    fn timestamp_spacing_follows_the_surrounding_markup() {
        let at = Duration::from_millis(100999);
        assert_eq!(super::timestamp_text("\\", 1..1, at, None), " #time(1:40)");
        for suffix in ["letter", "[body]", "(", "é"] {
            assert_eq!(super::timestamp_text(suffix, 0..0, at, None), "#time(1:40) ");
        }
        for suffix in ["", " ", ".", ",", ")"] {
            assert_eq!(super::timestamp_text(suffix, 0..0, at, None), "#time(1:40)");
        }
        for (text, index) in [("`raw`", 2), ("$x$", 1), ("```rs\nx\n```", 6)] {
            assert_eq!(super::timestamp_text(text, index..index, at, None), "1:40");
        }
    }

    #[gpui_kit::test]
    fn command_palette_inserts_at_the_editors_selection(cx: &mut TestAppContext) {
        let Session { window, view, parent, blocks, .. } = session(cx);
        act(window, cx, |window, cx| window.click(("audio-play", key(blocks[1])), cx));
        act(window, cx, |window, cx| view.update(cx, |this, cx| this.edit(parent, Caret::End, window, cx)));
        act(window, cx, |window, cx| window.input("keep this", cx));
        view.update(cx, |this, cx| this.editor.update(cx, |editor, cx| editor.set_selected_range(5..9, cx)));
        act(window, cx, |window, cx| window.press(&secondary("shift-p"), cx));
        act(window, cx, |window, cx| window.input("insert timestamp", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        view.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(parent));
            let label = this.workspace.index().label_of(blocks[1]);
            assert!(label.is_some());
            assert_eq!(this.editor.read(cx).value().as_ref(), format!("keep {}", markup::timestamp(0, label)));
        });
    }

    #[gpui_kit::test]
    fn shortcut_in_the_code_box_writes_a_plain_time(cx: &mut TestAppContext) {
        let Session { window, view, player, parent, blocks, .. } = session(cx);
        let block = view.update(cx, |this, cx| {
            let block = note(this, parent, "```text\nx\n```");
            cx.notify();
            block
        });
        act(window, cx, |window, cx| window.click(("audio-play", key(blocks[1])), cx));
        player.read_with(cx, |p, _| p.loaded.as_ref().unwrap().player.seek(Duration::from_secs(70)));
        act(window, cx, |window, cx| view.update(cx, |this, cx| this.edit(block, Caret::End, window, cx)));
        act(window, cx, |window, cx| window.press(&secondary("shift-t"), cx));
        view.read_with(cx, |this, cx| {
            assert_eq!(this.code_box.editor.read(cx).value().as_ref(), "x1:10");
            assert_eq!(this.editor.read(cx).value().as_ref(), "```text\nx1:10\n```");
        });
    }

    #[gpui_kit::test]
    fn playback_checkpoints_and_settings_survive_reopening(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("positions.json");
        let config = dir.path().join("settings.toml");
        cx.update(|cx| super::Positions::shared(Some(path.clone()), true, cx));
        let Session { window, view, player, blocks, file, .. } = session(cx);
        view.update(cx, |this, cx| {
            this.config_dir = Some(dir.path().to_owned());
            this.playback_speed(1.5, cx);
            this.media.update(cx, |p, cx| p.set_volume(0.25, cx));
            assert_eq!(crate::settings::Settings::load(&config).playback.volume, 1.);
            this.playback_volume(cx);
        });
        act(window, cx, |window, cx| window.click(("audio-play", key(blocks[1])), cx));
        player.update(cx, |p, cx| {
            p.event(
                Event::Ready(Format {
                    channels: 1,
                    rate: 8000,
                    duration: Some(Duration::from_secs(60)),
                }),
                &view.downgrade(),
                cx,
            );
            p.loaded.as_ref().unwrap().player.seek(Duration::from_secs(16));
        });
        cx.run_until_parked();
        for _ in 0..150 {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
        }
        let saved = crate::settings::Settings::load(&config).playback;
        assert_eq!((saved.speed, saved.volume), (1.5, 0.25));
        let entries: Vec<(String, u64)> = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(entries, [(file.hash.clone(), 16000)]);
        view.update(cx, |this, cx| this.remember_positions(false, cx));
        cx.run_until_parked();
        assert!(!path.exists());
        assert!(!crate::settings::Settings::load(&config).playback.remember_positions);
    }

    #[gpui_kit::test]
    fn pause_and_switch_resume_until_the_end_or_opt_out(cx: &mut TestAppContext) {
        let Session { window, view, player, blocks, file, .. } = session(cx);
        let play = |block, cx: &mut TestAppContext| act(window, cx, |window, cx| window.click(("audio-play", key(block)), cx));
        play(blocks[1], cx);
        let at = Duration::from_secs(17);
        player.update(cx, |p, cx| {
            p.probes.insert(file.hash.clone(), Some(Ok(Some(Duration::from_secs(60)))));
            p.seek(&file, at, cx);
        });
        play(blocks[1], cx);
        player.read_with(cx, |p, _| assert_eq!(p.positions.get(&file.hash), at));
        play(blocks[2], cx);
        play(blocks[1], cx);
        player.update(cx, |p, cx| {
            assert_eq!(p.loaded.as_ref().unwrap().player.position(), at);
            p.event(Event::Ended, &view.downgrade(), cx);
            assert_eq!(p.positions.get(&file.hash), Duration::ZERO);
            p.seek(&file, at, cx);
            p.close(cx);
            assert_eq!(p.positions.get(&file.hash), at);
        });
        view.update(cx, |this, cx| this.remember_positions(false, cx));
        player.read_with(cx, |p, _| assert_eq!(p.position(&file), Duration::ZERO));
    }

    #[gpui_kit::test]
    fn tiles_split_galleries_and_playback_leaves_the_editor_and_graph_alone(cx: &mut TestAppContext) {
        let Session {
            window,
            view,
            player,
            parent,
            blocks,
            file,
        } = session(cx);
        let first = blocks[1];
        let second = blocks[2];
        let before = view.read_with(cx, |this, _| this.workspace.revision());
        act(window, cx, |window, cx| {
            window.find(("block", key(blocks[0])));
            window.find(("block", key(blocks[3])));
            window.find(("audio", key(first)));
            view.update(cx, |this, cx| this.edit(parent, Caret::End, window, cx));
        });
        player.read_with(cx, |p, _| {
            assert_eq!(p.probes.len(), 2);
            assert_eq!(p.duration(&file), Some(Duration::from_secs(1)));
        });
        act(window, cx, |window, cx| {
            let focus = window.focused(cx).unwrap();
            window.within(("audio", key(first))).click("seek", cx);
            assert_eq!(window.focused(cx), Some(focus));
        });
        player.read_with(cx, |p, _| {
            assert!(p.preview.is_none());
            assert!(p.position(&file) > Duration::ZERO);
        });
        act(window, cx, |window, cx| {
            let focus = window.focused(cx).unwrap();
            window.click(("audio-play", key(first)), cx);
            assert_eq!(window.focused(cx), Some(focus));
        });
        let notices = Rc::new(Cell::new(0));
        let count = notices.clone();
        let _watch = cx.update(|cx| cx.observe(&view, move |_, _| count.set(count.get() + 1)));
        let ticks = Rc::new(Cell::new(0));
        let clock = ticks.clone();
        let _ticks = cx.update(|cx| {
            cx.subscribe(&player, move |_, event: &super::Refresh, _| {
                if event.0 == Some(first) {
                    clock.set(clock.get() + 1);
                }
            })
        });
        player.update(cx, |p, cx| {
            assert_eq!(p.loaded.as_ref().unwrap().state, State::Opening);
            assert!(p.position(&file) > Duration::ZERO);
            p.event(
                Event::Ready(Format {
                    channels: 1,
                    rate: 8000,
                    duration: Some(Duration::from_secs(1)),
                }),
                &view.downgrade(),
                cx,
            );
            assert!(p.timer.is_some());
        });
        cx.run_until_parked();
        player.update(cx, |p, cx| {
            let track = p.loaded.as_ref().unwrap().track.clone();
            p.toggle(track.clone(), view.downgrade(), cx);
            assert!(p.timer.is_none());
            p.seek(&file, Duration::from_millis(250), cx);
            p.set_speed(1.25, cx);
            p.set_volume(0.5, cx);
            p.toggle(track, view.downgrade(), cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(150));
        cx.run_until_parked();
        assert_eq!(ticks.get(), 1);
        assert_eq!(notices.get(), 0);
        act(window, cx, |window, cx| window.click(("compact-play", key(first)), cx));
        player.update(cx, |p, cx| {
            assert_eq!(p.loaded.as_ref().unwrap().state, State::Paused);
            assert!(p.timer.is_none());
            p.seek(&file, Duration::from_millis(350), cx);
        });
        act(window, cx, |window, cx| window.click(("audio-play", key(first)), cx));
        let playing = player.read_with(cx, |p, _| p.loaded.as_ref().unwrap().player.playing.clone());
        assert!(playing.get());
        act(window, cx, |window, cx| window.click(("audio-play", key(second)), cx));
        assert!(!playing.get());
        player.read_with(cx, |p, _| {
            assert_eq!(p.loaded.as_ref().unwrap().track.block, second);
            assert_eq!(p.position(&file), Duration::ZERO, "a position in the first five seconds is forgotten");
        });
        act(window, cx, |window, cx| window.click(("audio-play", key(first)), cx));
        act(window, cx, |window, cx| {
            view.update(cx, |this, cx| {
                assert_eq!(this.editing, Some(parent));
                assert_eq!(this.workspace.revision(), before);
                this.navigate(Route::Pages, window, cx);
            })
        });
        player.read_with(cx, |p, _| assert_eq!(p.position(&p.loaded.as_ref().unwrap().track.file), Duration::ZERO));
        act(window, cx, |window, cx| window.click("recording", cx));
        view.read_with(cx, |this, _| {
            assert!(matches!(this.route, Route::Page(_)));
            assert!(this.editing.is_none());
        });
        act(window, cx, |window, cx| {
            view.update(cx, |this, cx| {
                this.history(true, window, cx);
                assert!(this.workspace.read(|g| g.node(parent).unwrap().children.is_empty()));
            })
        });
        player.read_with(cx, |p, _| assert!(p.loaded.is_none()));
    }

    #[gpui_kit::test]
    fn failures_retry_end_delete_and_switch(cx: &mut TestAppContext) {
        let Session { window, view, player, blocks, file, .. } = session(cx);
        let first = blocks[1];
        let play = |cx: &mut TestAppContext| act(window, cx, |window, cx| window.click(("audio-play", key(first)), cx));
        play(cx);
        player.update(cx, |p, cx| {
            p.set_speed(1.5, cx);
            p.set_volume(0.4, cx);
            p.seek(&file, Duration::from_millis(400), cx);
            p.event(Event::Failed(Error::NoDevice), &view.downgrade(), cx);
            assert_eq!(p.loaded.as_ref().unwrap().state, State::Failed);
            assert!(p.duration(&file).is_some());
        });
        cx.run_until_parked();
        play(cx);
        player.update(cx, |p, cx| {
            let stream = &p.loaded.as_ref().unwrap().player;
            assert_eq!((stream.position(), stream.speed.get(), stream.volume.get()), (Duration::from_millis(400), 1.5, 0.4));
            p.event(Event::Ended, &view.downgrade(), cx);
            assert_eq!(p.position(&file), Duration::from_secs(1));
        });
        act(window, cx, |window, cx| window.click("close-player", cx));
        player.read_with(cx, |p, _| assert!(p.loaded.is_none()));
        play(cx);
        act(window, cx, |window, cx| view.update(cx, |this, cx| this.delete_block(first, window, cx)));
        player.read_with(cx, |p, _| assert!(p.loaded.is_none()));
        act(window, cx, |window, cx| view.update(cx, |this, cx| this.history(true, window, cx)));
        player.read_with(cx, |p, _| assert!(p.loaded.is_none()));
        play(cx);
        let data = tempfile::tempdir().unwrap();
        act(window, cx, |window, cx| {
            view.update(cx, |this, cx| {
                this.data_dir = data.path().to_owned();
                this.switch_graph("Another", window, cx);
            })
        });
        player.read_with(cx, |p, _| assert!(p.loaded.is_none()));
    }

    #[gpui_kit::test]
    fn probes_are_shared_and_bad_audio_never_offers_play(cx: &mut TestAppContext) {
        let (window, view) = open(cx);
        let (player, blocks, bad) = view.update(cx, |this, cx| {
            let page = this.workspace.today().unwrap();
            let blocks = this
                .workspace
                .add_files(
                    page,
                    &[
                        ("bad.wav".into(), vec![1, 2]),
                        ("again.wav".into(), vec![1, 2]),
                        ("silent.mp4".into(), wav(2)),
                        ("also.wav".into(), wav(3)),
                    ],
                )
                .unwrap();
            let bad = this.workspace.read(|g| file_block::file_of(g.node(blocks[0]).unwrap()).unwrap());
            let rows = blocks.iter().map(|id| (*id, 0)).collect();
            this.render_rows(rows, &[], cx);
            let player = this.media.read(cx);
            assert_eq!(player.running, 2);
            assert_eq!(player.pending.len(), 1);
            cx.notify();
            (this.media.clone(), blocks, bad)
        });
        cx.run_until_parked();
        act(window, cx, |window, cx| {
            assert!(window.try_find(("audio-play", key(blocks[0]))).is_none());
            assert!(window.try_find(("audio-play", key(blocks[2]))).is_none());
            window.find(("block", key(blocks[2])));
            view.update(cx, |this, cx| {
                assert_eq!(this.file_problem(Some(&bad), cx).unwrap().title.as_ref(), "This Recording Cannot Be Played");
                assert!(this.file_problem(None, cx).is_some());
                let mut missing = bad.clone();
                missing.hash = "0".repeat(64);
                assert_eq!(this.file_problem(Some(&missing), cx).unwrap().title.as_ref(), "This File Is Not on This Device");
            });
        });
        player.read_with(cx, |p, _| {
            assert_eq!(p.running, 0);
            assert_eq!(p.probes.len(), 3);
            assert!(p.pending.is_empty());
        });
    }

    #[gpui_kit::test]
    fn changing_the_source_stops_playback(cx: &mut TestAppContext) {
        let Session { window, view, player, blocks, .. } = session(cx);
        let block = blocks[1];
        act(window, cx, |window, cx| window.click(("audio-play", key(block)), cx));
        act(window, cx, |_, cx| {
            view.update(cx, |this, cx| {
                this.workspace.apply(kastalia_domain::EditBlock { block, content: "Notes".into() }).unwrap();
                cx.notify();
            })
        });
        player.read_with(cx, |p, _| assert!(p.loaded.is_none()));
    }

    #[gpui_kit::test]
    fn seek_preview_commits_once_and_end_replays_from_zero(cx: &mut TestAppContext) {
        let Session { window, view, player, blocks, file, .. } = session(cx);
        act(window, cx, |window, cx| window.click(("audio-play", key(blocks[1])), cx));
        let source = view.entity_id();
        player.update(cx, |p, cx| {
            let change = |n: f32| super::SliderEvent::Change(n.into());
            let release = |n: f32| super::SliderEvent::Release(n.into());
            p.scrub(source, &file, &change(1.), cx);
            p.event(Event::Ended, &view.downgrade(), cx);
            p.scrub(source, &file, &change(0.75), cx);
            assert_eq!(p.position(&file), Duration::from_millis(750));
            assert_eq!(p.loaded.as_ref().unwrap().player.seeks.get(), 0);
            p.scrub(source, &file, &release(0.75), cx);
            let loaded = p.loaded.as_ref().unwrap();
            assert_eq!(loaded.player.seeks.get(), 1);
            assert_eq!(loaded.player.position(), Duration::from_millis(750));
            assert_eq!(loaded.state, State::Playing);
            p.scrub(source, &file, &change(0.25), cx);
            p.cancel_preview(source, cx);
            p.scrub(source, &file, &release(0.25), cx);
            assert_eq!(p.position(&file), Duration::from_millis(750));
            p.event(Event::Ended, &view.downgrade(), cx);
            assert_eq!(p.position(&file), Duration::from_secs(1));
            let track = p.loaded.as_ref().unwrap().track.clone();
            p.toggle(track, view.downgrade(), cx);
            assert_eq!(p.position(&file), Duration::ZERO);
            p.event(Event::Ended, &view.downgrade(), cx);
            p.close(cx);
            assert_eq!(p.position(&file), Duration::ZERO);
        });
    }

    #[gpui_kit::test]
    fn sliders_take_arrows_in_focus_order(cx: &mut TestAppContext) {
        let Session { window, view, player, file, .. } = session(cx);
        player.update(cx, |p, cx| {
            p.probes.insert(file.hash.clone(), Some(Ok(Some(Duration::from_secs(60)))));
            p.set_volume(0.5, cx);
        });
        act(window, cx, |window, cx| {
            for label in ["Seek", "Volume"] {
                let mut found = false;
                for _ in 0..64 {
                    window.focus_next(cx);
                    window.render_frame(cx);
                    if gpui_kit::base::test_support::snapshots(window).iter().any(|s| s.label() == Some(label) && s.focused() == Some(true))
                    {
                        found = true;
                        break;
                    }
                }
                assert!(found, "{label} is reachable");
                window.press("right", cx);
            }
        });
        view.read_with(cx, |this, _| assert!((this.settings.playback.volume - 0.55).abs() < 0.001));
        player.read_with(cx, |p, _| {
            assert_eq!(p.position(&file), Duration::from_secs(5));
            assert!((p.volume - 0.55).abs() < 0.001);
            assert!(p.preview.is_none());
        });
    }

    #[gpui_kit::test]
    fn dragging_the_seek_bar_commits_once(cx: &mut TestAppContext) {
        let Session { window, player, blocks, .. } = session(cx);
        act(window, cx, |window, cx| window.click(("audio-play", key(blocks[1])), cx));
        act(window, cx, |window, cx| {
            let bounds = window.within(("audio", key(blocks[1]))).find("seek").bounds();
            let from = bounds.center();
            let to = gpui_kit::point(from.x + bounds.size.width * 0.3, from.y);
            window.drag(from, to, cx);
        });
        player.read_with(cx, |p, _| {
            assert!(p.preview.is_none());
            let stream = &p.loaded.as_ref().unwrap().player;
            assert_eq!(stream.seeks.get(), 1);
            assert!(stream.position() > Duration::from_millis(500));
        });
    }

    #[gpui_kit::test]
    fn dragging_an_audio_bullet_moves_its_block(cx: &mut TestAppContext) {
        let Session { window, view, blocks, parent, .. } = session(cx);
        act(window, cx, |window, cx| {
            let from = window.within(("block", key(blocks[2]))).find("bullet").bounds().center();
            let to = window.within(("block", key(blocks[1]))).find("bullet").bounds().center();
            window.drag(from, to, cx);
        });
        view.read_with(cx, |v, _| v.workspace.read(|g| assert_eq!(g.node(parent).unwrap().children[1], blocks[2])));
    }

    #[gpui_kit::test]
    fn clicking_an_audio_bullet_zooms_like_any_block(cx: &mut TestAppContext) {
        let Session { window, view, blocks, .. } = session(cx);
        act(window, cx, |window, cx| {
            window.within(("block", key(blocks[1]))).click("bullet", cx);
        });
        view.read_with(cx, |v, _| assert!(matches!(v.route, Route::Block(block) if block == blocks[1])));
    }

    #[gpui_kit::test]
    fn recording_cards(cx: &mut TestAppContext) {
        let Session { file, .. } = session(cx);
        for (error, title) in [
            (Error::Codec("AAC"), "AAC Codec Unavailable"),
            (Error::NotAudio, "This Recording Cannot Be Played"),
            (Error::Damaged, "This Recording Cannot Be Played"),
            (Error::Read(std::io::Error::other("missing")), "This Recording Cannot Be Read"),
        ] {
            let card = problem(&file, &error);
            assert_eq!(card.title.as_ref(), title);
            assert!(!card.steps.is_empty());
            assert_eq!(card.fixes, vec![crate::problem::Fix::OpenFile(file.hash.clone())]);
        }
    }
}

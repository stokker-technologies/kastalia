/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Speech to Text and Dictate: transcribing an attached recording, or what is said into the microphone,
// into the dialog's text. Closing the dialog cancels its session, wherever its work is by then.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::*;

// Local Imports
use super::{Choice, GOOGLE, Mode, VoiceForm, explain};
use crate::app::Outliner;
use crate::components::h_stack;
use crate::dialog::{Confirm, Form};
use crate::theme::ui;
use kastalia_voice::Recognizer;

/* === Constants === */

/// The longest dictation, the most Google transcribes in one request.
const MAX_DICTATION: Duration = Duration::from_secs(60);

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What Speech to Text and Dictate listen to.
#[derive(Default)]
pub(super) struct Listening {
    /// The attached clip, by its name and blob hash; `None` to dictate.
    clip: Option<(String, String)>,

    // Bind audio to the provider validated when this dialog opened.
    recognizer: Option<Arc<dyn Recognizer>>,
    dialog: Option<DialogId>,
    pub(super) session: Arc<ListenSession>,
    phase: Phase,
}

#[derive(Default)]
pub(super) struct ListenSession {
    cancelled: AtomicBool,
    // Only transfer the handle under this lock. Device startup and joins happen outside it.
    capture: Mutex<Option<kastalia_media::Capture>>,
}

/// Owned only by the dialog builder, never by a rendered button or a background job.
struct Dismiss(Arc<ListenSession>);

/* === Enums === */

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Starting,
    Recording,
    Stopping,
}

/* === Traits === */

/* === Implementations === */

impl Drop for Dismiss {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl Listening {
    fn current(&self, id: DialogId) -> bool {
        self.dialog == Some(id) && self.session.active()
    }
}

impl ListenSession {
    fn active(&self) -> bool {
        !self.cancelled.load(Ordering::Acquire)
    }

    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.capture.lock().unwrap().take();
    }

    fn start(&self) -> Result<(), kastalia_media::Error> {
        let capture = kastalia_media::Microphone::start_while(MAX_DICTATION, || self.active())?;
        let mut slot = self.capture.lock().unwrap();
        if self.active() {
            *slot = capture;
        }
        Ok(())
    }
}

impl Outliner {
    /// Opens Speech to Text for the audio attached to the edited block or one of its children.
    pub(crate) fn open_speech_to_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_listen(true, window, cx);
    }

    /// Opens Dictate, which records from the microphone and inserts what was said at the caret.
    pub(crate) fn open_dictate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_listen(false, window, cx);
    }

    fn request_listen(&mut self, attached: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_voice(Mode::Listen, window, cx) {
            return;
        }
        if let Some(model) = self.selected_model() {
            // Recheck on demand even if Settings was never opened, or another
            // instance has since removed the model.
            let models = self.voice.models.read(cx).store().clone();
            let check = cx.background_spawn(async move { models.installed(model.id) });
            let workspace = self.workspace.session();
            let editing = self.editing;
            self.voice.generation += 1;
            let generation = self.voice.generation;
            cx.spawn_in(window, async move |this, cx| {
                let installed = check.await;
                this.update_in(cx, |this, window, cx| {
                    if generation != this.voice.generation
                        || this.selected_model() != Some(model)
                        || !workspace.belongs_to(&this.workspace)
                        || editing != this.editing
                        || window.has_active_dialog(cx)
                    {
                        return;
                    }
                    if !installed || this.voice.models.read(cx).is_removing(model.id) {
                        this.inform(format!("Download {} in Settings > Speech and Translation first", model.name));
                        cx.notify();
                    } else if !this.refuse_voice(Mode::Listen, window, cx) {
                        this.begin_listen(attached, window, cx);
                    }
                })
                .ok();
            })
            .detach();
            return;
        }
        self.begin_listen(attached, window, cx);
    }

    /// The provider chosen in Settings, when it can be used.
    fn recognizer(&mut self, cx: &App) -> Option<Arc<dyn Recognizer>> {
        if self.settings.speech.recognizer.as_deref().unwrap_or(GOOGLE) == GOOGLE {
            return self.voice_services().map(|services| services.recognizer);
        }
        if let Some(model) = self.selected_model() {
            return Some(Arc::new(kastalia_voice::WhisperRecognizer::new(self.voice.models.read(cx).store(), model.id).ok()?));
        }
        None
    }

    fn begin_listen(&mut self, attached: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !attached {
            return self.open_listen(None, window, cx);
        }
        let Some(block) = self.editing else { return };
        let clip = self.workspace.read(|graph| {
            let node = graph.node(block)?;
            std::iter::once(block)
                .chain(node.children.iter().copied())
                .filter_map(|id| graph.node(id))
                .flat_map(kastalia_domain::file_block::files)
                .find(crate::media::audio)
                .map(|file| (file.name, file.hash))
        });
        let Some(clip) = clip else {
            self.inform("This block has no audio. Attach a recording to it, or use Dictate.");
            return cx.notify();
        };
        self.open_listen(Some(clip), window, cx);
    }

    pub(super) fn close_listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let listening = &mut self.voice.listening;
        listening.session.cancel();
        if let Some(id) = listening.dialog.take() {
            window.close_dialog_by_id(id, cx);
        }
    }

    fn open_listen(&mut self, clip: Option<(String, String)>, window: &mut Window, cx: &mut Context<Self>) {
        let (_, target) = self.voice_target(false, cx);
        let title = if clip.is_some() { "Speech to Text" } else { "Dictate" };
        self.prepare_voice(Mode::Listen, String::new(), target, window, cx);
        let (body, confirm, run) = (cx.entity().downgrade(), cx.entity().downgrade(), cx.entity().downgrade());
        let session = Arc::new(ListenSession::default());
        let dismiss = Dismiss(session.clone());
        let insert = session.clone();
        let dialog = Form::new(title, move |window, cx| {
            run.update(cx, |this, cx| {
                // Form closes before invoking its action. Check identity even after dismissal.
                if Arc::ptr_eq(&insert, &this.voice.listening.session) && !this.voice.busy && this.voice.listening.phase == Phase::Idle {
                    this.insert_transcript(window, cx);
                }
            })
            .ok();
        })
        .body(move |_, cx| {
            let _guard = &dismiss;
            body.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_voice(this.downgrade(), cx))
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let form = &this.read(cx).voice;
            let ready =
                !form.busy && form.listening.phase == Phase::Idle && form.target.is_some() && !form.text.read(cx).value().trim().is_empty();
            Some(Confirm::primary("Insert").enabled(ready))
        })
        .open_scoped(window, cx);
        self.voice.listening = Listening {
            recognizer: self.recognizer(cx),
            clip,
            dialog: Some(dialog),
            session,
            phase: Phase::Idle,
        };
    }

    fn insert_transcript(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.voice.text.read(cx).value().trim().to_owned();
        if !text.is_empty() {
            self.insert_voice_text(text, "transcript", window, cx);
        }
    }

    fn clear_transcript(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.voice.error = None;
        self.voice.text.update(cx, |input, cx| input.set_value("", window, cx));
    }

    /// Transcribes the attached clip, decoded on a worker.
    fn transcribe_clip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, hash)) = self.voice.listening.clip.clone() else { return };
        let blobs = self.workspace.blob_store();
        self.clear_transcript(window, cx);
        self.listen_to(
            move || {
                let path = blobs.local_path(&hash).ok();
                with_audio_path(
                    path,
                    || {
                        // Bound the fallback for stores without a local cache.
                        blobs.get_limited(&hash, 128 * 1024 * 1024).map_err(|error| format!("The recording cannot be read: {error}"))
                    },
                    |path| kastalia_media::decode_for_speech(path).map_err(|error| format!("This recording cannot be read: {error}")),
                )
            },
            window,
            cx,
        );
    }

    fn start_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.voice.listening.dialog else { return };
        let session = self.voice.listening.session.clone();
        self.clear_transcript(window, cx);
        self.voice.listening.phase = Phase::Starting;
        cx.notify();
        let start = cx.background_spawn(async move { session.start() });
        cx.spawn_in(window, async move |this, cx| {
            let result = start.await;
            let started = this.update_in(cx, |this, _, cx| {
                if !this.voice.listening.current(id) {
                    return false;
                }
                cx.notify();
                if let Err(error) = result {
                    this.voice.listening.phase = Phase::Idle;
                    this.voice.error = Some(format!("The microphone cannot be used: {error}"));
                    return false;
                }
                this.voice.listening.phase = Phase::Recording;
                true
            });
            if !matches!(started, Ok(true)) {
                return;
            }
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let recording = this.update_in(cx, |this, window, cx| {
                    let listening = &this.voice.listening;
                    if !listening.current(id) || listening.phase != Phase::Recording {
                        return false;
                    }
                    if listening.session.capture.lock().unwrap().as_ref().is_some_and(|capture| capture.is_finished()) {
                        this.stop_recording(window, cx);
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(recording, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn stop_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let listening = &mut self.voice.listening;
        let Some(id) = listening.dialog else { return };
        let Some(capture) = listening.session.capture.lock().unwrap().take() else { return };
        listening.phase = Phase::Stopping;
        cx.notify();
        let stop = cx.background_spawn(async move { capture.stop().map_err(|error| format!("The recording failed: {error}")) });
        cx.spawn_in(window, async move |this, cx| {
            let audio = stop.await;
            this.update_in(cx, |this, window, cx| {
                if this.voice.listening.current(id) {
                    this.voice.listening.phase = Phase::Idle;
                    this.listen_to(move || audio, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Transcribes the audio `source` gives, on a worker, into the dialog's text.
    fn listen_to(
        &mut self, source: impl FnOnce() -> Result<kastalia_media::Pcm, String> + Send + 'static, window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(language) = VoiceForm::chosen(&self.voice.language, cx) else {
            self.voice.error = Some("Choose the language spoken first.".to_owned());
            return cx.notify();
        };
        let Some(recognizer) = self.voice.listening.recognizer.clone() else {
            self.voice.error = Some("Download the speech model in Settings > Speech and Translation, or choose Google there.".to_owned());
            return cx.notify();
        };
        let Some(id) = self.voice.listening.dialog else { return };
        let session = self.voice.listening.session.clone();
        (self.voice.busy, self.voice.error) = (true, None);
        cx.notify();
        let heard = cx.background_spawn(async move {
            if !session.active() {
                return Err("Transcription cancelled.".to_owned());
            }
            let audio = source()?;
            if !session.active() {
                return Err("Transcription cancelled.".to_owned());
            }
            let recording = kastalia_voice::Recording {
                pcm: audio.pcm,
                sample_rate: audio.sample_rate,
                language,
                alternatives: Vec::new(),
            };
            recognizer.recognize(&recording).map_err(|error| explain(&error, Mode::Listen))
        });
        cx.spawn_in(window, async move |this, cx| {
            let heard = heard.await;
            this.update_in(cx, |this, window, cx| {
                if !this.voice.listening.current(id) {
                    return;
                }
                this.voice.busy = false;
                match heard {
                    Ok(transcript) if transcript.text.trim().is_empty() => {
                        this.voice.error = Some("No speech was recognized. Check the language spoken and try again.".to_owned());
                    }
                    // Each request starts with an empty field. Preserve corrections typed while waiting.
                    Ok(_) if !this.voice.text.read(cx).value().is_empty() => {}
                    Ok(transcript) => {
                        let text = transcript.text.trim().to_owned();
                        this.voice.text.update(cx, |input, cx| input.set_value(text, window, cx));
                    }
                    Err(error) => this.voice.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Transcribe for a clip; Record, or Stop with a level meter and the time, for dictation.
    pub(super) fn listen_controls(&self, outliner: WeakEntity<Self>, cx: &App) -> AnyElement {
        let form = &self.voice;
        let palette = self.palette;
        let ready = !form.busy && VoiceForm::chosen(&form.language, cx).is_some();
        let Some(id) = form.listening.dialog else { return div().into_any_element() };
        let run = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            outliner
                .update(cx, |this, cx| {
                    let listening = &this.voice.listening;
                    if !listening.current(id) || this.voice.busy {
                        return;
                    }
                    match listening.phase {
                        Phase::Idle if listening.clip.is_some() => this.transcribe_clip(window, cx),
                        Phase::Idle => this.start_recording(window, cx),
                        Phase::Recording => this.stop_recording(window, cx),
                        Phase::Starting | Phase::Stopping => {}
                    }
                })
                .ok();
        };
        match (&form.listening.clip, &form.listening.phase) {
            (Some((name, _)), _) => Button::new("listen-transcribe")
                .label("Transcribe")
                .small()
                .primary()
                .tooltip(name.clone())
                .disabled(!ready)
                .on_click(run)
                .into_any_element(),
            (None, Phase::Starting | Phase::Stopping) => Button::new("listen-transition")
                .label(if form.listening.phase == Phase::Starting { "Starting…" } else { "Stopping…" })
                .small()
                .disabled(true)
                .into_any_element(),
            (None, Phase::Recording) => {
                let capture = form.listening.session.capture.lock().unwrap();
                let Some(capture) = capture.as_ref() else { return div().into_any_element() };
                let seconds = capture.elapsed().as_secs();
                let level = capture.level().clamp(0., 1.);
                h_stack()
                    .gap_2()
                    .items_center()
                    .child(Button::new("listen-stop").label("Stop").small().danger().on_click(run))
                    .child(
                        div()
                            .w(ui(64.))
                            .h(ui(6.))
                            .rounded(ui(3.))
                            .bg(palette.plate)
                            .child(div().h_full().w(relative(level)).rounded(ui(3.)).bg(palette.danger)),
                    )
                    .child(div().text_size(ui(12.)).text_color(palette.muted).child(format!("{}:{:02} / 1:00", seconds / 60, seconds % 60)))
                    .into_any_element()
            }
            (None, Phase::Idle) => {
                Button::new("listen-record").label("Record").small().primary().disabled(!ready).on_click(run).into_any_element()
            }
        }
    }
}

/* === Public Functions === */

/// The languages offered to transcribe, those Whisper knows with `local`.
pub(super) fn recognition_choices(local: bool) -> Vec<Choice> {
    let mut choices = Vec::new();
    if local {
        choices.push(Choice {
            code: "auto".into(),
            name: "Detect Language".into(),
        });
    }
    for &(code, name) in kastalia_voice::RECOGNITION_LANGUAGES {
        if local && !kastalia_voice::whisper::LANGUAGES.contains(&code.split('-').next().unwrap()) {
            continue;
        }
        choices.push(Choice { code: code.into(), name: name.into() });
    }
    choices
}

/* === Private Functions === */

fn with_audio_path<T>(
    path: Option<std::path::PathBuf>, read: impl FnOnce() -> Result<Vec<u8>, String>,
    decode: impl FnOnce(&std::path::Path) -> Result<T, String>,
) -> Result<T, String> {
    use std::io::Write as _;
    if let Some(path) = path {
        return decode(&path);
    }
    let bytes = read()?;
    let prepare = |error| format!("The recording cannot be prepared: {error}");
    let mut file = tempfile::NamedTempFile::new().map_err(prepare)?;
    file.write_all(&bytes).map_err(prepare)?;
    drop(bytes);
    decode(file.path())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::{Outliner, Phase, Recognizer, VoiceForm, recognition_choices, with_audio_path};
    use crate::app::{
        Caret,
        tests::{act, open},
    };
    use crate::voice::models::Models;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{AppContext as _, Context, IntoElement, TestAppContext, Window, div};
    use kastalia_domain::NodeId;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, atomic::Ordering};

    #[derive(Default)]
    struct FakeRecognizer(AtomicUsize);

    impl Recognizer for FakeRecognizer {
        fn provider(&self) -> &kastalia_voice::Provider {
            unreachable!()
        }

        fn recognize(&self, recording: &kastalia_voice::Recording) -> kastalia_voice::Result<kastalia_voice::Transcript> {
            assert_eq!(recording.language, "it-IT");
            let attempt = self.0.fetch_add(1, Ordering::Relaxed);
            Ok(kastalia_voice::Transcript {
                text: if attempt == 1 { "" } else { "heard" }.into(),
                confidence: None,
                language: None,
            })
        }
    }

    fn setup(this: &mut Outliner, window: &mut Window, cx: &mut Context<Outliner>) -> NodeId {
        let page = this.workspace.today().unwrap();
        let block = this.workspace.read(|g| g.node(page).unwrap().children[0]);
        this.edit(block, Caret::End, window, cx);
        this.voice.key = Some(Some("test".into()));
        let mut services = this.voice_services().unwrap();
        services.recognizer = Arc::new(FakeRecognizer::default());
        this.voice.services = Some(services);
        this.settings.speech.listen_language = Some("it-IT".into());
        block
    }

    #[gpui_kit::test]
    fn settings_recovery_blocks_saved_google_key_until_reselection(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                setup(this, window, cx);
                this.settings.speech.recognizer = Some("unselected".into());
                this.open_dictate(window, cx);
                assert!(!window.has_active_dialog(cx));
                assert!(this.recognizer(cx).is_none());
                assert!(this.notice.as_ref().unwrap().contains("Choose a speech provider"));
                this.settings.speech.recognizer = Some("google".into());
                this.voice.key = Some(None);
                this.open_dictate(window, cx);
                assert!(window.has_active_dialog(cx));
                assert!(this.voice.listening.dialog.is_none());
            });
        });
    }

    #[gpui_kit::test]
    fn missing_local_model_never_opens_recording_or_key_dialog(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let dir = tempfile::tempdir().unwrap();
        for attached in [true, false] {
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    setup(this, window, cx);
                    this.notice = None;
                    this.voice.models = cx.new(|_| Models::new(kastalia_voice::Models::new(dir.path())));
                    this.settings.speech.recognizer = Some("whisper-base".into());
                    this.voice.models.update(cx, |models, _| models.mark("base", true));
                    if attached {
                        this.open_speech_to_text(window, cx);
                    } else {
                        this.voice.key = Some(None);
                        this.open_dictate(window, cx);
                    }
                });
            });
            act(window, cx, |window, cx| {
                assert!(!window.has_active_dialog(cx));
                assert_eq!(outliner.read(cx).notice.as_deref(), Some("Download Whisper Base in Settings > Speech and Translation first"));
            });
        }
    }

    #[gpui_kit::test]
    fn dismissal_and_replacement_cancel_only_their_own_session(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                setup(this, window, cx);
                this.open_dictate(window, cx);
                assert!(!this.voice.busy);
                assert!(this.voice.voices.is_empty());
                assert_eq!(VoiceForm::chosen(&this.voice.language, cx).as_deref(), Some("it-IT"));
                this.pick_language("de-DE".into(), window, cx);
                let settings = toml::to_string(&this.settings).unwrap();
                let saved: crate::settings::Settings = toml::from_str(&settings).unwrap();
                assert_eq!(saved.speech.listen_language.as_deref(), Some("de-DE"));
                assert_eq!(saved.speech.language, None);
            })
        });
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                let first = this.voice.listening.session.clone();
                let id = this.voice.listening.dialog.unwrap();
                this.voice.generation += 1;
                assert!(this.voice.listening.current(id));
                window.close_dialog(cx);
                crate::dialog::open(window, cx, "Other", |_, _| div().into_any_element());
                assert!(!first.active());
                assert!(window.has_active_dialog(cx));
                window.close_dialog(cx);
                this.open_dictate(window, cx);
                assert_eq!(VoiceForm::chosen(&this.voice.language, cx).as_deref(), Some("de-DE"));
                this.voice.listening.phase = Phase::Starting;
                let second = this.voice.listening.session.clone();
                this.open_dictate(window, cx);
                assert!(!second.active());
                assert!(!this.voice.listening.current(id));
                let third = this.voice.listening.session.clone();
                assert!(third.active());
                this.open_api_key(window, cx);
                assert!(!third.active());
            })
        });
    }

    #[gpui_kit::test]
    fn quit_cancels_pending_start(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                setup(this, window, cx);
                this.open_dictate(window, cx);
                this.voice.listening.phase = Phase::Starting;
            })
        });
        let session = outliner.read_with(cx, |this, _| this.voice.listening.session.clone());
        assert!(session.active());
        cx.quit();
        assert!(!session.active());
    }

    #[gpui_kit::test]
    fn cancelled_decode_never_reaches_the_provider(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let fake = Arc::new(FakeRecognizer::default());
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                setup(this, window, cx);
                this.voice.services.as_mut().unwrap().recognizer = fake.clone();
                this.open_dictate(window, cx);
                let session = this.voice.listening.session.clone();
                this.listen_to(
                    move || {
                        session.cancel();
                        Ok(kastalia_media::Pcm { pcm: vec![0], sample_rate: 16000 })
                    },
                    window,
                    cx,
                );
            })
        });
        assert_eq!(fake.0.load(Ordering::Relaxed), 0);
    }

    #[gpui_kit::test]
    fn retries_clear_old_text_and_preserve_pending_edits(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                let block = setup(this, window, cx);
                let bytes = include_bytes!("../../../kastalia-media/tests/fixtures/sine.mp3");
                this.workspace.add_files(block, &[("clip.MP3".into(), bytes.to_vec())]).unwrap();
                this.open_speech_to_text(window, cx);
                assert!(this.voice.listening.clip.is_some());
                this.transcribe_clip(window, cx);
            })
        });
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                assert_eq!(this.voice.text.read(cx).value().as_ref(), "heard");
                this.transcribe_clip(window, cx);
                assert!(this.voice.text.read(cx).value().is_empty());
            })
        });
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                assert!(this.voice.error.as_deref().unwrap().starts_with("No speech"));
                assert!(this.voice.text.read(cx).value().is_empty());
                this.transcribe_clip(window, cx);
                this.voice.text.update(cx, |input, cx| input.set_value("mine", window, cx));
            })
        });
        outliner.read_with(cx, |this, cx| {
            assert!(!this.voice.busy);
            assert!(this.voice.error.is_none());
            assert_eq!(this.voice.text.read(cx).value().as_ref(), "mine");
        });
    }

    #[gpui_kit::test]
    fn insertion_checks_the_whole_block_and_editor(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                let block = setup(this, window, cx);
                this.open_dictate(window, cx);
                let original = this.editor.read(cx).value().to_string();
                let fallback = |this: &mut Outliner, text: &str, window: &mut Window, cx: &mut Context<Outliner>| {
                    let before = this.editor.read(cx).value().to_string();
                    this.insert_voice_text(text.into(), "transcript", window, cx);
                    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some(text));
                    assert_eq!(this.editor.read(cx).value().as_ref(), before);
                };
                let other = kastalia_runtime::Workspace::open_in_memory().unwrap();
                this.voice.target.as_mut().unwrap().workspace = other.session();
                fallback(this, "other workspace", window, cx);
                this.open_dictate(window, cx);
                this.reader = true;
                fallback(this, "read only", window, cx);
                this.reader = false;
                this.workspace
                    .apply(kastalia_domain::EditBlock {
                        block,
                        content: format!("{original} external"),
                    })
                    .unwrap();
                fallback(this, "stale", window, cx);
                this.edit(block, Caret::Start, window, cx);
                this.open_dictate(window, cx);
                this.editor.update(cx, |editor, cx| {
                    editor.set_value("local", window, cx);
                    editor.set_selected_range(0..0, cx);
                });
                fallback(this, "edited", window, cx);
                this.open_dictate(window, cx);
                this.insert_voice_text("ok ".into(), "transcript", window, cx);
                assert_eq!(this.editor.read(cx).value().as_ref(), "ok local");
                this.open_dictate(window, cx);
                this.workspace.apply(kastalia_domain::DeleteBlock { block }).unwrap();
                fallback(this, "deleted", window, cx);
            })
        });
    }

    #[test]
    fn local_audio_skips_reads_and_fallback_files_are_scoped() {
        let file = tempfile::NamedTempFile::new().unwrap();
        with_audio_path(
            Some(file.path().to_owned()),
            || panic!("unexpected read"),
            |path| {
                assert_eq!(path, file.path());
                Ok(())
            },
        )
        .unwrap();
        let mut paths = Vec::new();
        let result = with_audio_path(
            None,
            || Ok(vec![1]),
            |first| {
                paths.push(first.to_owned());
                with_audio_path(
                    None,
                    || Ok(vec![2]),
                    |second| {
                        paths.push(second.to_owned());
                        assert_ne!(first, second);
                        assert_eq!(std::fs::read(first).unwrap(), [1]);
                        assert_eq!(std::fs::read(second).unwrap(), [2]);
                        Err::<(), _>("bad audio".to_owned())
                    },
                )
            },
        );
        assert!(result.is_err());
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().all(|path| !path.exists()));
    }

    #[test]
    fn recognition_languages_follow_the_provider() {
        let local = recognition_choices(true);
        assert_eq!(local[0].code, "auto");
        assert!(local.iter().any(|row| row.code == "it-IT"));
        let google = recognition_choices(false);
        assert!(!google.iter().any(|row| row.code == "auto"));
        for code in ["rw-RW", "st-ZA", "ss-Latn-ZA", "ts-ZA", "tn-Latn-ZA", "ve-ZA", "xh-ZA"] {
            assert!(google.iter().any(|row| row.code == code));
            assert!(!local.iter().any(|row| row.code == code));
        }
    }
}

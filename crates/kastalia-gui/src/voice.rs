/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Text to Speech and Translate: their dialogs and their settings page. A spoken clip is added as an
// audio file block under the block being edited, named after its clip key, so the same words in the
// same voice are found again instead of being synthesized twice. A translation is inserted at the
// caret, or in place of the selection. Google Cloud uses the person's key from the system keychain.
// On-device translation and transcription need only the downloaded models.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::rc::{Rc, Weak};
use std::sync::Arc;
#[cfg(feature = "media")]
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
#[cfg(feature = "media")]
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::setting::{SettingGroup, SettingPage};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, label, v_stack};
use crate::dialog::{Confirm, Form};
use crate::settings::LanguagePair;
use crate::settings_dialog::{Pick, Row, dropdown, page};
use crate::snippet::BlockSpeech;
use crate::theme::ui;
use kastalia_domain::{Graph, NodeId};
use kastalia_runtime::workspace::{FileBatch, WorkspaceSession};
#[cfg(any(feature = "whisper", feature = "translate-local"))]
use kastalia_voice::LocalModel;
#[cfg(feature = "translate-local")]
use kastalia_voice::TRANSLATION_PAIRS;
use kastalia_voice::{
    Clip, Error, GoogleRecognize, GoogleSpeech, GoogleTranslate, Language, Passage, Recognizer, Speaker, Speech, Synthesizer, Translations,
    Translator, Voice, clip_key,
};

/* === Constants === */

/// Where the Google Cloud API key is kept in the keychain.
const KEY: &str = "google-cloud-api-key";

/// The default provider for recognition and translation.
const GOOGLE: &str = "google";

#[cfg(feature = "translate-local")]
const LOCAL: &str = "local";

#[cfg(feature = "translate-local")]
const TRANSLATION_LANGUAGES: [(&str, &str); 6] =
    [("de", "German"), ("ru", "Russian"), ("zh", "Chinese"), ("it", "Italian"), ("fr", "French"), ("es", "Spanish")];

/// The most cards Fill Missing Audio speaks in one go.
const FILL_LIMIT: usize = 200;

/// The speaking rates offered.
const RATES: [f32; 5] = [0.5, 0.75, 1., 1.25, 1.5];

/// How long typing pauses before the text is translated.
const PAUSE: Duration = Duration::from_millis(450);

/// How many translations stay in memory.
const REMEMBERED: usize = 256;

/// The language translations go to before one was chosen in this graph.
const DEFAULT_TARGET: &str = "en";

/// The width of a language or voice menu.
const SELECT_WIDTH: f32 = 220.;

/// The longest dictation, the most Google transcribes in one request.
#[cfg(feature = "media")]
const MAX_DICTATION: Duration = Duration::from_secs(60);

/* === Macros === */

gpui_kit::actions!(kastalia, [TextToSpeech, Translate, FillMissingAudio, SpeechToText, Dictate]);

/* === Type Aliases === */

type Choices = SelectState<SearchableVec<Choice>>;

/* === Structs === */

/// Clips staged on a worker, still subject to a final check against the open graph.
struct AudioFill {
    batch: FileBatch,
    targets: HashMap<NodeId, (String, bool)>,
    report: FillReport,
}

#[derive(Default)]
struct FillReport {
    added: usize,
    reused: usize,
    different: usize,
    changed: usize,
    skipped: usize,
    problem: Option<String>,
    stopped: Option<String>,
    attachment: Option<String>,
    unsaved: bool,
}

/// One row of a language or voice menu: its code, and what the menu shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    code: String,
    name: SharedString,
}

/// The clients for one API key, made again when the key changes.
#[derive(Clone)]
struct Services {
    key: String,
    synthesizer: Arc<dyn Synthesizer>,
    speaker: Arc<Speaker>,
    translator: Arc<Translations>,
    #[cfg_attr(not(feature = "media"), allow(dead_code))]
    recognizer: Arc<dyn Recognizer>,
}

/// Only the Translate dialog body holds a strong reference.
struct TranslationSession {
    google: bool,
}

struct VoiceTarget {
    workspace: WorkspaceSession,
    block: NodeId,
    content: String,
    editor: String,
    range: Range<usize>,
}

/// A model download in progress.
#[cfg(any(feature = "whisper", feature = "translate-local"))]
struct Download {
    model: &'static LocalModel,
    blocked: Option<&'static str>,
    done: Arc<std::sync::atomic::AtomicU64>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
}

/// What Speech to Text and Dictate listen to.
#[cfg(feature = "media")]
#[derive(Default)]
struct Listening {
    /// The attached clip, by its name and blob hash; `None` to dictate.
    clip: Option<(String, String)>,

    // Bind audio to the provider validated when this dialog opened.
    recognizer: Option<Arc<dyn Recognizer>>,
    dialog: Option<DialogId>,
    session: Arc<ListenSession>,
    phase: Phase,
}

#[cfg(feature = "media")]
#[derive(Default)]
struct ListenSession {
    cancelled: AtomicBool,
    // Only transfer the handle under this lock. Device startup and joins happen outside it.
    capture: Mutex<Option<kastalia_media::Capture>>,
}

/// Owned only by the dialog builder, never by a rendered button or a background job.
#[cfg(feature = "media")]
struct Dismiss(Arc<ListenSession>);

#[cfg(feature = "media")]
impl Drop for Dismiss {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[cfg(feature = "media")]
impl Listening {
    fn current(&self, id: DialogId) -> bool {
        self.dialog == Some(id) && self.session.active()
    }
}

#[cfg(feature = "media")]
impl ListenSession {
    fn active(&self) -> bool {
        !self.cancelled.load(Ordering::Acquire)
    }

    fn cancel(&self) {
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

#[cfg(feature = "media")]
#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Starting,
    Recording,
    Stopping,
}

/// What both dialogs hold while one is open.
pub struct VoiceForm {
    mode: Mode,
    text: Entity<InputState>,
    api_key: Entity<InputState>,
    from: Entity<Choices>,
    to: Entity<Choices>,
    language: Entity<Choices>,
    voice: Entity<Choices>,
    services: Option<Services>,
    #[cfg(feature = "translate-local")]
    local_translator: Option<Arc<Translations>>,

    /// The provider's voices and languages, loaded once per key.
    voices: Vec<Voice>,
    languages: Vec<Language>,

    /// The translation of the text, and the language it was detected in.
    result: Option<String>,
    detected: Option<String>,
    error: Option<String>,
    busy: bool,

    /// The graph and editor can change independently while the dialog is open.
    target: Option<VoiceTarget>,

    translation: Weak<TranslationSession>,
    translated: Option<Passage>,
    // A previous launch may have failed to persist a switch away from Google.
    google_confirmed: bool,

    /// The saved API key, read from the keychain once: `None` until then.
    key: Option<Option<String>>,

    /// Counts requests, so only the answer to the latest one is shown.
    generation: u64,

    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    models: kastalia_voice::Models,
    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    installed: HashMap<&'static str, bool>,
    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    scan: u64,
    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    removing: Option<&'static str>,
    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    download: Option<Download>,
    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    model_errors: HashMap<&'static str, String>,

    #[cfg(feature = "media")]
    listening: Listening,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Speak,
    Translate,
    #[cfg_attr(not(feature = "media"), allow(dead_code))]
    Listen,
}

/* === Traits === */

/* === Implementations === */

impl AudioFill {
    fn prepare(
        batch: FileBatch, blocks: Vec<(NodeId, String)>, spoken: Vec<Result<BlockSpeech, String>>,
        mut speak: impl FnMut(String) -> Result<Clip, Error>,
    ) -> Self {
        let mut fill = Self {
            batch,
            targets: HashMap::new(),
            report: FillReport::default(),
        };
        let report = &mut fill.report;
        let mut made = 0;
        report.different = spoken.iter().filter(|words| matches!(words, Ok(BlockSpeech::Different))).count();
        for ((block, content), words) in blocks.into_iter().zip(spoken) {
            let text = match words {
                Ok(BlockSpeech::Silent | BlockSpeech::Different) => continue,
                Ok(BlockSpeech::Words(text)) => text,
                Err(error) => {
                    report.skipped += 1;
                    report.problem.get_or_insert(error);
                    continue;
                }
            };
            if made == FILL_LIMIT {
                break;
            }
            let clip = match speak(text) {
                Ok(clip) => clip,
                Err(error) => {
                    let message = explain(&error, Mode::Speak);
                    if matches!(
                        error,
                        Error::InvalidKey(_) | Error::ApiNotEnabled(_) | Error::PermissionDenied(_) | Error::Network(_) | Error::Quota(_)
                    ) {
                        report.stopped = Some(message);
                        break;
                    }
                    report.skipped += 1;
                    report.problem.get_or_insert(message);
                    continue;
                }
            };
            made += 1;
            let name = clip.key.file_name(clip.audio.format);
            match fill.batch.stage(block, &name, &clip.audio.bytes) {
                Ok(()) => {
                    fill.targets.insert(block, (content, clip.cached));
                }
                Err(error) => {
                    report.attachment.get_or_insert_with(|| error.to_string());
                }
            }
        }
        fill
    }

    fn attach(mut self, workspace: &mut kastalia_runtime::Workspace, current: bool, editing: Option<&(NodeId, String)>) -> FillReport {
        let mut report = self.report;
        let (mut added, mut reused) = (0, 0);
        workspace.read(|graph| {
            self.batch.retain(|block| {
                let (original, cached) = &self.targets[&block];
                let unchanged = current
                    && editing.is_none_or(|(id, text)| *id != block || text == original)
                    && graph.node(block).is_some_and(|node| node.content == *original && !has_clip(graph, node));
                if unchanged {
                    added += 1;
                    reused += usize::from(*cached);
                } else {
                    report.changed += 1;
                }
                unchanged
            })
        });
        let revision = workspace.revision();
        let result = self.batch.commit(workspace);
        // A failed SQLite write can leave the entire edit applied in memory.
        if result.is_ok() || workspace.revision() != revision {
            (report.added, report.reused) = (added, reused);
        }
        if let Err(error) = result {
            report.unsaved = !workspace.is_saved();
            report.attachment.get_or_insert_with(|| error.to_string());
        }
        report
    }
}

impl FillReport {
    fn message(&self, speaking: &str) -> String {
        let mut parts = Vec::new();
        if self.added > 0 || self.attachment.is_some() {
            let plural = if self.added == 1 { "" } else { "s" };
            let reused = if self.reused > 0 { format!(", {} already made", self.reused) } else { String::new() };
            parts.push(format!("Added audio in {speaking} to {} card{plural}{reused}.", self.added));
        }
        if let Some(error) = &self.attachment {
            if self.unsaved {
                parts.push(format!("Not saved: {error}. Recent edits are kept in memory until the next save."));
            } else {
                parts.push(format!("Could not attach audio: {error}"));
            }
        }
        if let Some(error) = &self.stopped {
            parts.push(format!("Stopped. {error}"));
        }
        if self.different > 0 {
            let blocks = if self.different == 1 { "1 block has".to_owned() } else { format!("{} blocks have", self.different) };
            parts.push(format!("{blocks} cards that speak different words; give each its own block."));
        }
        if self.changed > 0 {
            parts.push(format!("Skipped {} because the block, audio or Typst project changed.", self.changed));
        }
        if let Some(error) = &self.problem {
            parts.push(format!("Skipped {}. {error}", self.skipped));
        }
        if parts.is_empty() { "No cards on this page need audio.".to_owned() } else { parts.join(" ") }
    }
}

impl SearchableListItem for Choice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.name.clone()
    }

    fn value(&self) -> &String {
        &self.code
    }
}

impl VoiceForm {
    pub(crate) fn settings_save_failed(&mut self) {
        self.google_confirmed = false;
        if self.translation.upgrade().is_some_and(|session| session.google) {
            self.generation += 1;
            self.busy = false;
            self.clear_translation();
        }
    }

    fn clear_translation(&mut self) {
        self.result = None;
        self.detected = None;
        self.translated = None;
    }

    pub fn new(window: &mut Window, cx: &mut Context<Outliner>) -> (Self, Vec<Subscription>) {
        let text = cx.new(|cx| InputState::new(window, cx).placeholder("A word or a sentence"));
        let api_key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Google Cloud API key"));
        let from = cx.new(|cx| SelectState::new(SearchableVec::new(Vec::<Choice>::new()), None, window, cx).searchable(true));
        let to = cx.new(|cx| SelectState::new(SearchableVec::new(Vec::<Choice>::new()), None, window, cx).searchable(true));
        let language = cx.new(|cx| SelectState::new(SearchableVec::new(Vec::<Choice>::new()), None, window, cx).searchable(true));
        let voice = cx.new(|cx| SelectState::new(SearchableVec::new(Vec::<Choice>::new()), None, window, cx).searchable(true));
        #[cfg(feature = "media")]
        cx.on_app_quit(|this, _| {
            this.voice.listening.session.cancel();
            async {}
        })
        .detach();
        #[cfg(feature = "media")]
        cx.on_release(|this, _| this.voice.listening.session.cancel()).detach();
        let subscriptions = vec![
            cx.subscribe_in(&text, window, Outliner::on_voice_text),
            cx.subscribe_in(&from, window, |this, _, event: &SelectEvent<SearchableVec<Choice>>, window, cx| {
                let SelectEvent::Confirm(code) = event;
                this.pick_from(code.clone().filter(|code| !code.is_empty()), window, cx);
            }),
            cx.subscribe_in(&to, window, |this, _, event: &SelectEvent<SearchableVec<Choice>>, window, cx| {
                let SelectEvent::Confirm(Some(code)) = event else { return };
                this.pick_to(code.clone(), window, cx);
            }),
            cx.subscribe_in(&language, window, |this, _, event: &SelectEvent<SearchableVec<Choice>>, window, cx| {
                let SelectEvent::Confirm(Some(code)) = event else { return };
                this.pick_language(code.clone(), window, cx);
            }),
            cx.subscribe_in(&voice, window, |_, _, _: &SelectEvent<SearchableVec<Choice>>, _, cx| cx.notify()),
        ];
        let form = Self {
            mode: Mode::Speak,
            text,
            api_key,
            from,
            to,
            language,
            voice,
            services: None,
            #[cfg(feature = "translate-local")]
            local_translator: None,
            voices: Vec::new(),
            languages: Vec::new(),
            result: None,
            detected: None,
            error: None,
            busy: false,
            target: None,
            translation: Weak::new(),
            translated: None,
            google_confirmed: false,
            key: None,
            generation: 0,
            #[cfg(any(feature = "whisper", feature = "translate-local"))]
            models: kastalia_voice::Models::new(crate::settings::cache_dir().join("models")),
            #[cfg(any(feature = "whisper", feature = "translate-local"))]
            installed: HashMap::new(),
            #[cfg(any(feature = "whisper", feature = "translate-local"))]
            scan: 0,
            #[cfg(any(feature = "whisper", feature = "translate-local"))]
            removing: None,
            #[cfg(any(feature = "whisper", feature = "translate-local"))]
            download: None,
            #[cfg(any(feature = "whisper", feature = "translate-local"))]
            model_errors: HashMap::new(),
            #[cfg(feature = "media")]
            listening: Listening::default(),
        };
        (form, subscriptions)
    }

    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    fn missing_models(&self, group: &[&'static LocalModel]) -> Option<Vec<&'static LocalModel>> {
        let mut missing = Vec::new();
        for &model in group {
            if !*self.installed.get(model.id)? {
                missing.push(model);
            }
        }
        Some(missing)
    }

    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    fn model_message(&self, id: &str) -> Option<String> {
        if self.download.as_ref().is_some_and(|active| active.blocked == Some(id)) {
            Some("Wait for the download to finish or cancel it first.".to_owned())
        } else {
            self.model_errors.get(id).cloned()
        }
    }

    #[cfg(feature = "translate-local")]
    fn can_translate(&self, from: &str, to: &str) -> bool {
        let direct =
            |a, b| TRANSLATION_PAIRS.iter().any(|pair| pair.from == a && pair.to == b && self.installed.get(pair.model.id) == Some(&true));
        from != to && (direct(from, to) || (direct(from, "en") && direct("en", to)))
    }

    #[cfg(feature = "translate-local")]
    fn local_choices(&self, from: Option<&str>) -> Vec<Choice> {
        std::iter::once(("en", "English"))
            .chain(TRANSLATION_LANGUAGES)
            .filter(|&(code, _)| match from {
                Some(from) => self.can_translate(from, code),
                None => TRANSLATION_PAIRS.iter().any(|pair| pair.from == code && self.installed.get(pair.model.id) == Some(&true)),
            })
            .map(|(code, name)| Choice { code: code.into(), name: name.into() })
            .collect()
    }

    /// The code chosen in a menu.
    fn chosen(select: &Entity<Choices>, cx: &App) -> Option<String> {
        select.read(cx).selected_value().cloned()
    }
}

impl Outliner {
    /* --- Opening --- */

    /// Opens Text to Speech for the selection, or for the block's text when nothing is selected.
    pub(crate) fn open_text_to_speech(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_voice(Mode::Speak, window, cx) {
            return;
        }
        let (text, target) = self.voice_target(true, cx);
        self.prepare_voice(Mode::Speak, text, target, window, cx);
        let (body, confirm, run) = (cx.entity().downgrade(), cx.entity().downgrade(), cx.entity().downgrade());
        Form::new("Text to Speech", move |window, cx| {
            run.update(cx, |this, cx| this.speak(window, cx)).ok();
        })
        .body(move |_, cx| body.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_voice(this.downgrade(), cx)))
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let this = this.read(cx);
            let form = &this.voice;
            let ready = !form.busy
                && form.target.is_some()
                && !this.read_only()
                && !form.text.read(cx).value().trim().is_empty()
                && VoiceForm::chosen(&form.voice, cx).is_some();
            Some(Confirm::primary("Add Audio").enabled(ready))
        })
        .keep_open()
        .open(window, cx);
        self.voice.text.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Opens Translate for the selection, or empty, to insert at the caret.
    pub(crate) fn open_translate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Recheck on demand even if Settings was never opened.
        #[cfg(feature = "translate-local")]
        if self.settings.speech.translator.as_deref() == Some(LOCAL) {
            let check = self.scan_models(cx);
            let workspace = self.workspace.session();
            let editing = self.editing;
            self.voice.generation += 1;
            let generation = self.voice.generation;
            cx.spawn_in(window, async move |this, cx| {
                if !check.await {
                    return;
                }
                this.update_in(cx, |this, window, cx| {
                    if generation == this.voice.generation
                        && this.settings.speech.translator.as_deref() == Some(LOCAL)
                        && workspace.belongs_to(&this.workspace)
                        && editing == this.editing
                        && !window.has_active_dialog(cx)
                    {
                        this.begin_translate(window, cx);
                    }
                })
                .ok();
            })
            .detach();
            return;
        }
        self.begin_translate(window, cx);
    }

    fn begin_translate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_voice(Mode::Translate, window, cx) {
            return;
        }
        let (text, target) = self.voice_target(false, cx);
        let session = Rc::new(TranslationSession { google: self.google_translation() });
        self.voice.translation = Rc::downgrade(&session);
        self.prepare_voice(Mode::Translate, text, target, window, cx);
        let (body, confirm, run) = (cx.entity().downgrade(), cx.entity().downgrade(), cx.entity().downgrade());
        let action = self.voice.translation.clone();
        Form::new("Translate", move |window, cx| {
            run.update(cx, |this, cx| {
                if !this.current_translation(&action) {
                    return;
                }
                if this.needs_google_confirmation() {
                    this.voice.google_confirmed = true;
                    this.prepare_google_menus(window, cx);
                    this.translate_now(cx);
                    cx.notify();
                } else if this.can_insert_translation(cx) {
                    window.close_dialog(cx);
                    this.insert_translation(window, cx);
                }
            })
            .ok();
        })
        .body(move |_, cx| {
            let _guard = &session;
            body.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_voice(this.downgrade(), cx))
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let this = this.read(cx);
            if this.needs_google_confirmation() {
                return Some(Confirm::primary("Use Google"));
            }
            Some(Confirm::primary("Insert").enabled(this.can_insert_translation(cx)))
        })
        .keep_open()
        .open_scoped(window, cx);
        self.voice.text.update(cx, |input, cx| input.focus(window, cx));
        self.translate_now(cx);
    }

    fn current_translation(&self, session: &Weak<TranslationSession>) -> bool {
        self.voice.mode == Mode::Translate
            && self.voice.translation.ptr_eq(session)
            && session.upgrade().is_some_and(|s| s.google == self.google_translation())
    }

    fn needs_google_confirmation(&self) -> bool {
        self.google_translation() && !self.voice.google_confirmed
    }

    fn can_insert_translation(&self, cx: &App) -> bool {
        !self.voice.busy
            && self.voice.target.is_some()
            && self.voice.translated.as_ref() == Some(&self.passage(cx))
            && self.voice.result.as_ref().is_some_and(|text| !text.is_empty())
    }

    /// Only an explicitly supported Google selection can ask for a key.
    fn refuse_voice(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.read_only() {
            self.inform(match mode {
                Mode::Speak => "You can only read this graph, so you cannot add audio to it.",
                Mode::Translate => "You can only read this graph, so you cannot insert a translation.",
                Mode::Listen => "You can only read this graph, so you cannot insert a transcript.",
            });
            cx.notify();
            return true;
        }
        if self.editing.is_none() {
            self.inform("Click into a block first, then run the command again.");
            cx.notify();
            return true;
        }
        if mode == Mode::Listen && self.settings.speech.recognizer.as_deref().unwrap_or(GOOGLE) != GOOGLE {
            #[cfg(feature = "whisper")]
            if self.selected_model().is_some() {
                return false;
            }
            self.inform("Choose a speech provider in Settings > Speech and Translation first.");
            cx.notify();
            return true;
        }
        if mode == Mode::Translate && !self.google_translation() {
            #[cfg(feature = "translate-local")]
            if self.settings.speech.translator.as_deref() == Some(LOCAL) {
                if !self.voice.local_choices(None).is_empty() {
                    return false;
                }
                self.inform("Download a translation model in Settings > Speech and Translation first");
                cx.notify();
                return true;
            }
            self.inform("Choose a translation provider in Settings > Speech and Translation first.");
            cx.notify();
            return true;
        }
        if self.voice_services().is_none() {
            self.open_api_key(window, cx);
            return true;
        }
        false
    }

    fn google_translation(&self) -> bool {
        self.settings.speech.translator.as_deref().unwrap_or(GOOGLE) == GOOGLE
    }

    fn translator(&mut self) -> Option<Arc<Translations>> {
        if self.google_translation() {
            return self.voice_services().map(|services| services.translator);
        }
        #[cfg(feature = "translate-local")]
        if self.settings.speech.translator.as_deref() == Some(LOCAL) {
            let models = &self.voice.models;
            return Some(
                self.voice
                    .local_translator
                    .get_or_insert_with(|| cached_translator(Arc::new(kastalia_voice::LocalTranslator::new(models))))
                    .clone(),
            );
        }
        None
    }

    #[cfg(feature = "whisper")]
    fn selected_model(&self) -> Option<&'static kastalia_voice::LocalModel> {
        let id = self.settings.speech.recognizer.as_deref()?.strip_prefix("whisper-")?;
        kastalia_voice::LOCAL_MODELS.iter().find(|model| model.id == id)
    }

    #[cfg(feature = "media")]
    fn recognizer(&mut self) -> Option<Arc<dyn Recognizer>> {
        if self.settings.speech.recognizer.as_deref().unwrap_or(GOOGLE) == GOOGLE {
            return self.voice_services().map(|services| services.recognizer);
        }
        #[cfg(feature = "whisper")]
        if let Some(model) = self.selected_model() {
            return Some(Arc::new(kastalia_voice::WhisperRecognizer::new(&self.voice.models, model.id).ok()?));
        }
        None
    }

    /// The text a dialog starts with, and where its result goes: the selection, or for speech the
    /// whole block when nothing is selected.
    fn voice_target(&self, speak: bool, cx: &App) -> (String, Option<VoiceTarget>) {
        let Some(block) = self.editing else { return (String::new(), None) };
        let editor = self.editor.read(cx);
        let value = editor.value().to_string();
        let range = editor.selected_range();
        let text = if speak && range.is_empty() { plain(&value) } else { plain(value.get(range.clone()).unwrap_or_default()) };
        let target = self.workspace.read(|graph| {
            let node = graph.node(block)?;
            Some(VoiceTarget {
                workspace: self.workspace.session(),
                block,
                content: node.content.clone(),
                editor: value,
                range,
            })
        });
        (text, target)
    }

    /// Fills the dialog for `mode`, and loads the provider's languages and voices the first time.
    fn prepare_voice(&mut self, mode: Mode, text: String, target: Option<VoiceTarget>, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "media")]
        self.close_listen(window, cx);
        let form = &mut self.voice;
        form.mode = mode;
        form.target = target;
        (form.result, form.detected, form.error, form.busy) = (None, None, None, false);
        form.translated = None;
        if mode != Mode::Translate {
            form.translation = Weak::new();
        }
        form.generation += 1;
        form.text.update(cx, |input, cx| input.set_value(text, window, cx));
        if mode == Mode::Listen {
            let local = self.settings.speech.recognizer.as_deref().unwrap_or(GOOGLE) != GOOGLE;
            let choices = recognition_choices(local);
            let language = self
                .settings
                .speech
                .listen_language
                .as_deref()
                .filter(|&code| choices.iter().any(|row| row.code == code))
                .unwrap_or(if local { "auto" } else { "en-US" });
            fill(&form.language, choices, Some(language.to_owned()), window, cx);
            return;
        }
        if mode == Mode::Translate && !self.google_translation() {
            #[cfg(feature = "translate-local")]
            self.fill_local_menus(self.settings.translate.get(&self.graph_name), window, cx);
            return;
        }
        if mode != Mode::Translate || !self.needs_google_confirmation() {
            self.prepare_google_menus(window, cx);
        }
    }

    fn prepare_google_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fill_voice_menus(window, cx);
        if self.voice.voices.is_empty() || self.voice.languages.is_empty() {
            self.load_voice_lists(window, cx);
        }
    }

    /* --- Lists --- */

    /// Asks the provider for its voices and languages, then fills the menus.
    fn load_voice_lists(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(services) = self.voice_services() else { return };
        let mode = self.voice.mode;
        let session = self.voice.translation.clone();
        self.voice.busy = true;
        let key = services.key.clone();
        let lists = cx.background_spawn(async move {
            match mode {
                Mode::Listen => unreachable!("recognition languages are local"),
                Mode::Speak => (Some(services.synthesizer.voices(None)), services.translator.languages("en").ok().map(Ok)),
                Mode::Translate => (services.synthesizer.voices(None).ok().map(Ok), Some(services.translator.languages("en"))),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (voices, languages) = lists.await;
            this.update_in(cx, |this, window, cx| {
                // A List for an Older Key Is Dropped; the Dialog Asks Again.
                if this.voice.mode != mode
                    || (mode == Mode::Translate && (!this.current_translation(&session) || this.needs_google_confirmation()))
                    || this.voice.services.as_ref().is_none_or(|services| services.key != key)
                {
                    return;
                }
                this.voice.busy = false;
                match voices {
                    Some(Ok(voices)) => this.voice.voices = voices,
                    Some(Err(error)) if this.voice.mode != Mode::Translate => this.voice.error = Some(explain(&error, Mode::Speak)),
                    _ => {}
                }
                match languages {
                    Some(Ok(languages)) => this.voice.languages = languages,
                    Some(Err(error)) if this.voice.mode == Mode::Translate => this.voice.error = Some(explain(&error, Mode::Translate)),
                    _ => {}
                }
                this.fill_voice_menus(window, cx);
                this.translate_now(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Keep the graph preference untouched until a language is explicitly picked.
    #[cfg(feature = "translate-local")]
    fn fill_local_menus(&self, preferred: Option<&LanguagePair>, window: &mut Window, cx: &mut App) {
        let sources = self.voice.local_choices(None);
        let preferred = preferred.filter(|pair| pair.from.as_deref().is_some_and(|from| self.voice.can_translate(from, &pair.to)));
        let from = preferred.and_then(|pair| pair.from.clone()).or_else(|| sources.first().map(|choice| choice.code.clone()));
        fill(&self.voice.from, sources, from.clone(), window, cx);
        if let Some(from) = from {
            self.fill_local_targets(&from, preferred.map(|pair| pair.to.as_str()), window, cx);
        }
    }

    #[cfg(feature = "translate-local")]
    fn fill_local_targets(&self, from: &str, preferred: Option<&str>, window: &mut Window, cx: &mut App) {
        let targets = self.voice.local_choices(Some(from));
        let to = targets.iter().find(|choice| Some(choice.code.as_str()) == preferred).or_else(|| targets.first());
        let chosen = to.map(|choice| choice.code.clone());
        fill(&self.voice.to, targets, chosen, window, cx);
    }

    /// Puts the lists into the menus and selects what was chosen last.
    fn fill_voice_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let languages = &self.voice.languages;
        let mut targets: Vec<Choice> = languages
            .iter()
            .map(|language| Choice {
                code: language.code.clone(),
                name: language.name.clone().into(),
            })
            .collect();
        targets.sort_by(|a, b| a.name.cmp(&b.name));
        let mut sources = vec![Choice {
            code: String::new(),
            name: "Detect Language".into(),
        }];
        sources.extend(targets.iter().cloned());
        let mut codes: Vec<String> = self.voice.voices.iter().map(|voice| voice.language.clone()).collect();
        codes.sort();
        codes.dedup();
        let mut spoken: Vec<Choice> = codes
            .into_iter()
            .map(|code| Choice {
                name: language_name(&code, languages).into(),
                code,
            })
            .collect();
        spoken.sort_by(|a, b| a.name.cmp(&b.name));
        let pair = self.settings.translate.get(&self.graph_name).cloned().unwrap_or_else(|| LanguagePair {
            from: None,
            to: DEFAULT_TARGET.to_owned(),
        });
        let remembered = self.settings.speech.language.clone().filter(|code| spoken.iter().any(|choice| choice.code == *code));
        let language = remembered.or_else(|| spoken.first().map(|choice| choice.code.clone()));
        fill(&self.voice.from, sources, Some(pair.from.unwrap_or_default()), window, cx);
        fill(&self.voice.to, targets, Some(pair.to), window, cx);
        fill(&self.voice.language, spoken, language.clone(), window, cx);
        self.fill_voices(language.as_deref(), window, cx);
    }

    /// Lists the voices of `language`, the one chosen for it last selected.
    fn fill_voices(&mut self, language: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let mut voices: Vec<Choice> = self
            .voice
            .voices
            .iter()
            .filter(|voice| Some(voice.language.as_str()) == language)
            .map(|voice| Choice {
                code: voice.id.clone(),
                name: voice_name(voice).into(),
            })
            .collect();
        voices.sort_by(|a, b| a.name.cmp(&b.name));
        let remembered = language.and_then(|language| self.settings.speech.voices.get(language)).cloned();
        let chosen =
            remembered.filter(|id| voices.iter().any(|voice| voice.code == *id)).or_else(|| voices.first().map(|voice| voice.code.clone()));
        fill(&self.voice.voice, voices, chosen, window, cx);
    }

    /* --- Choices --- */

    /// The languages to translate between: as chosen, or as remembered while the menus load.
    fn pair(&self, cx: &App) -> LanguagePair {
        let remembered = self.settings.translate.get(&self.graph_name).cloned();
        let remembered = remembered.unwrap_or_else(|| LanguagePair {
            from: None,
            to: DEFAULT_TARGET.to_owned(),
        });
        let from = match VoiceForm::chosen(&self.voice.from, cx) {
            Some(code) => Some(code).filter(|code| !code.is_empty()),
            None => remembered.from,
        };
        LanguagePair {
            from,
            to: VoiceForm::chosen(&self.voice.to, cx).unwrap_or(remembered.to),
        }
    }

    fn pick_from(&mut self, code: Option<String>, _window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "translate-local")]
        if !self.google_translation() {
            let Some(from) = code.as_deref() else { return };
            self.fill_local_targets(from, Some(&self.pair(cx).to), _window, cx);
        }
        let to = self.pair(cx).to;
        self.remember_pair(LanguagePair { from: code, to });
        self.translate_now(cx);
    }

    fn pick_to(&mut self, code: String, _window: &mut Window, cx: &mut Context<Self>) {
        let from = self.pair(cx).from;
        self.remember_pair(LanguagePair { from, to: code });
        self.translate_now(cx);
    }

    fn pick_language(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.voice.mode == Mode::Listen {
            self.settings.speech.listen_language = Some(code);
            self.save_settings();
        } else {
            self.fill_voices(Some(&code), window, cx);
        }
        cx.notify();
    }

    /// Remembers the languages for this graph, on this device.
    fn remember_pair(&mut self, pair: LanguagePair) {
        self.settings.translate.insert(self.graph_name.clone(), pair);
        self.save_settings();
    }

    fn swapped_pair(&self, cx: &App) -> Option<LanguagePair> {
        let from = VoiceForm::chosen(&self.voice.from, cx).filter(|code| !code.is_empty()).or_else(|| self.voice.detected.clone())?;
        let to = self.pair(cx).to;
        #[cfg(feature = "translate-local")]
        if !self.google_translation() && !self.voice.can_translate(&to, &from) {
            return None;
        }
        Some(LanguagePair { from: Some(to), to: from })
    }

    /// Swaps the languages, and puts the translation in place of the text.
    fn swap_languages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pair) = self.swapped_pair(cx) else { return };
        let current = self.passage(cx);
        if self.google_translation() {
            self.voice.from.update(cx, |select, cx| select.set_selected_value(pair.from.as_ref().unwrap(), window, cx));
            self.voice.to.update(cx, |select, cx| select.set_selected_value(&pair.to, window, cx));
        } else {
            #[cfg(feature = "translate-local")]
            self.fill_local_menus(Some(&pair), window, cx);
        }
        self.remember_pair(pair);
        if let Some(result) = self.voice.result.take().filter(|_| self.voice.translated.as_ref() == Some(&current)) {
            self.voice.text.update(cx, |input, cx| input.set_value(result, window, cx));
        }
        self.voice.detected = None;
        self.translate_now(cx);
    }

    /* --- Translating --- */

    pub(crate) fn on_voice_text(&mut self, _: &Entity<InputState>, event: &InputEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(event, InputEvent::Change) {
            return;
        }
        if self.voice.mode == Mode::Listen {
            return cx.notify();
        }
        let session = self.voice.translation.clone();
        if !self.current_translation(&session) || self.needs_google_confirmation() {
            return;
        }
        self.voice.clear_translation();
        self.voice.generation += 1;
        let generation = self.voice.generation;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update(cx, |this, cx| {
                if this.voice.generation == generation && this.current_translation(&session) {
                    this.translate_now(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn passage(&self, cx: &App) -> Passage {
        let LanguagePair { from, to } = self.pair(cx);
        Passage {
            text: self.voice.text.read(cx).value().trim().to_owned(),
            from,
            to,
        }
    }

    /// Only the live, confirmed dialog may submit its text.
    fn translate_now(&mut self, cx: &mut Context<Self>) {
        let session = self.voice.translation.clone();
        if !self.current_translation(&session) || self.needs_google_confirmation() {
            return;
        }
        self.voice.generation += 1;
        let generation = self.voice.generation;
        self.voice.clear_translation();
        let passage = self.passage(cx);
        if passage.text.is_empty() {
            self.voice.error = None;
            self.voice.busy = false;
            return cx.notify();
        }
        let Some(translator) = self.translator() else { return };
        self.voice.busy = true;
        cx.notify();
        let translating = cx.background_spawn(async move {
            let result = translator.translate(&passage);
            (passage, result)
        });
        cx.spawn(async move |this, cx| {
            let (passage, translated) = translating.await;
            this.update(cx, |this, cx| {
                if this.voice.generation != generation || !this.current_translation(&session) {
                    return;
                }
                this.voice.busy = false;
                match translated {
                    Ok(translation) => {
                        (this.voice.result, this.voice.detected, this.voice.error) = (Some(translation.text), translation.detected, None);
                        this.voice.translated = Some(passage);
                    }
                    Err(error) => (this.voice.result, this.voice.error) = (None, Some(explain(&error, Mode::Translate))),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Writes the translation where the dialog was opened from.
    fn insert_translation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.voice.result.clone() {
            self.insert_voice_text(text, "translation", window, cx);
        }
    }

    /// Puts `text` where the dialog was opened from, or on the clipboard when that text changed.
    fn insert_voice_text(&mut self, text: String, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.voice.target.as_ref() else { return };
        let range = target.range.clone();
        let editor = self.editor.read(cx);
        let unchanged = !self.read_only()
            && target.workspace.belongs_to(&self.workspace)
            && self.editing == Some(target.block)
            && editor.value().as_ref() == target.editor
            && editor.selected_range() == range
            && target.editor.get(range.clone()).is_some()
            && self.workspace.read(|graph| {
                graph
                    .node(target.block)
                    .is_some_and(|node| node.content == target.content && kastalia_domain::file_block::file_of(node).is_none())
            });
        if !unchanged {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.inform(format!("The block changed, so the {what} was copied instead. Paste it where it belongs."));
            return cx.notify();
        }
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(range.clone(), cx);
            editor.replace(text.clone(), window, cx);
            editor.set_selected_range(range.start + text.len()..range.start + text.len(), cx);
        });
        self.editor_changed(cx);
        cx.notify();
    }

    /* --- Speaking --- */

    /// Adds the clip under the block: one already in the graph, one from this device's cache, or
    /// a new one from the provider.
    fn speak(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(services), Some(block)) = (self.voice_services(), self.voice.target.as_ref().map(|target| target.block)) else { return };
        let (Some(language), Some(voice)) = (VoiceForm::chosen(&self.voice.language, cx), VoiceForm::chosen(&self.voice.voice, cx)) else {
            return;
        };
        let speech = Speech {
            text: self.voice.text.read(cx).value().trim().to_owned(),
            language,
            voice,
            rate: self.settings.speech.rate,
        };
        let format = services.synthesizer.format();
        let name = clip_key(&speech, services.synthesizer.provider(), format).file_name(format);
        let existing = self.workspace.read(|graph| {
            let mut nodes = graph.pages().into_iter().flat_map(|page| graph.subtree(page));
            nodes.find_map(|id| graph.node(id)?.files.iter().find(|file| file.name == name).map(|file| file.hash.clone()))
        });
        let blobs = self.workspace.blob_store();
        self.commit_text(window, cx);
        (self.voice.busy, self.voice.error) = (true, None);
        cx.notify();
        self.voice.generation += 1;
        let generation = self.voice.generation;
        let chosen = (speech.language.clone(), speech.voice.clone());
        let speaking = cx.background_spawn(async move {
            if let Some(bytes) = existing.and_then(|hash| blobs.get(&hash).ok()).filter(|bytes| looks_like_mp3(bytes)) {
                return Ok((bytes, true));
            }
            services.speaker.speak(&speech).map(|clip| (clip.audio.bytes, clip.cached))
        });
        cx.spawn_in(window, async move |this, cx| {
            let spoken = speaking.await;
            this.update_in(cx, |this, window, cx| {
                // A Cancelled or Replaced Dialog Adds Nothing; the Clip Stays in the Device Cache.
                if this.voice.generation != generation || this.voice.mode != Mode::Speak || !window.has_active_dialog(cx) {
                    return;
                }
                this.voice.busy = false;
                if this.read_only() {
                    this.voice.error = Some("You can only read this graph now, so the audio was not added.".to_owned());
                    return cx.notify();
                }
                match spoken {
                    Ok((bytes, reused)) => {
                        let added = this.workspace.add_files(block, &[(name, bytes)]);
                        if this.report(added).is_some() {
                            let (language, voice) = chosen;
                            this.settings.speech.voices.insert(language.clone(), voice);
                            this.settings.speech.language = Some(language);
                            this.save_settings();
                            this.open_block(block);
                            this.inform(if reused { "Added the audio, which was already made." } else { "Added the audio." });
                            window.close_dialog(cx);
                        }
                    }
                    Err(error) => this.voice.error = Some(explain(&error, Mode::Speak)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Adds a spoken clip under every card of the shown page that speaks and has none yet, in the
    /// language and voice Text to Speech last used. A word already spoken comes from the cache.
    pub(crate) fn fill_missing_audio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only() {
            self.inform("You can only read this graph, so no audio was added.");
            return cx.notify();
        }
        let Some(page) = self.shown_page() else {
            self.inform("Open a page with cards first.");
            return cx.notify();
        };
        let Some(services) = self.voice_services() else {
            self.inform("Add a Google Cloud API key under Settings > Speech and Translation first.");
            return cx.notify();
        };
        let speech = &self.settings.speech;
        let Some((language, voice)) =
            speech.language.clone().and_then(|language| speech.voices.get(&language).cloned().map(|voice| (language, voice)))
        else {
            self.inform("Add a clip with Text to Speech first. Fill Missing Audio uses that language and voice.");
            return cx.notify();
        };
        let rate = speech.rate;
        // The Block Being Typed In Is Usually the Card to Speak, so Its Text Reaches the Graph First.
        if !self.commit_text(window, cx) {
            return cx.notify();
        }
        let speaking = format!("{language}, voice {}", voice.strip_prefix(language.as_str()).unwrap_or(&voice).trim_start_matches('-'));
        let evaluator = self.snippets.evaluator();
        let Some(project) = evaluator.current_project() else {
            self.inform("Typst files are still syncing. Try again in a moment.");
            return cx.notify();
        };
        let fingerprint = project.fingerprint();
        let blocks: Vec<(NodeId, String)> = self.workspace.read(|graph| {
            graph
                .subtree(page)
                .into_iter()
                .filter_map(|id| {
                    let node = graph.node(id)?;
                    (node.content.contains('#') && !has_clip(graph, node)).then(|| (id, node.content.clone()))
                })
                .collect()
        });
        if blocks.is_empty() {
            self.inform("No cards on this page need audio.");
            return cx.notify();
        }
        self.inform(format!("Filling missing audio in {speaking}…"));
        cx.notify();
        let batch = self.workspace.file_batch();
        let filling = cx.background_spawn(async move {
            let contents: Vec<_> = blocks.iter().map(|(_, content)| content.as_str()).collect();
            let spoken = evaluator.speech(&project, &contents, Duration::from_secs(60));
            AudioFill::prepare(batch, blocks, spoken, |text| {
                services.speaker.speak(&Speech {
                    text,
                    language: language.clone(),
                    voice: voice.clone(),
                    rate,
                })
            })
        });
        cx.spawn(async move |this, cx| {
            let fill = filling.await;
            this.update(cx, |this, cx| {
                if !fill.batch.belongs_to(&this.workspace) {
                    return;
                }
                if this.read_only() {
                    this.inform("You can only read this graph now, so no audio was added.");
                    return cx.notify();
                }
                let current = this.snippets.evaluator().current_project().is_some_and(|p| p.fingerprint() == fingerprint);
                let editing = this.editing.map(|id| (id, this.editor.read(cx).value().to_string()));
                let report = fill.attach(&mut this.workspace, current, editing.as_ref());
                let message = report.message(&speaking);
                if report.attachment.is_some() || report.stopped.is_some() {
                    this.notice = None;
                    this.status = Some(message.into());
                } else {
                    this.inform(message);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Opens a collapsed block, so the clip just added under it shows.
    fn open_block(&mut self, block: NodeId) {
        let collapsed = self.workspace.read(|graph| graph.node(block).is_some_and(|node| node.collapsed));
        if collapsed {
            let result = self.workspace.apply(kastalia_domain::SetCollapsed { block, collapsed: false });
            self.report(result);
        }
    }

    /* --- Key --- */

    /// The clients for the saved key, made once per key.
    fn voice_services(&mut self) -> Option<Services> {
        let key = self.saved_key()?;
        if let Some(services) = self.voice.services.as_ref().filter(|services| services.key == key) {
            return Some(services.clone());
        }
        let synthesizer: Arc<dyn Synthesizer> = Arc::new(GoogleSpeech::new(&key).ok()?);
        let translator: Arc<dyn Translator> = Arc::new(GoogleTranslate::new(&key).ok()?);
        let recognizer: Arc<dyn Recognizer> = Arc::new(GoogleRecognize::new(&key).ok()?);
        let cache = crate::settings::cache_dir().join("speech");
        let services = Services {
            speaker: Arc::new(Speaker::new(synthesizer.clone(), Some(cache))),
            translator: cached_translator(translator),
            synthesizer,
            recognizer,
            key,
        };
        (self.voice.voices, self.voice.languages) = (Vec::new(), Vec::new());
        self.voice.services = Some(services.clone());
        Some(services)
    }

    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    pub(crate) fn refresh_models(&mut self, cx: &mut Context<Self>) {
        self.scan_models(cx).detach();
    }

    /// Returns whether this scan was still current when it finished.
    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    fn scan_models(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        self.voice.scan += 1;
        let scan = self.voice.scan;
        let models = self.voice.models.clone();
        let status = cx.background_spawn(async move {
            let catalog = kastalia_voice::LOCAL_MODELS.iter();
            #[cfg(feature = "translate-local")]
            let catalog = catalog.chain(TRANSLATION_PAIRS.iter().map(|pair| &pair.model));
            catalog.map(|model| (model.id, models.installed(model.id))).collect::<HashMap<_, _>>()
        });
        cx.spawn(async move |this, cx| {
            let installed = status.await;
            this.update(cx, |this, cx| {
                if this.voice.scan != scan {
                    return false;
                }
                #[cfg(feature = "translate-local")]
                if TRANSLATION_PAIRS.iter().any(|pair| installed.get(pair.model.id) != this.voice.installed.get(pair.model.id)) {
                    this.voice.local_translator = None;
                }
                this.voice.installed = installed;
                cx.notify();
                true
            })
            .unwrap_or(false)
        })
    }

    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    fn download_model(&mut self, pending: std::vec::IntoIter<&'static LocalModel>, cx: &mut Context<Self>) {
        self.download_next(pending, Arc::default(), cx);
    }

    /// A click on Cancel applies to the whole sequence, even between directions.
    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    fn download_next(
        &mut self, mut pending: std::vec::IntoIter<&'static LocalModel>, cancel: Arc<std::sync::atomic::AtomicBool>, cx: &mut Context<Self>,
    ) {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let Some(model) = pending.next() else { return };
        let id = model.id;
        if let Some(active) = &mut self.voice.download {
            active.blocked = Some(id);
            cx.notify();
            return;
        }
        let done = Arc::new(std::sync::atomic::AtomicU64::new(0));
        self.voice.download = Some(Download {
            model,
            blocked: None,
            done: done.clone(),
            cancel: cancel.clone(),
        });
        self.voice.model_errors.remove(id);
        let models = self.voice.models.clone();
        cx.notify();
        let progress = done.clone();
        let token = cancel.clone();
        let task = cx.background_spawn(async move {
            models.download(id, |bytes, _| progress.store(bytes, std::sync::atomic::Ordering::Relaxed), &token)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.voice.download = None;
                this.refresh_models(cx);
                if let Err(error) = result {
                    this.voice.model_errors.insert(
                        id,
                        match error {
                            Error::Cancelled => "Download cancelled.".to_owned(),
                            Error::Network(_) => "The model cannot be downloaded. Check the connection and try again.".to_owned(),
                            other => format!("The model could not be downloaded: {other}"),
                        },
                    );
                } else {
                    this.download_next(pending, cancel, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        // Redraws the Progress Until the Download Ends.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let going = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.voice.download.as_ref().is_some_and(|active| Arc::ptr_eq(&active.done, &done))
                    })
                    .unwrap_or(false);
                if !going {
                    break;
                }
            }
        })
        .detach();
    }

    /// Removes a Whisper model or both directions of a translation language.
    #[cfg(any(feature = "whisper", feature = "translate-local"))]
    fn remove_model(&mut self, group: Vec<&'static LocalModel>, cx: &mut Context<Self>) {
        let id = group[0].id;
        if self.voice.removing.is_some() {
            return;
        }
        self.voice.removing = Some(id);
        for model in &group {
            self.voice.model_errors.remove(model.id);
        }
        cx.notify();
        let models = self.voice.models.clone();
        let task = cx.background_spawn(async move { group.iter().try_for_each(|model| models.remove(model.id)) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.voice.removing = None;
                if let Err(error) = result {
                    this.voice.model_errors.insert(id, format!("Could not remove the model. {error}"));
                }
                this.refresh_models(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The saved key, read from the keychain the first time only.
    pub(crate) fn saved_key(&mut self) -> Option<String> {
        if self.voice.key.is_none() {
            self.voice.key = Some(self.secrets.get(KEY).filter(|key| !key.trim().is_empty()));
        }
        self.voice.key.clone().flatten()
    }

    /// Asks for the Google Cloud API key and keeps it in the keychain.
    pub(crate) fn open_api_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "media")]
        self.close_listen(window, cx);
        self.voice.api_key.update(cx, |input, cx| input.set_value("", window, cx));
        let (body, save, confirm) = (cx.entity().downgrade(), cx.entity().downgrade(), cx.entity().downgrade());
        Form::new("Google Cloud API Key", move |_, cx| {
            save.update(cx, |this, cx| this.save_api_key(cx)).ok();
        })
        .body(move |_, cx| {
            let Some(this) = body.upgrade() else { return div().into_any_element() };
            let this = this.read(cx);
            v_stack()
                .gap_2()
                .text_size(ui(14.))
                .child(div().text_color(this.palette.muted).child(
                    "Google receives text when you use Text to Speech or Translate, and audio when you choose Google for transcription. \
                     Enable the Cloud Speech-to-Text API for recognition, the Cloud Text-to-Speech API for synthesis \
                     and the Cloud Translation API for translation.",
                ))
                .child(Input::new(&this.voice.api_key).small())
                .into_any_element()
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let typed = !this.read(cx).voice.api_key.read(cx).value().trim().is_empty();
            Some(Confirm::primary("Save Key").enabled(typed))
        })
        .open(window, cx);
        self.voice.api_key.update(cx, |input, cx| input.focus(window, cx));
    }

    fn save_api_key(&mut self, cx: &mut Context<Self>) {
        let key = self.voice.api_key.read(cx).value().trim().to_owned();
        match self.secrets.set(KEY, &key) {
            Ok(kastalia_registry::Saved::Keychain) => self.inform("Saved the key in the system keychain."),
            Ok(_) => self.inform(format!("Saved the key until {} quits. No keychain is available.", crate::pack::label())),
            Err(error) => self.status = Some(format!("Cannot save the key: {error}").into()),
        }
        (self.voice.services, self.voice.key) = (None, None);
        cx.notify();
    }

    fn remove_api_key(&mut self, cx: &mut Context<Self>) {
        match self.secrets.delete(KEY) {
            Ok(()) => self.inform("Removed the Google Cloud API key."),
            Err(error) => self.status = Some(format!("Cannot remove the key: {error}").into()),
        }
        (self.voice.services, self.voice.key) = (None, None);
        cx.notify();
    }

    /* --- Drawing --- */

    fn render_voice(&self, outliner: WeakEntity<Self>, cx: &App) -> AnyElement {
        let palette = self.palette;
        let form = &self.voice;
        if form.mode == Mode::Translate && self.needs_google_confirmation() {
            return v_stack().gap_3().text_size(ui(14.))
                .child("Google will receive the selected text and anything you type in Translate. Allow this until you quit or change providers?")
                .child(Input::new(&form.text).small())
                .when_some(self.settings_error.clone(), |row, error| row.child(div().text_color(palette.danger).child(error)))
                .into_any_element();
        }
        let select = |state: &Entity<Choices>, placeholder: &'static str| {
            div().w(ui(SELECT_WIDTH)).child(Select::new(state).small().placeholder(placeholder).menu_max_h(ui(320.)))
        };
        let menus = match form.mode {
            Mode::Speak => h_stack().gap_2().child(select(&form.language, "Language")).child(select(&form.voice, "Voice")),
            #[cfg(feature = "media")]
            Mode::Listen => h_stack().gap_2().child(select(&form.language, "Language Spoken")).child(self.listen_controls(outliner, cx)),
            #[cfg(not(feature = "media"))]
            Mode::Listen => h_stack(),
            Mode::Translate => {
                let can_swap = self.swapped_pair(cx).is_some();
                h_stack()
                    .gap_2()
                    .child(select(&form.from, "From"))
                    .child(
                        Button::new("voice-swap")
                            .icon(Icon::empty().path("icons/arrow-left-right.svg"))
                            .ghost()
                            .small()
                            .tooltip("Swap Languages")
                            .disabled(!can_swap)
                            .on_click(move |_, window, cx| {
                                outliner.update(cx, |this, cx| this.swap_languages(window, cx)).ok();
                            }),
                    )
                    .child(select(&form.to, "To"))
            }
        };
        let translation = (form.mode == Mode::Translate).then(|| {
            let detecting = VoiceForm::chosen(&form.from, cx).is_none_or(|code| code.is_empty());
            let detected =
                form.detected.as_ref().filter(|_| detecting).map(|code| format!("Detected {}", language_name(code, &form.languages)));
            let shown = match (&form.result, form.busy) {
                (Some(result), _) => result.clone(),
                (None, true) => "Translating…".to_owned(),
                (None, false) => String::new(),
            };
            v_stack()
                .gap_1()
                .child(label("Translation", &palette))
                .child(
                    div()
                        .min_h(ui(28.))
                        .px_2()
                        .py_1()
                        .rounded(ui(4.))
                        .bg(palette.plate)
                        .text_color(if form.result.is_some() { palette.ink } else { palette.muted })
                        .child(shown),
                )
                .when_some(detected, |this, detected| this.child(div().text_size(ui(12.)).text_color(palette.muted).child(detected)))
        });
        let working =
            (form.mode != Mode::Translate && form.busy).then(|| div().text_size(ui(13.)).text_color(palette.muted).child("Working…"));
        v_stack()
            .gap_3()
            .text_size(ui(14.))
            .child(menus)
            .child(Input::new(&form.text).small())
            .children(translation)
            .when_some(self.settings_error.clone(), |row, error| {
                row.child(div().text_size(ui(13.)).text_color(palette.danger).child(error))
            })
            .children(working)
            .when_some(form.error.clone(), |this, error| this.child(div().text_size(ui(13.)).text_color(palette.danger).child(error)))
            .into_any_element()
    }
}

#[cfg(feature = "media")]
impl Outliner {
    /* --- Listening --- */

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
        #[cfg(feature = "whisper")]
        if let Some(model) = self.selected_model() {
            // Recheck on demand even if Settings was never opened, or another
            // instance has since removed the model.
            let models = self.voice.models.clone();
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
                    if !installed || this.voice.removing == Some(model.id) {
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
                .flat_map(|node| node.files.iter())
                .find(|file| crate::media::audio(file))
                .map(|file| (file.name.clone(), file.hash.clone()))
        });
        let Some(clip) = clip else {
            self.inform("This block has no audio. Attach a recording to it, or use Dictate.");
            return cx.notify();
        };
        self.open_listen(Some(clip), window, cx);
    }

    fn close_listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            recognizer: self.recognizer(),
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
    fn listen_controls(&self, outliner: WeakEntity<Self>, cx: &App) -> AnyElement {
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

#[cfg(not(feature = "media"))]
impl Outliner {
    pub(crate) fn open_speech_to_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.inform("This build has no audio support, so it cannot transcribe.");
        cx.notify();
    }

    pub(crate) fn open_dictate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_speech_to_text(window, cx);
    }
}

/* === Public Functions === */

/// The Speech and Translation settings page: the API key and the speaking rate.
pub(crate) fn settings_page(entity: &Entity<Outliner>, cx: &mut App) -> SettingPage {
    entity.update(cx, |this, _| this.saved_key());
    let key = {
        let outliner = entity.downgrade();
        Row::new("Google Cloud API Key", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let saved = entity.read(cx).voice.key.clone().flatten().is_some();
            let (set, remove) = (entity.downgrade(), entity.downgrade());
            h_stack()
                .gap_2()
                .when(saved, |this| {
                    this.child(Button::new("voice-key-remove").label("Remove").small().ghost().on_click(move |_, _, cx| {
                        remove.update(cx, |this, cx| this.remove_api_key(cx)).ok();
                    }))
                })
                .child(Button::new("voice-key-set").label(if saved { "Change Key…" } else { "Add Key…" }).small().outline().on_click(
                    move |_, window, cx| {
                        set.update(cx, |this, cx| this.open_api_key(window, cx)).ok();
                    },
                ))
                .into_any_element()
        })
        .description("Your key stays in the system keychain. Google receives text for speech synthesis. Choosing Google for transcription sends audio to Google and requires the Cloud Speech-to-Text API.")
        .keywords(["google", "api key", "text to speech", "tts", "translate", "voice", "speech to text", "dictate"])
    };
    let rate = {
        let outliner = entity.downgrade();
        Row::new("Speaking Rate", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let current = entity.read(cx).settings.speech.rate;
            let choices = RATES
                .iter()
                .map(|&rate| {
                    let outliner = entity.downgrade();
                    let pick: Pick = Rc::new(move |_, cx| {
                        outliner
                            .update(cx, |this, cx| {
                                this.settings.speech.rate = rate;
                                this.save_settings();
                                cx.notify();
                            })
                            .ok();
                    });
                    (format!("{rate}×"), (rate - current).abs() < f32::EPSILON, pick)
                })
                .collect();
            dropdown("voice-rate", choices).into_any_element()
        })
        .description("How fast new clips speak. Clips already added keep their speed.")
        .keywords(["speed", "voice", "audio"])
    };
    let group = SettingGroup::new().item(key.item()).item(rate.item());
    #[cfg(feature = "whisper")]
    let group = group.item(recognizer_row(entity).item());
    #[cfg(all(feature = "media", not(feature = "whisper")))]
    let group = if entity.read(cx).settings.speech.recognizer.as_deref().unwrap_or(GOOGLE) != GOOGLE {
        let owner = entity.downgrade();
        group.item(
            Row::new("Speech to Text", move |_, _| {
                let owner = owner.clone();
                Button::new("voice-google")
                    .label("Use Google")
                    .small()
                    .outline()
                    .on_click(move |_, _, cx| {
                        owner
                            .update(cx, |this, cx| {
                                this.settings.speech.recognizer = Some(GOOGLE.into());
                                this.save_settings();
                                cx.notify();
                            })
                            .ok();
                    })
                    .into_any_element()
            })
            .description("This build supports Google only. Google receives your audio.")
            .item(),
        )
    } else {
        group
    };
    let group = group.item(translator_row(entity).item());
    #[cfg(feature = "translate-local")]
    let group = if entity.read(cx).settings.speech.translator.as_deref() == Some(LOCAL) {
        group.item(translation_models_row(entity).item())
    } else {
        group
    };
    page("Speech and Translation").group(group)
}

/* === Private Functions === */

fn cached_translator(translator: Arc<dyn Translator>) -> Arc<Translations> {
    Arc::new(Translations::new(translator, NonZeroUsize::new(REMEMBERED).expect("not zero")))
}

fn recognition_choices(local: bool) -> Vec<Choice> {
    let mut choices = Vec::new();
    if local {
        choices.push(Choice {
            code: "auto".into(),
            name: "Detect Language".into(),
        });
    }
    for &(code, name) in kastalia_voice::RECOGNITION_LANGUAGES {
        #[cfg(feature = "whisper")]
        if local && !kastalia_voice::whisper::LANGUAGES.contains(&code.split('-').next().unwrap()) {
            continue;
        }
        choices.push(Choice { code: code.into(), name: name.into() });
    }
    choices
}

/// The Speech to Text row: Google or a local Whisper model, with its download.
#[cfg(feature = "whisper")]
fn recognizer_row(entity: &Entity<Outliner>) -> Row {
    let outliner = entity.downgrade();
    Row::new("Speech to Text", move |_, cx| {
        let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
        let this = entity.read(cx);
        let current = this.settings.speech.recognizer.clone().unwrap_or_else(|| GOOGLE.to_owned());
        let mut options = vec![(GOOGLE.to_owned(), "Google".to_owned())];
        options.extend(
            kastalia_voice::LOCAL_MODELS.iter().map(|model| (format!("whisper-{}", model.id), format!("{} · On This Device", model.name))),
        );
        let choices = options
            .into_iter()
            .map(|(id, name)| {
                let outliner = entity.downgrade();
                let chosen = id == current;
                let pick: Pick = Rc::new(move |_, cx| {
                    let id = id.clone();
                    outliner
                        .update(cx, |this, cx| {
                            this.settings.speech.recognizer = Some(id);
                            this.save_settings();
                            cx.notify();
                        })
                        .ok();
                });
                (name, chosen, pick)
            })
            .collect();
        v_stack()
            .gap_1()
            .items_end()
            .child(dropdown("voice-recognizer", choices))
            .when_some(this.selected_model(), |row, model| row.child(model_row(&entity, None, vec![model], cx)))
            .children(transfer(&entity, false, cx))
            .into_any_element()
    })
    .description("Google receives your audio and uses your API key. Whisper transcribes on this device after you download a model.")
    .keywords(["speech to text", "dictate", "transcribe", "whisper", "local", "offline", "model"])
}

fn translator_row(entity: &Entity<Outliner>) -> Row {
    let outliner = entity.downgrade();
    #[cfg(feature = "translate-local")]
    let options = [(GOOGLE, "Google"), (LOCAL, "On This Device")];
    #[cfg(not(feature = "translate-local"))]
    let options = [(GOOGLE, "Google")];
    Row::new("Translation", move |_, cx| {
        let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
        let current = entity.read(cx).settings.speech.translator.as_deref().unwrap_or(GOOGLE);
        let choices = options
            .into_iter()
            .map(|(id, name)| {
                let outliner = entity.downgrade();
                let pick: Pick = Rc::new(move |_, cx| {
                    outliner
                        .update(cx, |this, cx| {
                            // Invalidate any delayed request from the previous provider.
                            this.voice.generation += 1;
                            this.voice.translation = Weak::new();
                            this.voice.google_confirmed = false;
                            this.voice.clear_translation();
                            this.settings.speech.translator = Some(id.into());
                            this.save_settings();
                            cx.notify();
                        })
                        .ok();
                });
                (name.to_owned(), current == id, pick)
            })
            .collect();
        let this = entity.read(cx);
        let row = v_stack()
            .gap_1()
            .items_end()
            .child(dropdown("voice-translator", choices))
            .when_some(this.settings_error.clone(), |row, error| {
                row.child(div().max_w(ui(240.)).text_size(ui(12.)).text_color(this.palette.danger).child(error))
            });
        #[cfg(feature = "translate-local")]
        let row = row.children(transfer(&entity, true, cx));
        row.into_any_element()
    })
    .description(if cfg!(feature = "translate-local") {
        "Google receives your text and uses your API key. On-device translation keeps your text here and needs no key."
    } else {
        "This build supports Google only. Google receives your text and uses your API key."
    })
    .keywords(["translate", "translation", "local", "offline", "model"])
}

#[cfg(feature = "translate-local")]
fn translation_models(code: &str) -> Vec<&'static LocalModel> {
    TRANSLATION_PAIRS.iter().filter(|pair| pair.from == code || pair.to == code).map(|pair| &pair.model).collect()
}

#[cfg(feature = "translate-local")]
fn translation_models_row(entity: &Entity<Outliner>) -> Row {
    let outliner = entity.downgrade();
    Row::new("Translation Models", move |_, cx| {
        let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
        v_stack()
            .gap_3()
            .children(TRANSLATION_LANGUAGES.map(|(code, name)| model_row(&entity, Some(name), translation_models(code), cx)))
            .into_any_element()
    })
    .description("Download both directions between English and each language. Translation between other languages goes through English.")
    .keywords(["download", "offline", "local", "German", "Russian", "Chinese", "Italian", "French", "Spanish"])
}

/// Keep progress and cancellation visible even after the provider selection changes.
#[cfg(any(feature = "whisper", feature = "translate-local"))]
fn transfer(entity: &Entity<Outliner>, translation: bool, cx: &App) -> Option<Div> {
    let this = entity.read(cx);
    let download = this.voice.download.as_ref()?;
    if kastalia_voice::LOCAL_MODELS.contains(download.model) == translation {
        return None;
    }
    let done = download.done.load(std::sync::atomic::Ordering::Relaxed);
    let percent = (done * 100).checked_div(download.model.bytes()).unwrap_or(0);
    let cancel = download.cancel.clone();
    Some(
        h_stack()
            .gap_2()
            .child(
                div().text_size(ui(12.)).text_color(this.palette.muted).child(format!("Downloading {} · {percent}%", download.model.name)),
            )
            .child(Button::new("voice-model-cancel").label("Cancel").small().ghost().on_click(move |_, _, _| {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            })),
    )
}

/// Retry missing directions and allow removal of any installed directions.
#[cfg(any(feature = "whisper", feature = "translate-local"))]
fn model_row(entity: &Entity<Outliner>, name: Option<&'static str>, group: Vec<&'static LocalModel>, cx: &App) -> Div {
    let this = entity.read(cx);
    let form = &this.voice;
    let id = group[0].id;
    let active = form.download.as_ref().is_some_and(|download| group.contains(&download.model));
    let message = group.iter().find_map(|model| form.model_message(model.id));
    let outliner = entity.downgrade();
    let missing = form.missing_models(&group);
    let mut actions = Vec::new();
    let status = if form.removing == Some(id) {
        "Removing…".to_owned()
    } else if let Some(missing) = missing {
        let complete = missing.is_empty();
        let models = if complete { &group } else { &missing };
        let size = models.iter().map(|model| model.bytes()).sum::<u64>().div_ceil(1_000_000);
        let status = match (name, missing.as_slice()) {
            (None, []) => format!("Downloaded, {size} MB"),
            (None, _) => String::new(),
            (Some(_), []) => format!("Both directions downloaded, {size} MB"),
            (Some(_), [one]) => format!("{} missing", one.languages),
            (Some(_), _) => "Neither direction downloaded".to_owned(),
        };
        if !active {
            if missing.len() < group.len() {
                let remove = outliner.clone();
                actions.push(
                    Button::new(SharedString::from(format!("voice-model-remove-{id}")))
                        .small()
                        .label("Remove")
                        .ghost()
                        .disabled(form.removing.is_some())
                        .on_click(move |_, _, cx| {
                            remove.update(cx, |this, cx| this.remove_model(group.clone(), cx)).ok();
                        }),
                );
            }
            if !complete {
                actions.push(
                    Button::new(SharedString::from(format!("voice-model-{id}")))
                        .small()
                        .label(format!("Download {size} MB"))
                        .outline()
                        .on_click(move |_, _, cx| {
                            outliner.update(cx, |this, cx| this.download_model(missing.clone().into_iter(), cx)).ok();
                        }),
                );
            }
        }
        status
    } else {
        "Checking…".to_owned()
    };
    let details = v_stack()
        .when_some(name, |row, name| row.child(name))
        .when(!status.is_empty(), |row| row.child(div().text_size(ui(12.)).text_color(this.palette.muted).child(status)));
    v_stack()
        .gap_1()
        .child(h_stack().gap_2().justify_between().child(details).child(v_stack().gap_1().items_end().children(actions)))
        .when_some(message, |row, error| row.child(div().max_w(ui(240.)).text_size(ui(12.)).text_color(this.palette.danger).child(error)))
}

#[cfg(feature = "media")]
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

/// Replaces a menu's rows and selects `chosen` among them.
fn fill(select: &Entity<Choices>, rows: Vec<Choice>, chosen: Option<String>, window: &mut Window, cx: &mut App) {
    select.update(cx, |select, cx| {
        select.set_items(SearchableVec::new(rows), window, cx);
        if let Some(chosen) = chosen {
            select.set_selected_value(&chosen, window, cx);
        }
    });
}

/// A language's name from the translator's list, with the region of a code such as `pt-BR`.
fn language_name(code: &str, languages: &[Language]) -> String {
    let find =
        |code: &str| languages.iter().find(|language| language.code.eq_ignore_ascii_case(code)).map(|language| language.name.clone());
    if let Some(name) = find(code) {
        return name;
    }
    match code.split_once('-') {
        Some((base, region)) => find(base).map_or_else(|| code.to_owned(), |name| format!("{name} ({region})")),
        None => code.to_owned(),
    }
}

/// A voice as a menu shows it: `Wavenet A · Female` for `ru-RU-Wavenet-A`.
fn voice_name(voice: &Voice) -> String {
    let own = voice.name.strip_prefix(voice.language.as_str()).map_or(voice.name.as_str(), |rest| rest.trim_start_matches('-'));
    let own = own.replace('-', " ");
    match &voice.gender {
        Some(gender) if !gender.is_empty() => format!("{own} · {}", title_case(gender)),
        _ => own,
    }
}

fn title_case(word: &str) -> String {
    let lower = word.to_lowercase();
    let mut chars = lower.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn has_clip(graph: &Graph, node: &kastalia_domain::Node) -> bool {
    node.files.iter().any(is_clip) || node.children.iter().any(|id| graph.node(*id).is_some_and(|child| child.files.iter().any(is_clip)))
}

/// Whether `file` is a clip Text to Speech or Fill Missing Audio made.
fn is_clip(file: &kastalia_domain::File) -> bool {
    file.mime.starts_with("audio/") && file.name.starts_with("kastalia-")
}

/// The text a block's markup reads as, for speaking or translating, its spaces collapsed.
fn plain(markup: &str) -> String {
    kastalia_domain::markup::plain(markup).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether bytes found in the graph under a clip's name start like an MP3 file, so another kind
/// of file given that name is not added as speech.
fn looks_like_mp3(bytes: &[u8]) -> bool {
    bytes.len() <= 16 * 1024 * 1024 && (bytes.starts_with(b"ID3") || bytes.len() > 1 && bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0)
}

/// What went wrong, and what to do about it.
fn explain(error: &Error, mode: Mode) -> String {
    let api = match mode {
        Mode::Speak => "Cloud Text-to-Speech API",
        Mode::Translate => "Cloud Translation API",
        Mode::Listen => "Cloud Speech-to-Text API",
    };
    match error {
        Error::InvalidKey(_) => "Google did not accept the API key. Change it in Settings > Speech and Translation.".to_owned(),
        Error::ApiNotEnabled(_) => format!("Enable the {api} in this key's Google Cloud project, then try again."),
        Error::PermissionDenied(_) => format!("This key may not use the {api}. Check its restrictions in Google Cloud."),
        Error::Quota(_) => "Google's quota for this key is used up for now. Try again later.".to_owned(),
        Error::Network(_) => "Google cannot be reached. Check the connection and try again.".to_owned(),
        Error::InvalidRequest(message) => format!("Google refused the request: {message}"),
        Error::Invalid(message) => format!("Check the text and try again: {message}."),
        Error::Cache(_) => "This device's speech cache cannot be used. Check the free disk space and try again.".to_owned(),
        Error::Server(_) | Error::Http(..) => "Google could not answer just now. Try again in a moment.".to_owned(),
        other => other.to_string(),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::{Choice, Error, Language, Mode, Voice, explain, language_name, plain, voice_name};
    use gpui_kit::component::searchable_list::SearchableListItem as _;

    #[gpui_kit::test]
    fn translation_requires_reselection_after_recovery(cx: &mut gpui_kit::TestAppContext) {
        use crate::app::{
            Caret,
            tests::{act, open},
        };
        use gpui_kit::component::WindowExt as _;
        let (window, outliner) = open(cx);
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                let page = this.workspace.today().unwrap();
                let block = this.workspace.read(|g| g.node(page).unwrap().children[0]);
                this.edit(block, Caret::End, window, cx);
                this.voice.key = Some(Some("test".into()));
                assert!(this.google_translation());
                for id in ["unselected", "unknown"] {
                    this.settings.speech.translator = Some(id.into());
                    this.open_translate(window, cx);
                    assert!(!window.has_active_dialog(cx));
                    assert!(this.notice.as_ref().unwrap().contains("Choose a translation provider"));
                    assert!(this.translator().is_none());
                    assert!(this.voice.services.is_none());
                }
                this.settings.speech.translator = Some("google".into());
                assert!(this.translator().is_some());
            });
        });
    }

    #[cfg(feature = "translate-local")]
    mod translation {
        use super::super::{LOCAL, LanguagePair, TRANSLATION_LANGUAGES, TRANSLATION_PAIRS, translation_models};
        use crate::app::{
            Caret,
            tests::{act, open},
        };
        use gpui_kit::TestAppContext;
        use gpui_kit::component::WindowExt as _;
        use gpui_kit::test::TestWindowExt;
        use kastalia_voice::{Language, Passage, Provider, Translation, Translator};
        use std::{
            fs,
            sync::{Arc, Mutex},
        };

        struct FakeGoogle {
            provider: Provider,
            sent: Mutex<Vec<Passage>>,
        }

        impl Translator for FakeGoogle {
            fn provider(&self) -> &Provider {
                &self.provider
            }
            fn languages(&self, _: &str) -> kastalia_voice::Result<Vec<Language>> {
                Ok(["en", "de", "fr"].map(|code| Language { code: code.into(), name: code.into() }).into())
            }
            fn translate(&self, passage: &Passage) -> kastalia_voice::Result<Translation> {
                self.sent.lock().unwrap().push(passage.clone());
                Ok(Translation {
                    text: format!("in {}", passage.to),
                    detected: None,
                })
            }
        }

        impl kastalia_voice::Synthesizer for FakeGoogle {
            fn provider(&self) -> &Provider {
                &self.provider
            }
            fn voices(&self, _: Option<&str>) -> kastalia_voice::Result<Vec<kastalia_voice::Voice>> {
                Ok(Vec::new())
            }
            fn synthesize(&self, _: &kastalia_voice::Speech) -> kastalia_voice::Result<kastalia_voice::Audio> {
                unreachable!()
            }
        }

        fn google(
            this: &mut super::super::Outliner, window: &mut gpui_kit::Window, cx: &mut gpui_kit::Context<super::super::Outliner>,
        ) -> Arc<FakeGoogle> {
            let page = this.workspace.today().unwrap();
            let block = this.workspace.read(|g| g.node(page).unwrap().children[0]);
            this.edit(block, Caret::End, window, cx);
            this.voice.key = Some(Some("test".into()));
            let mut services = this.voice_services().unwrap();
            let fake = Arc::new(FakeGoogle {
                provider: services.translator.provider().clone(),
                sent: Mutex::default(),
            });
            services.translator = super::super::cached_translator(fake.clone());
            services.synthesizer = fake.clone();
            this.voice.services = Some(services);
            fake
        }

        #[gpui_kit::test]
        fn dismissed_list_request_cannot_submit_local_text(cx: &mut TestAppContext) {
            let (window, outliner) = open(cx);
            let mut fake = None;
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    fake = Some(google(this, window, cx));
                    this.voice.google_confirmed = true;
                    this.open_translate(window, cx);
                    let request = this.voice.translation.clone();
                    assert!(this.current_translation(&request));
                    window.close_dialog(cx);
                    assert!(!this.current_translation(&request));

                    this.settings.speech.translator = Some(LOCAL.into());
                    this.voice.installed.insert("opus-mt-en-de", true);
                    this.begin_translate(window, cx);
                    this.voice.text.update(cx, |input, cx| input.set_value("private", window, cx));
                    window.close_dialog(cx);
                    this.settings.speech.translator = Some("google".into());
                    let owner = cx.entity().downgrade();
                    crate::settings_dialog::open(window, cx, owner);
                });
            });
            act(window, cx, |window, cx| {
                assert!(window.has_active_dialog(cx));
                assert!(outliner.read(cx).voice.languages.is_empty());
                assert!(fake.unwrap().sent.lock().unwrap().is_empty());
            });
        }

        #[gpui_kit::test]
        fn failed_save_warns_and_old_google_setting_requires_confirmation(cx: &mut TestAppContext) {
            let (_, outliner) = open(cx);
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("settings.toml");
            let blocked = path.with_extension(format!("{}.tmp", std::process::id()));
            outliner.update(cx, |this, _| {
                this.config_dir = Some(dir.path().into());
                this.settings.speech.translator = Some("google".into());
                this.save_settings();
            });
            cx.run_until_parked();
            fs::create_dir(&blocked).unwrap();
            outliner.update(cx, |this, _| {
                this.voice.google_confirmed = true;
                this.settings.speech.translator = Some(LOCAL.into());
                this.save_settings();
            });
            cx.run_until_parked();
            outliner.read_with(cx, |this, _| {
                assert!(this.settings_error.is_some());
                assert!(this.notice.as_deref().unwrap().contains("could not be saved"));
                assert!(!this.voice.google_confirmed);
                assert!(!this.google_translation());
            });
            let saved = crate::settings::Settings::load(&path);
            assert_eq!(saved.speech.translator.as_deref(), Some("google"));
            let (other, restarted) = open(cx);
            let mut fake = None;
            act(other, cx, |window, cx| {
                restarted.update(cx, |this, cx| {
                    this.settings = saved;
                    fake = Some(google(this, window, cx));
                    this.editor.update(cx, |editor, cx| {
                        editor.set_value("hello", window, cx);
                        editor.set_selected_range(0..5, cx);
                    });
                    this.open_translate(window, cx);
                    assert_eq!(this.passage(cx).text, "hello");
                });
            });
            let fake = fake.unwrap();
            assert!(fake.sent.lock().unwrap().is_empty());
            act(other, cx, |window, cx| window.click("dialog-confirm", cx));
            assert_eq!(fake.sent.lock().unwrap()[0].text, "hello");
            act(other, cx, |window, cx| window.click("dialog-confirm", cx));
            act(other, cx, |window, cx| {
                assert!(!window.has_active_dialog(cx));
                assert_eq!(restarted.read(cx).editor.read(cx).value().as_ref(), "in en");
            });
            fs::remove_dir(blocked).unwrap();
            outliner.update(cx, |this, _| {
                for id in ["google", LOCAL] {
                    this.settings.speech.translator = Some(id.into());
                    this.save_settings();
                }
            });
            cx.run_until_parked();
            assert_eq!(crate::settings::Settings::load(&path).speech.translator.as_deref(), Some(LOCAL));
            outliner.read_with(cx, |this, _| {
                assert!(this.settings_error.is_none());
                assert!(this.notice.is_none());
            });
        }

        #[gpui_kit::test]
        fn changing_target_before_swap_keeps_source_text(cx: &mut TestAppContext) {
            let (window, outliner) = open(cx);
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    google(this, window, cx);
                    this.voice.google_confirmed = true;
                    this.remember_pair(LanguagePair { from: Some("en".into()), to: "de".into() });
                    this.open_translate(window, cx);
                    this.voice.text.update(cx, |input, cx| input.set_value("hello", window, cx));
                });
            });
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    assert_eq!(this.voice.result.as_deref(), Some("in de"));
                    this.voice.to.update(cx, |select, cx| select.set_selected_value(&"fr".to_owned(), window, cx));
                    assert!(!this.can_insert_translation(cx));
                    this.pick_to("fr".into(), window, cx);
                    assert!(this.voice.result.is_none());
                    this.swap_languages(window, cx);
                    assert_eq!(this.passage(cx).text, "hello");
                    assert_eq!(this.pair(cx).from.as_deref(), Some("fr"));
                });
            });
        }

        #[gpui_kit::test]
        fn cancellation_between_directions_stops_the_sequence(cx: &mut TestAppContext) {
            let (_, outliner) = open(cx);
            outliner.update(cx, |this, cx| {
                let mut pending = translation_models("de").into_iter();
                pending.next().unwrap();
                let cancel = Arc::new(std::sync::atomic::AtomicBool::new(true));
                this.download_next(pending, cancel, cx);
                assert!(this.voice.download.is_none());
            });
        }

        #[gpui_kit::test]
        fn missing_models_refuse_translation_without_a_key_dialog(cx: &mut TestAppContext) {
            let (window, outliner) = open(cx);
            let dir = tempfile::tempdir().unwrap();
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    let page = this.workspace.today().unwrap();
                    let block = this.workspace.read(|g| g.node(page).unwrap().children[0]);
                    this.edit(block, Caret::End, window, cx);
                    this.settings.speech.translator = Some(LOCAL.into());
                    this.voice.models = kastalia_voice::Models::new(dir.path());
                    this.voice.installed.insert("opus-mt-en-de", true);
                    this.open_translate(window, cx);
                });
            });
            act(window, cx, |window, cx| {
                assert!(!window.has_active_dialog(cx));
                let this = outliner.read(cx);
                assert!(this.voice.key.is_none());
                assert_eq!(this.notice.as_deref(), Some("Download a translation model in Settings > Speech and Translation first"));
            });
        }

        #[gpui_kit::test]
        fn menus_follow_installed_directions_and_keep_the_graph_preference(cx: &mut TestAppContext) {
            let (window, outliner) = open(cx);
            let dir = tempfile::tempdir().unwrap();
            // Sparse placeholders exercise the background metadata scan. No inference runs.
            for id in ["opus-mt-de-en", "opus-mt-en-ru", "opus-mt-en-de"] {
                let root = dir.path().join(id);
                let generation = "0123456789abcdef";
                let path = root.join(generation);
                fs::create_dir_all(&path).unwrap();
                let pair = TRANSLATION_PAIRS.iter().find(|p| p.model.id == id).unwrap();
                for file in pair.model.files {
                    fs::File::create(path.join(file.name)).unwrap().set_len(file.bytes).unwrap();
                }
                fs::write(root.join("current"), generation).unwrap();
            }
            let pair = |from: &str, to: &str| LanguagePair { from: Some(from.into()), to: to.into() };
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    let page = this.workspace.today().unwrap();
                    let block = this.workspace.read(|g| g.node(page).unwrap().children[0]);
                    this.edit(block, Caret::End, window, cx);
                    this.settings.speech.translator = Some(LOCAL.into());
                    this.voice.models = kastalia_voice::Models::new(dir.path());
                    this.remember_pair(pair("fr", "es"));
                    this.open_translate(window, cx);
                });
            });
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    assert!(window.has_active_dialog(cx));
                    assert!(this.voice.key.is_none());
                    assert!(this.voice.services.is_none());
                    let codes = |from| this.voice.local_choices(from).into_iter().map(|choice| choice.code).collect::<Vec<_>>();
                    assert_eq!(codes(None), ["en", "de"]);
                    assert_eq!(codes(Some("en")), ["de", "ru"]);
                    assert_eq!(codes(Some("de")), ["en", "ru"]);
                    assert!(codes(Some("ru")).is_empty());
                    assert_eq!(this.pair(cx), pair("en", "de"));
                    assert_eq!(this.settings.translate[&this.graph_name], pair("fr", "es"));
                    this.swap_languages(window, cx);
                    assert_eq!(this.pair(cx), pair("de", "en"));
                    assert_eq!(this.settings.translate[&this.graph_name], pair("de", "en"));
                    this.fill_local_menus(Some(&pair("de", "ru")), window, cx);
                    assert_eq!(this.pair(cx), pair("de", "ru"));
                    assert!(this.swapped_pair(cx).is_none());
                    let translator = this.translator().unwrap();
                    assert!(Arc::ptr_eq(&translator, &this.translator().unwrap()));
                    assert!(this.voice.key.is_none());
                    window.close_dialog(cx);
                    this.remove_model(translation_models("de"), cx);
                });
            });
            outliner.read_with(cx, |this, _| {
                assert!(this.voice.local_translator.is_none());
                assert!(!this.voice.installed["opus-mt-de-en"]);
                assert!(!this.voice.installed["opus-mt-en-de"]);
                assert!(this.voice.installed["opus-mt-en-ru"]);
            });
            // The partially installed Russian pair offers both retry and removal.
            act(window, cx, |window, cx| {
                let owner = outliner.clone();
                window.open_dialog(cx, move |dialog, _, cx| {
                    use gpui_kit::ParentElement as _;
                    dialog.child(super::super::model_row(&owner, Some("Russian"), translation_models("ru"), cx))
                });
            });
            act(window, cx, |window, cx| {
                window.find("voice-model-opus-mt-en-ru");
                window.click("voice-model-remove-opus-mt-en-ru", cx);
            });
            outliner.read_with(cx, |this, _| assert!(!this.voice.installed["opus-mt-en-ru"]));
        }

        #[gpui_kit::test]
        fn model_rows_wait_for_the_scan_and_retry_only_missing_directions(cx: &mut TestAppContext) {
            let (_, outliner) = open(cx);
            outliner.update(cx, |this, _| {
                let form = &mut this.voice;
                for (code, _) in TRANSLATION_LANGUAGES {
                    let group = translation_models(code);
                    assert_eq!(group.len(), 2);
                    assert_eq!(form.missing_models(&group), None);
                    for model in &group {
                        form.installed.insert(model.id, false);
                    }
                    assert_eq!(form.missing_models(&group).unwrap(), group);
                    form.installed.insert(group[0].id, true);
                    assert_eq!(form.missing_models(&group).unwrap(), [group[1]]);
                    form.installed.insert(group[1].id, true);
                    assert!(form.missing_models(&group).unwrap().is_empty());
                }
                let whisper = &kastalia_voice::LOCAL_MODELS[0];
                form.installed.insert(whisper.id, false);
                assert_eq!(form.missing_models(&[whisper]).unwrap(), [whisper]);
                form.installed.insert(whisper.id, true);
                assert!(form.missing_models(&[whisper]).unwrap().is_empty());
            });
        }
    }

    #[cfg(feature = "media")]
    mod listening {
        use super::super::{NodeId, Outliner, Phase, Recognizer, VoiceForm, with_audio_path};
        use crate::app::{
            Caret,
            tests::{act, open},
        };
        use gpui_kit::component::WindowExt as _;
        use gpui_kit::{Context, IntoElement, TestAppContext, Window, div};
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
                    assert!(this.recognizer().is_none());
                    assert!(this.notice.as_ref().unwrap().contains("Choose a speech provider"));
                    this.settings.speech.recognizer = Some("google".into());
                    this.voice.key = Some(None);
                    this.open_dictate(window, cx);
                    assert!(window.has_active_dialog(cx));
                    assert!(this.voice.listening.dialog.is_none());
                });
            });
        }

        #[cfg(feature = "whisper")]
        #[gpui_kit::test]
        fn missing_local_model_never_opens_recording_or_key_dialog(cx: &mut TestAppContext) {
            let (window, outliner) = open(cx);
            let dir = tempfile::tempdir().unwrap();
            for attached in [true, false] {
                act(window, cx, |window, cx| {
                    outliner.update(cx, |this, cx| {
                        setup(this, window, cx);
                        this.notice = None;
                        this.voice.models = kastalia_voice::Models::new(dir.path());
                        this.settings.speech.recognizer = Some("whisper-base".into());
                        this.voice.installed.insert("base", true);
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
                    assert_eq!(
                        outliner.read(cx).notice.as_deref(),
                        Some("Download Whisper Base in Settings > Speech and Translation first")
                    );
                });
            }
        }

        #[cfg(feature = "whisper")]
        #[gpui_kit::test]
        fn settings_scans_and_removes_models_in_background(cx: &mut TestAppContext) {
            let (window, outliner) = open(cx);
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("base");
            std::fs::create_dir(&root).unwrap();
            std::fs::write(root.join("current"), "abcdefghijklmnop").unwrap();
            act(window, cx, |_, cx| {
                outliner.update(cx, |this, cx| {
                    this.voice.models = kastalia_voice::Models::new(dir.path());
                    this.voice.installed.insert("base", true);
                    this.remove_model(vec![&kastalia_voice::LOCAL_MODELS[0]], cx);
                    assert_eq!(this.voice.removing, Some("base"));
                });
            });
            outliner.read_with(cx, |this, _| {
                assert_eq!(this.voice.removing, None);
                assert_eq!(this.voice.installed.get("base"), Some(&false));
                assert_eq!(this.voice.installed.get("small"), Some(&false));
                assert!(!root.join("current").exists());
            });
        }

        #[cfg(feature = "whisper")]
        #[gpui_kit::test]
        fn changing_selection_keeps_the_transfer_and_scopes_messages(cx: &mut TestAppContext) {
            let (_, outliner) = open(cx);
            outliner.update(cx, |this, cx| {
                this.voice.download = Some(super::super::Download {
                    model: &kastalia_voice::LOCAL_MODELS[0],
                    blocked: None,
                    done: Arc::default(),
                    cancel: Arc::default(),
                });
                this.settings.speech.recognizer = Some("whisper-small".into());
                this.download_model(vec![&kastalia_voice::LOCAL_MODELS[1]].into_iter(), cx);
                assert_eq!(this.voice.download.as_ref().unwrap().model.id, "base");
                assert!(this.voice.model_message("small").unwrap().contains("cancel"));
                this.voice.download = None;
                this.voice.model_errors.insert("base", "Download cancelled.".into());
                assert_eq!(this.voice.model_message("small"), None);
                assert_eq!(this.voice.model_message("base").as_deref(), Some("Download cancelled."));
            });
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
                    let bytes = include_bytes!("../../kastalia-media/tests/fixtures/sine.mp3");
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
    }

    #[test]
    fn fill_progress() {
        use super::{AudioFill, BlockSpeech, Clip, Speech, clip_key};
        use kastalia_runtime::Workspace;
        use kastalia_voice::{Audio, AudioFormat, Provider, ProviderKind};
        let mut ws = Workspace::open_in_memory().unwrap();
        let blocks: Vec<_> = ["long", "cat", "pair", "quota", "later"]
            .into_iter()
            .map(|title| {
                let page = ws.page(title).unwrap();
                (ws.read(|g| g.node(page).unwrap().children[0]), String::new())
            })
            .collect();
        let cat = blocks[1].0;
        let words = ["long", "cat", "pair", "quota", "later"]
            .map(|text| Ok(if text == "pair" { BlockSpeech::Different } else { BlockSpeech::Words(text.to_owned()) }));
        let fill = AudioFill::prepare(ws.file_batch(), blocks, words.into(), |text| match text.as_str() {
            "long" => Err(Error::Invalid("speech text exceeds 5000 UTF-8 bytes")),
            "quota" => Err(Error::Quota(String::new())),
            "cat" => {
                let speech = Speech {
                    text,
                    language: "en".into(),
                    voice: "en-A".into(),
                    rate: 1.,
                };
                let provider = Provider {
                    id: "test".into(),
                    name: "test".into(),
                    revision: String::new(),
                    kind: ProviderKind::Local,
                };
                Ok(Clip {
                    key: clip_key(&speech, &provider, AudioFormat::Mp3),
                    audio: Audio {
                        bytes: b"ID3".to_vec(),
                        format: AudioFormat::Mp3,
                    },
                    cached: true,
                })
            }
            _ => panic!("unexpected speech: {text}"),
        });
        let report = fill.attach(&mut ws, true, None);
        assert_eq!((report.added, report.reused, report.different, report.skipped), (1, 1, 1, 1));
        assert!(report.stopped.is_some());
        let message = report.message("en-A");
        assert!(message.contains("5000") && message.contains("quota") && message.contains("different words"));
        assert!(ws.read(|g| super::has_clip(g, g.node(cat).unwrap())));
    }

    #[test]
    fn changed_targets() {
        use super::{AudioFill, FillReport};
        use kastalia_domain::EditBlock;
        use kastalia_runtime::Workspace;
        let mut ws = Workspace::open_in_memory().unwrap();
        let ids = ["changed", "editing", "already", "current"].map(|title| {
            let page = ws.page(title).unwrap();
            ws.read(|g| g.node(page).unwrap().children[0])
        });
        let prepare = || {
            let mut batch = ws.file_batch();
            for id in ids {
                batch.stage(id, "kastalia-clip.mp3", b"ID3").unwrap();
            }
            AudioFill {
                batch,
                targets: ids.map(|id| (id, (String::new(), false))).into(),
                report: FillReport::default(),
            }
        };
        let stale = prepare();
        let mut fill = prepare();
        assert_eq!(stale.attach(&mut ws, false, None).changed, 4);
        ws.apply(EditBlock {
            block: ids[0],
            content: "different".into(),
        })
        .unwrap();
        ws.add_files(ids[2], &[("kastalia-other.mp3".into(), b"ID3".to_vec())]).unwrap();
        fill.report.attachment = Some("first failure".into());
        let report = fill.attach(&mut ws, true, Some(&(ids[1], "typing".into())));
        assert_eq!((report.added, report.changed), (1, 3));
        assert_eq!(ws.read(|g| ids.map(|id| g.node(id).unwrap().children.len())), [0, 0, 1, 1]);
        let message = report.message("en-A");
        assert!(message.contains("1 card") && message.contains("first failure"));
        let failed = FillReport {
            attachment: Some("disk full".into()),
            ..FillReport::default()
        };
        assert!(failed.message("en-A").contains("disk full"));
    }

    #[gpui_kit::test]
    fn speech_defaults(cx: &mut gpui_kit::TestAppContext) {
        use super::{Speech, clip_key};
        use crate::app::{
            Caret,
            tests::{act, open},
        };
        use gpui_kit::component::WindowExt as _;
        let (window, outliner) = open(cx);
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                let page = this.workspace.today().unwrap();
                let block = this.workspace.read(|g| g.node(page).unwrap().children[0]);
                this.edit(block, Caret::End, window, cx);
                this.voice.key = Some(Some("test".into()));
                let services = this.voice_services().unwrap();
                this.voice.voices = ["en", "it"]
                    .map(|code| Voice {
                        id: format!("{code}-A"),
                        language: code.into(),
                        name: format!("{code}-A"),
                        gender: None,
                    })
                    .into();
                this.voice.languages = vec![Language {
                    code: "en".into(),
                    name: "English".into(),
                }];
                this.open_text_to_speech(window, cx);
                this.pick_language("it".into(), window, cx);
                window.close_dialog(cx);
                assert!(this.settings.speech.language.is_none());
                assert!(this.settings.speech.voices.is_empty());

                // An existing clip exercises the success path without a provider request.
                let speech = Speech {
                    language: "en".into(),
                    voice: "en-A".into(),
                    text: "hello".into(),
                    rate: this.settings.speech.rate,
                };
                let synth = services.synthesizer;
                let name = clip_key(&speech, synth.provider(), synth.format()).file_name(synth.format());
                this.workspace.add_files(block, &[(name, b"ID3".to_vec())]).unwrap();
                this.open_text_to_speech(window, cx);
                this.voice.text.update(cx, |input, cx| input.set_value("hello", window, cx));
                this.speak(window, cx);
            });
        });
        outliner.update(cx, |this, _| {
            assert_eq!(this.settings.speech.language.as_deref(), Some("en"));
            assert_eq!(this.settings.speech.voices["en"], "en-A");
        });
    }

    #[cfg(feature = "whisper")]
    #[test]
    fn recognition_languages_follow_the_provider() {
        let local = super::recognition_choices(true);
        assert_eq!(local[0].code, "auto");
        assert!(local.iter().any(|row| row.code == "it-IT"));
        let google = super::recognition_choices(false);
        assert!(!google.iter().any(|row| row.code == "auto"));
        for code in ["rw-RW", "st-ZA", "ss-Latn-ZA", "ts-ZA", "tn-Latn-ZA", "ve-ZA", "xh-ZA"] {
            assert!(google.iter().any(|row| row.code == code));
            assert!(!local.iter().any(|row| row.code == code));
        }
    }

    #[test]
    fn voices_read_without_their_language() {
        let voice = Voice {
            id: "ru-RU-Wavenet-A".into(),
            language: "ru-RU".into(),
            name: "ru-RU-Wavenet-A".into(),
            gender: Some("FEMALE".into()),
        };
        assert_eq!(voice_name(&voice), "Wavenet A · Female");
    }

    #[test]
    fn regional_codes_take_the_base_language_name() {
        let languages = vec![Language {
            code: "pt".into(),
            name: "Portuguese".into(),
        }];
        assert_eq!(language_name("pt-BR", &languages), "Portuguese (BR)");
        assert_eq!(language_name("pt", &languages), "Portuguese");
        assert_eq!(language_name("xx-YY", &languages), "xx-YY");
    }

    #[test]
    fn block_markup_reads_as_plain_text() {
        assert_eq!(plain("*душа*  is [[soul]]"), "душа is soul");
    }

    #[test]
    fn errors_say_what_to_enable() {
        assert!(explain(&Error::ApiNotEnabled(String::new()), Mode::Speak).contains("Cloud Text-to-Speech API"));
        assert!(explain(&Error::ApiNotEnabled(String::new()), Mode::Translate).contains("Cloud Translation API"));
    }

    #[test]
    fn choices_are_found_by_name_and_keep_their_code() {
        let choice = Choice {
            code: "ru".into(),
            name: "Russian".into(),
        };
        assert_eq!(choice.title(), "Russian");
        assert_eq!(choice.value(), "ru");
    }
}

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
//
// `models` holds the models on this device, `listen` Speech to Text and Dictate, `fill` Fill Missing Audio.

/* === Modules === */

mod fill;
mod listen;
mod models;

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::num::NonZeroUsize;
use std::ops::Range;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::setting::{SettingGroup, SettingPage};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// Local Imports
use self::listen::{Listening, recognition_choices};
use self::models::{Models, TRANSLATION_LANGUAGES, model_row, transfer, translation_models};
use crate::app::Outliner;
use crate::components::{h_stack, label, v_stack};
use crate::dialog::{Confirm, Form};
use crate::settings::LanguagePair;
use crate::settings_dialog::{Page, Pick, Row, dropdown, page};
use crate::theme::ui;
use kastalia_domain::NodeId;
use kastalia_runtime::workspace::WorkspaceSession;
use kastalia_voice::{
    Error, GoogleRecognize, GoogleSpeech, GoogleTranslate, Language, Passage, Recognizer, Speaker, Speech, Synthesizer, Translations,
    Translator, Voice, clip_key,
};

/* === Constants === */

/// Where the Google Cloud API key is kept in the keychain.
const KEY: &str = "google-cloud-api-key";

/// The default provider for recognition and translation.
const GOOGLE: &str = "google";

const LOCAL: &str = "local";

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

/* === Macros === */

gpui_kit::actions!(kastalia, [TextToSpeech, Translate, FillMissingAudio, SpeechToText, Dictate]);

/* === Type Aliases === */

type Choices = SelectState<SearchableVec<Choice>>;

/* === Structs === */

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
    /// Whether Google may receive text without asking first: false after a failed settings save,
    /// which may have lost a switch away from Google.
    google_confirmed: bool,

    /// The saved API key, read from the keychain once: `None` until then.
    key: Option<Option<String>>,

    /// Counts requests, so only the answer to the latest one is shown.
    generation: u64,

    /// The speech and translation models on this device.
    models: Entity<Models>,

    listening: Listening,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Speak,
    Translate,
    Listen,
}

/* === Traits === */

/* === Implementations === */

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
        cx.on_app_quit(|this, _| {
            this.voice.listening.session.cancel();
            async {}
        })
        .detach();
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
            voices: Vec::new(),
            languages: Vec::new(),
            result: None,
            detected: None,
            error: None,
            busy: false,
            target: None,
            translation: Weak::new(),
            translated: None,
            google_confirmed: true,
            key: None,
            generation: 0,
            models: cx.new(|_| Models::new(kastalia_voice::Models::new(crate::settings::cache_dir().join("models")))),
            listening: Listening::default(),
        };
        (form, subscriptions)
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
        if self.settings.speech.translator.as_deref() == Some(LOCAL) {
            let check = self.voice.models.update(cx, |models, cx| models.scan(cx));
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
            if self.selected_model().is_some() {
                return false;
            }
            self.inform("Choose a speech provider in Settings > Speech and Translation first.");
            cx.notify();
            return true;
        }
        if mode == Mode::Translate && !self.google_translation() {
            if self.settings.speech.translator.as_deref() == Some(LOCAL) {
                if !self.voice.models.read(cx).languages(None).is_empty() {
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

    fn translator(&mut self, cx: &mut Context<Self>) -> Option<Arc<Translations>> {
        if self.google_translation() {
            return self.voice_services().map(|services| services.translator);
        }
        if self.settings.speech.translator.as_deref() == Some(LOCAL) {
            return Some(self.voice.models.update(cx, |models, _| models.translator()));
        }
        None
    }

    fn selected_model(&self) -> Option<&'static kastalia_voice::LocalModel> {
        let id = self.settings.speech.recognizer.as_deref()?.strip_prefix("whisper-")?;
        kastalia_voice::LOCAL_MODELS.iter().find(|model| model.id == id)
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
    fn fill_local_menus(&self, preferred: Option<&LanguagePair>, window: &mut Window, cx: &mut App) {
        let models = self.voice.models.read(cx);
        let sources = models.languages(None);
        let preferred = preferred.filter(|pair| pair.from.as_deref().is_some_and(|from| models.can_translate(from, &pair.to)));
        let from = preferred.and_then(|pair| pair.from.clone()).or_else(|| sources.first().map(|choice| choice.code.clone()));
        fill(&self.voice.from, sources, from.clone(), window, cx);
        if let Some(from) = from {
            self.fill_local_targets(&from, preferred.map(|pair| pair.to.as_str()), window, cx);
        }
    }

    fn fill_local_targets(&self, from: &str, preferred: Option<&str>, window: &mut Window, cx: &mut App) {
        let targets = self.voice.models.read(cx).languages(Some(from));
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
        if !self.google_translation() && !self.voice.models.read(cx).can_translate(&to, &from) {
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
        let Some(translator) = self.translator(cx) else { return };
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
                    .is_some_and(|node| node.content == target.content && !kastalia_domain::file_block::is_file_block(&node.content))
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
            nodes.find_map(|id| {
                let files = graph.node(id).map(kastalia_domain::file_block::files)?;
                files.into_iter().find(|file| file.name == name).map(|file| file.hash)
            })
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

    /// Looks again which models are on this device.
    pub(crate) fn refresh_models(&self, cx: &mut Context<Self>) {
        self.voice.models.update(cx, |models, cx| models.scan(cx)).detach();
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
            Ok(kastalia_registry::Saved::File) => self.inform("Saved the key in this device's secrets file."),
            Ok(kastalia_registry::Saved::Session) => {
                self.inform(format!("Saved the key until {} quits. No keychain is available.", crate::pack::label()))
            }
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
            Mode::Listen => h_stack().gap_2().child(select(&form.language, "Language Spoken")).child(self.listen_controls(outliner, cx)),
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
    let group = SettingGroup::new()
        .item(key.item())
        .item(rate.managed("speech.rate").item())
        .item(recognizer_row(entity).managed("speech.recognizer").item());
    let group = group.item(translator_row(entity).managed("speech.translator").item());
    let group = if entity.read(cx).settings.speech.translator.as_deref() == Some(LOCAL) {
        group.item(translation_models_row(entity).item())
    } else {
        group
    };
    page(Page::Voice.title()).group(group)
}

/* === Private Functions === */

fn cached_translator(translator: Arc<dyn Translator>) -> Arc<Translations> {
    Arc::new(Translations::new(translator, NonZeroUsize::new(REMEMBERED).expect("not zero")))
}

/// The Speech to Text row: Google or a local Whisper model, with its download.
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
            .when_some(this.selected_model(), |row, model| row.child(model_row(&this.voice.models, None, vec![model], &this.palette, cx)))
            .children(transfer(&this.voice.models, false, &this.palette, cx))
            .into_any_element()
    })
    .description("Google receives your audio and uses your API key. Whisper transcribes on this device after you download a model.")
    .keywords(["speech to text", "dictate", "transcribe", "whisper", "local", "offline", "model"])
}

fn translator_row(entity: &Entity<Outliner>) -> Row {
    let outliner = entity.downgrade();
    let options = [(GOOGLE, "Google"), (LOCAL, "On This Device")];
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
        let row = row.children(transfer(&this.voice.models, true, &this.palette, cx));
        row.into_any_element()
    })
    .description("Google receives your text and uses your API key. On-device translation keeps your text here and needs no key.")
    .keywords(["translate", "translation", "local", "offline", "model"])
}

fn translation_models_row(entity: &Entity<Outliner>) -> Row {
    let outliner = entity.downgrade();
    Row::new("Translation Models", move |_, cx| {
        let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
        let this = entity.read(cx);
        v_stack()
            .gap_3()
            .children(
                TRANSLATION_LANGUAGES
                    .map(|(code, name)| model_row(&this.voice.models, Some(name), translation_models(code), &this.palette, cx)),
            )
            .into_any_element()
    })
    .description("Download both directions between English and each language. Translation between other languages goes through English.")
    .keywords(["download", "offline", "local", "German", "Russian", "Chinese", "Italian", "French", "Spanish"])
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
                    assert!(this.translator(cx).is_none());
                    assert!(this.voice.services.is_none());
                }
                this.settings.speech.translator = Some("google".into());
                assert!(this.translator(cx).is_some());
            });
        });
    }

    mod translation {
        use super::super::{LOCAL, LanguagePair, Models, translation_models};
        use crate::app::{
            Caret,
            tests::{act, open},
        };
        use gpui_kit::component::WindowExt as _;
        use gpui_kit::test::TestWindowExt;
        use gpui_kit::{AppContext as _, TestAppContext};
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
                    this.voice.models.update(cx, |models, _| models.mark("opus-mt-en-de", true));
                    this.begin_translate(window, cx);
                    this.voice.text.update(cx, |input, cx| input.set_value("private", window, cx));
                    window.close_dialog(cx);
                    this.settings.speech.translator = Some("google".into());
                    let owner = cx.entity().downgrade();
                    crate::settings_dialog::open(window, cx, owner, None);
                });
            });
            act(window, cx, |window, cx| {
                assert!(window.has_active_dialog(cx));
                assert!(outliner.read(cx).voice.languages.is_empty());
                assert!(fake.unwrap().sent.lock().unwrap().is_empty());
            });
        }

        #[gpui_kit::test]
        fn failed_save_warns_and_requires_confirmation_before_google(cx: &mut TestAppContext) {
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
        fn missing_models_refuse_translation_without_a_key_dialog(cx: &mut TestAppContext) {
            let (window, outliner) = open(cx);
            let dir = tempfile::tempdir().unwrap();
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    let page = this.workspace.today().unwrap();
                    let block = this.workspace.read(|g| g.node(page).unwrap().children[0]);
                    this.edit(block, Caret::End, window, cx);
                    this.settings.speech.translator = Some(LOCAL.into());
                    this.voice.models = cx.new(|_| Models::new(kastalia_voice::Models::new(dir.path())));
                    this.voice.models.update(cx, |models, _| models.mark("opus-mt-en-de", true));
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
                let pair = kastalia_voice::TRANSLATION_PAIRS.iter().find(|p| p.model.id == id).unwrap();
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
                    this.voice.models = cx.new(|_| Models::new(kastalia_voice::Models::new(dir.path())));
                    this.remember_pair(pair("fr", "es"));
                    this.open_translate(window, cx);
                });
            });
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    assert!(window.has_active_dialog(cx));
                    assert!(this.voice.key.is_none());
                    assert!(this.voice.services.is_none());
                    let codes = |from| this.voice.models.read(cx).languages(from).into_iter().map(|choice| choice.code).collect::<Vec<_>>();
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
                    let translator = this.translator(cx).unwrap();
                    assert!(Arc::ptr_eq(&translator, &this.translator(cx).unwrap()));
                    assert!(this.voice.key.is_none());
                    window.close_dialog(cx);
                    this.voice.models.update(cx, |models, cx| models.remove_language("de", cx));
                });
            });
            outliner.read_with(cx, |this, cx| {
                let models = this.voice.models.read(cx);
                assert!(!models.has_translator());
                assert_eq!(models.is_installed("opus-mt-de-en"), Some(false));
                assert_eq!(models.is_installed("opus-mt-en-de"), Some(false));
                assert_eq!(models.is_installed("opus-mt-en-ru"), Some(true));
            });
            // The partially installed Russian pair offers both retry and removal.
            act(window, cx, |window, cx| {
                let owner = outliner.clone();
                window.open_dialog(cx, move |dialog, _, cx| {
                    use gpui_kit::ParentElement as _;
                    let this = owner.read(cx);
                    dialog.child(super::super::model_row(&this.voice.models, Some("Russian"), translation_models("ru"), &this.palette, cx))
                });
            });
            act(window, cx, |window, cx| {
                window.find("voice-model-opus-mt-en-ru");
                window.click("voice-model-remove-opus-mt-en-ru", cx);
            });
            outliner.read_with(cx, |this, cx| assert_eq!(this.voice.models.read(cx).is_installed("opus-mt-en-ru"), Some(false)));
        }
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

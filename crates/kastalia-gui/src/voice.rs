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
// caret, or in place of the selection. Both use Google Cloud with the person's own API key, kept in
// the system keychain.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::num::NonZeroUsize;
use std::ops::Range;
use std::rc::Rc;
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
use crate::app::Outliner;
use crate::components::{h_stack, label, v_stack};
use crate::dialog::{Confirm, Form};
use crate::settings::LanguagePair;
use crate::settings_dialog::{Pick, Row, dropdown, page};
use crate::theme::ui;
use kastalia_domain::NodeId;
use kastalia_voice::{
    Error, GoogleSpeech, GoogleTranslate, Language, Passage, Speaker, Speech, Synthesizer, Translations, Translator, Voice, clip_key,
};

/* === Constants === */

/// Where the Google Cloud API key is kept in the keychain.
const KEY: &str = "google-cloud-api-key";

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

/* === Macros === */

gpui_kit::actions!(kastalia, [TextToSpeech, Translate, FillMissingAudio]);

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

    /// The block the dialog was opened from, the range of its text the result replaces, and the
    /// text that range held then.
    target: Option<(NodeId, Range<usize>, String)>,

    /// The text the shown translation is of.
    translated: String,

    /// The saved API key, read from the keychain once: `None` until then.
    key: Option<Option<String>>,

    /// Counts requests, so only the answer to the latest one is shown.
    generation: u64,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Speak,
    Translate,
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
    pub fn new(window: &mut Window, cx: &mut Context<Outliner>) -> (Self, Vec<Subscription>) {
        let text = cx.new(|cx| InputState::new(window, cx).placeholder("A word or a sentence"));
        let api_key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Google Cloud API key"));
        let from = cx.new(|cx| SelectState::new(SearchableVec::new(Vec::<Choice>::new()), None, window, cx).searchable(true));
        let to = cx.new(|cx| SelectState::new(SearchableVec::new(Vec::<Choice>::new()), None, window, cx).searchable(true));
        let language = cx.new(|cx| SelectState::new(SearchableVec::new(Vec::<Choice>::new()), None, window, cx).searchable(true));
        let voice = cx.new(|cx| SelectState::new(SearchableVec::new(Vec::<Choice>::new()), None, window, cx).searchable(true));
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
            cx.subscribe_in(&voice, window, |this, _, event: &SelectEvent<SearchableVec<Choice>>, _, cx| {
                let SelectEvent::Confirm(Some(code)) = event else { return };
                this.pick_voice(code.clone(), cx);
            }),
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
            translated: String::new(),
            key: None,
            generation: 0,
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
        if self.refuse_voice(true, window, cx) {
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
        if self.refuse_voice(false, window, cx) {
            return;
        }
        let (text, target) = self.voice_target(false, cx);
        let start = !text.trim().is_empty();
        self.prepare_voice(Mode::Translate, text, target, window, cx);
        let (body, confirm, run) = (cx.entity().downgrade(), cx.entity().downgrade(), cx.entity().downgrade());
        Form::new("Translate", move |window, cx| {
            run.update(cx, |this, cx| this.insert_translation(window, cx)).ok();
        })
        .body(move |_, cx| body.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_voice(this.downgrade(), cx)))
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let form = &this.read(cx).voice;
            let current = form.text.read(cx).value().trim().to_owned();
            let ready = !form.busy
                && form.target.is_some()
                && form.translated == current
                && form.result.as_ref().is_some_and(|text| !text.is_empty());
            Some(Confirm::primary("Insert").enabled(ready))
        })
        .open(window, cx);
        self.voice.text.update(cx, |input, cx| input.focus(window, cx));
        if start {
            self.translate_now(window, cx);
        }
    }

    /// Refuses, saying why, when the graph is read-only or no key is saved; without a key it opens
    /// the dialog that asks for one.
    fn refuse_voice(&mut self, speak: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.read_only() {
            self.inform(if speak {
                "You can only read this graph, so you cannot add audio to it."
            } else {
                "You can only read this graph, so you cannot insert a translation."
            });
            cx.notify();
            return true;
        }
        if self.editing.is_none() {
            self.inform("Click into a block first, then run the command again.");
            cx.notify();
            return true;
        }
        if self.voice_services().is_none() {
            self.open_api_key(window, cx);
            return true;
        }
        false
    }

    /// The text a dialog starts with, and where its result goes: the selection, or for speech the
    /// whole block when nothing is selected.
    fn voice_target(&self, speak: bool, cx: &App) -> (String, Option<(NodeId, Range<usize>, String)>) {
        let Some(block) = self.editing else { return (String::new(), None) };
        let editor = self.editor.read(cx);
        let value = editor.value().to_string();
        let range = editor.selected_range();
        let selected = value.get(range.clone()).unwrap_or_default().to_owned();
        if !range.is_empty() {
            return (plain(&selected), Some((block, range, selected)));
        }
        let text = if speak { plain(&value) } else { String::new() };
        (text, Some((block, range.end..range.end, String::new())))
    }

    /// Fills the dialog for `mode`, and loads the provider's languages and voices the first time.
    fn prepare_voice(
        &mut self, mode: Mode, text: String, target: Option<(NodeId, Range<usize>, String)>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let form = &mut self.voice;
        form.mode = mode;
        form.target = target;
        (form.result, form.detected, form.error, form.busy) = (None, None, None, false);
        form.translated.clear();
        form.generation += 1;
        form.text.update(cx, |input, cx| input.set_value(text, window, cx));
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
        self.voice.busy = true;
        let key = services.key.clone();
        let lists = cx.background_spawn(async move {
            match mode {
                Mode::Speak => (Some(services.synthesizer.voices(None)), services.translator.languages("en").ok().map(Ok)),
                Mode::Translate => (services.synthesizer.voices(None).ok().map(Ok), Some(services.translator.languages("en"))),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let (voices, languages) = lists.await;
            this.update_in(cx, |this, window, cx| {
                // A List for an Older Key Is Dropped; the Dialog Asks Again.
                if this.voice.services.as_ref().is_none_or(|services| services.key != key) {
                    return;
                }
                this.voice.busy = false;
                match voices {
                    Some(Ok(voices)) => this.voice.voices = voices,
                    Some(Err(error)) if this.voice.mode == Mode::Speak => this.voice.error = Some(explain(&error, Mode::Speak)),
                    _ => {}
                }
                match languages {
                    Some(Ok(languages)) => this.voice.languages = languages,
                    Some(Err(error)) if this.voice.mode == Mode::Translate => this.voice.error = Some(explain(&error, Mode::Translate)),
                    _ => {}
                }
                this.fill_voice_menus(window, cx);
                this.translate_now(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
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

    fn pick_from(&mut self, code: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let to = self.pair(cx).to;
        self.remember_pair(LanguagePair { from: code, to });
        self.translate_now(window, cx);
    }

    fn pick_to(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        let from = self.pair(cx).from;
        self.remember_pair(LanguagePair { from, to: code });
        self.translate_now(window, cx);
    }

    fn pick_language(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.speech.language = Some(code.clone());
        self.save_settings();
        self.fill_voices(Some(&code), window, cx);
        cx.notify();
    }

    fn pick_voice(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(language) = VoiceForm::chosen(&self.voice.language, cx) {
            self.settings.speech.voices.insert(language, id);
            self.save_settings();
        }
        cx.notify();
    }

    /// Remembers the languages for this graph, on this device.
    fn remember_pair(&mut self, pair: LanguagePair) {
        self.settings.translate.insert(self.graph_name.clone(), pair);
        self.save_settings();
    }

    /// Swaps the languages, and puts the translation in place of the text.
    fn swap_languages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pair = self.pair(cx);
        let Some(from) = pair.from.or_else(|| self.voice.detected.clone()) else { return };
        let to = pair.to;
        let (from_select, to_select) = (self.voice.from.clone(), self.voice.to.clone());
        from_select.update(cx, |select, cx| select.set_selected_value(&to, window, cx));
        to_select.update(cx, |select, cx| select.set_selected_value(&from, window, cx));
        self.remember_pair(LanguagePair { from: Some(to), to: from });
        // The Translation Becomes the Text Only While It Is of the Text Shown.
        let current = self.voice.text.read(cx).value().trim().to_owned();
        if let Some(result) = self.voice.result.take().filter(|_| self.voice.translated == current) {
            self.voice.text.update(cx, |input, cx| input.set_value(result, window, cx));
        }
        self.voice.detected = None;
        self.translate_now(window, cx);
    }

    /* --- Translating --- */

    pub(crate) fn on_voice_text(&mut self, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(event, InputEvent::Change) || self.voice.mode != Mode::Translate || !window.has_active_dialog(cx) {
            return;
        }
        self.voice.generation += 1;
        let generation = self.voice.generation;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update_in(cx, |this, window, cx| {
                if this.voice.generation == generation {
                    this.translate_now(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Translates the text now, showing only the answer to the latest request.
    fn translate_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Nothing Is Sent Once the Dialog Is Closed.
        if self.voice.mode != Mode::Translate || !window.has_active_dialog(cx) {
            return;
        }
        let Some(services) = self.voice_services() else { return };
        let text = self.voice.text.read(cx).value().trim().to_owned();
        self.voice.generation += 1;
        let generation = self.voice.generation;
        if text.is_empty() {
            (self.voice.result, self.voice.detected, self.voice.error, self.voice.busy) = (None, None, None, false);
            return cx.notify();
        }
        let LanguagePair { from, to } = self.pair(cx);
        let passage = Passage { text: text.clone(), from, to };
        self.voice.busy = true;
        cx.notify();
        let translating = cx.background_spawn(async move { services.translator.translate(&passage) });
        cx.spawn(async move |this, cx| {
            let translated = translating.await;
            this.update(cx, |this, cx| {
                if this.voice.generation != generation {
                    return;
                }
                this.voice.busy = false;
                match translated {
                    Ok(translation) => {
                        (this.voice.result, this.voice.detected, this.voice.error) = (Some(translation.text), translation.detected, None);
                        this.voice.translated = text;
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
        let (Some(text), Some((block, range, original))) = (self.voice.result.clone(), self.voice.target.clone()) else { return };
        let exists = self.workspace.read(|graph| graph.node(block).is_some());
        if exists && self.editing != Some(block) {
            self.edit(block, crate::app::Caret::At(range.start), window, cx);
        }
        // The Text Must Still Read as It Did, or the Range Would Land on Other Words.
        let unchanged = self.editing == Some(block) && self.editor.read(cx).value().get(range.clone()) == Some(original.as_str());
        if !unchanged {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.inform("The block changed, so the translation was copied instead. Paste it where it belongs.");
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
        let (Some(services), Some((block, ..))) = (self.voice_services(), self.voice.target.clone()) else { return };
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
            self.inform("Choose a language and voice in Text to Speech first. Fill Missing Audio speaks with them.");
            return cx.notify();
        };
        let rate = speech.rate;
        // The Block Being Typed In Is Usually the Card to Speak, so Its Text Reaches the Graph First.
        if !self.commit_text(window, cx) {
            return cx.notify();
        }
        let speaking = format!("{language}, voice {}", voice.strip_prefix(language.as_str()).unwrap_or(&voice).trim_start_matches('-'));
        let blocks: Vec<(NodeId, String)> = self.workspace.read(|graph| {
            let has_clip = |id: &NodeId| graph.node(*id).is_some_and(|node| node.files.iter().any(is_clip));
            graph
                .subtree(page)
                .into_iter()
                .filter_map(|id| {
                    let node = graph.node(id)?;
                    let spoken = has_clip(&id) || node.children.iter().any(has_clip);
                    (!spoken && node.content.contains('#')).then(|| (id, node.content.clone()))
                })
                .collect()
        });
        if blocks.is_empty() {
            self.inform("No cards on this page need audio.");
            return cx.notify();
        }
        self.inform(format!("Filling missing audio in {speaking}…"));
        cx.notify();
        let evaluator = self.snippets.evaluator();
        let filling = cx.background_spawn(async move {
            let contents: Vec<String> = blocks.iter().map(|(_, content)| content.clone()).collect();
            let format = services.synthesizer.format();
            let mut made = Vec::new();
            let mut problem = None;
            for ((block, _), spoken) in blocks.iter().zip(evaluator.speech(&contents, Duration::from_secs(60))) {
                let text = match spoken {
                    Ok(Some(text)) => text,
                    Ok(None) => continue,
                    Err(error) => {
                        problem.get_or_insert(error);
                        continue;
                    }
                };
                if made.len() == FILL_LIMIT {
                    break;
                }
                let speech = Speech {
                    text,
                    language: language.clone(),
                    voice: voice.clone(),
                    rate,
                };
                let name = clip_key(&speech, services.synthesizer.provider(), format).file_name(format);
                match services.speaker.speak(&speech) {
                    Ok(clip) => made.push((*block, name, clip.audio.bytes, clip.cached)),
                    Err(error) => {
                        problem = Some(explain(&error, Mode::Speak));
                        break;
                    }
                }
            }
            (made, problem)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (made, problem) = filling.await;
            this.update(cx, |this, cx| {
                if this.read_only() {
                    this.inform("You can only read this graph now, so no audio was added.");
                    return cx.notify();
                }
                let (mut added, mut reused) = (0, 0);
                for (block, name, bytes, cached) in made {
                    // A Block Deleted or Given a Clip While Speaking Is Left as It Is.
                    let open = this.workspace.read(|graph| {
                        graph.node(block).is_some_and(|node| {
                            !node.files.iter().any(is_clip)
                                && !node
                                    .children
                                    .iter()
                                    .any(|child| graph.node(*child).is_some_and(|child| child.files.iter().any(is_clip)))
                        })
                    });
                    if !open {
                        continue;
                    }
                    let result = this.workspace.add_files(block, &[(name, bytes)]);
                    if this.report(result).is_none() {
                        break;
                    }
                    added += 1;
                    reused += usize::from(cached);
                }
                let message = match (added, problem) {
                    (0, Some(problem)) => problem,
                    (0, None) => "No cards on this page need audio.".to_owned(),
                    (added, problem) => {
                        let cards = if added == 1 { "1 card".to_owned() } else { format!("{added} cards") };
                        let reused = if reused > 0 { format!(", {reused} already made") } else { String::new() };
                        let problem = problem.map(|problem| format!(" Some were skipped: {problem}")).unwrap_or_default();
                        format!("Added audio in {speaking} to {cards}{reused}.{problem}")
                    }
                };
                this.inform(message);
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
        let cache = crate::settings::cache_dir().join("speech");
        let services = Services {
            speaker: Arc::new(Speaker::new(synthesizer.clone(), Some(cache))),
            translator: Arc::new(Translations::new(translator, NonZeroUsize::new(REMEMBERED).expect("not zero"))),
            synthesizer,
            key,
        };
        (self.voice.voices, self.voice.languages) = (Vec::new(), Vec::new());
        self.voice.services = Some(services.clone());
        Some(services)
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
                    "Text to Speech and Translate use Google Cloud with your own key. Enable the Cloud Text-to-Speech API and the \
                     Cloud Translation API in its project. Only the text you speak or translate is sent to Google.",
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
        let select = |state: &Entity<Choices>, placeholder: &'static str| {
            div().w(ui(SELECT_WIDTH)).child(Select::new(state).small().placeholder(placeholder).menu_max_h(ui(320.)))
        };
        let menus = match form.mode {
            Mode::Speak => h_stack().gap_2().child(select(&form.language, "Language")).child(select(&form.voice, "Voice")),
            Mode::Translate => {
                let can_swap = VoiceForm::chosen(&form.from, cx).is_some_and(|code| !code.is_empty()) || form.detected.is_some();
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
        let working = (form.mode == Mode::Speak && form.busy).then(|| div().text_size(ui(13.)).text_color(palette.muted).child("Working…"));
        v_stack()
            .gap_3()
            .text_size(ui(14.))
            .child(menus)
            .child(Input::new(&form.text).small())
            .children(translation)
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
        .description("Text to Speech and Translate use Google Cloud with this key, kept in the system keychain.")
        .keywords(["google", "api key", "text to speech", "tts", "translate", "voice"])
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
    page("Speech and Translation").group(SettingGroup::new().item(key.item()).item(rate.item()))
}

/* === Private Functions === */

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

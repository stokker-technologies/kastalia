/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Spell checking in the block editor. The block being edited underlines the words none of the
// chosen languages knows; code, math, diagrams, fenced blocks and Typst calls are never checked.
// Right-clicking a flagged word offers its guesses, Add to Dictionary and Fix All Spelling in
// Block; with Correct While Typing on, a finished word one letter off is fixed at once.
//
// Dictionaries live in the `dictionaries` folder beside the settings: English (United States) ships
// with the app, other languages download into it when first chosen, and the personal word list is
// `personal.txt` there. Loading happens away from the main thread; until it ends nothing is
// underlined.

/* === Imports === */

// Standard Library Imports
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{CorrectSpelling, LearnSpelling, SpellChecker, TextareaState, default_context_menu};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::setting::{SettingGroup, SettingPage};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kastalia_spell::{Personal, Speller, catalog};

// Local Imports
use crate::app::Outliner;
use crate::components::{Column, Table, TableRow, h_stack, v_stack};
use crate::settings_dialog::{Page, Row, page, switch};
use crate::theme::{Palette, ui};

/* === Constants === */

/// The folder beside the settings that holds the dictionaries and the personal word list.
const DICTIONARIES: &str = "dictionaries";

/// The personal word list, in the dictionaries folder.
const PERSONAL: &str = "personal.txt";

/// The height of a row of the languages table.
const LANGUAGE_ROW: f32 = 36.;

/// What a new personal word list starts with.
const PERSONAL_HEADER: &str = "# Words Kastalia accepts in every language, one per line. Lines starting with # are ignored.\n";

/* === Actions === */

gpui_kit::actions!(kastalia, [FixSpelling]);

/* === Structs === */

/// The loaded dictionaries, and how loading them went.
#[derive(Default)]
pub struct SpellState {
    pub(crate) speller: Option<Arc<Speller>>,

    /// Whether dictionaries are being read or downloaded.
    pub(crate) loading: bool,

    /// Why a chosen language is not checked, when one is not.
    pub(crate) problem: Option<SharedString>,

    /// Counts loads, so only the latest one's dictionaries are used.
    generation: u64,
}

/// The editor's view of the speller.
struct EditorChecker(Arc<Speller>);

/* === Implementations === */

impl SpellChecker for EditorChecker {
    fn misspelled_words(&self, text: &str, _: &App) -> Vec<Range<usize>> {
        self.0.misspelled(text)
    }

    fn guesses(&self, word: &str, _: &App) -> Vec<SharedString> {
        self.0.guesses(word).into_iter().map(SharedString::from).collect()
    }

    fn learn(&self, word: &str, _: &mut App) {
        self.0.personal().add(word);
    }
}

impl Outliner {
    /// The folder the dictionaries are kept in, when the app keeps settings.
    pub(crate) fn dictionaries_folder(&self) -> Option<PathBuf> {
        self.config_dir.as_ref().map(|dir| dir.join(DICTIONARIES))
    }

    /// Reads the chosen languages' dictionaries, downloading the missing ones, then checks the
    /// editor's spelling with them. With spell checking off, the editor checks nothing.
    pub(crate) fn load_spelling(&mut self, cx: &mut Context<Self>) {
        self.spelling.generation += 1;
        let generation = self.spelling.generation;
        let folder = self.dictionaries_folder().filter(|_| self.settings.spelling.enabled);
        let Some(folder) = folder else {
            self.spelling.speller = None;
            self.spelling.loading = false;
            self.spelling.problem = None;
            self.apply_spelling(cx);
            return cx.notify();
        };
        self.spelling.loading = true;
        let languages = self.settings.spelling.languages.clone();
        let loading = cx.background_spawn(async move {
            let personal = Personal::open(folder.join(PERSONAL));
            kastalia_spell::load(&languages, &folder, personal)
        });
        cx.spawn(async move |this, cx| {
            let (speller, errors) = loading.await;
            this.update(cx, |this, cx| {
                if this.spelling.generation != generation {
                    return;
                }
                for error in &errors {
                    tracing::warn!("spell checking: {error}");
                }
                this.spelling.loading = false;
                this.spelling.problem = errors.first().map(|error| SharedString::from(error.to_string()));
                if let Some(problem) = this.spelling.problem.clone() {
                    this.status = Some(problem);
                }
                // The Order May Have Changed While the Dictionaries Were Read.
                speller.prioritize(&this.settings.spelling.languages);
                this.spelling.speller = Some(Arc::new(speller));
                this.apply_spelling(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Hands the loaded speller to the editor, or takes it away.
    fn apply_spelling(&self, cx: &mut Context<Self>) {
        let checker = self.spelling.speller.clone().map(|speller| Rc::new(EditorChecker(speller)) as Rc<dyn SpellChecker>);
        self.editor.update(cx, |editor, cx| editor.set_spell_checker(checker, cx));
    }

    pub(crate) fn set_spell_checking(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.spelling.enabled = on;
        self.save_settings();
        self.load_spelling(cx);
    }

    pub(crate) fn set_autocorrect(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.spelling.autocorrect = on;
        self.save_settings();
        cx.notify();
    }

    /// Checks `code` too, downloading its dictionary when it is not here yet.
    pub(crate) fn add_spelling_language(&mut self, code: &str, cx: &mut Context<Self>) {
        if self.settings.spelling.languages.iter().any(|known| known == code) {
            return;
        }
        self.settings.spelling.languages.push(code.to_owned());
        self.save_settings();
        self.load_spelling(cx);
    }

    /// Stops checking `code`. Its dictionary stays downloaded.
    pub(crate) fn remove_spelling_language(&mut self, code: &str, cx: &mut Context<Self>) {
        self.settings.spelling.languages.retain(|known| known != code);
        self.save_settings();
        self.load_spelling(cx);
    }

    /// Moves `code` one place up the order of priority, or down it, which decides whose suggestions
    /// come first. The dictionaries stay loaded.
    pub(crate) fn move_spelling_language(&mut self, code: &str, up: bool, cx: &mut Context<Self>) {
        let languages = &mut self.settings.spelling.languages;
        let Some(from) = languages.iter().position(|known| known == code) else { return };
        let to = if up { from.checked_sub(1) } else { Some(from + 1).filter(|to| *to < languages.len()) };
        let Some(to) = to else { return };
        languages.swap(from, to);
        if let Some(speller) = &self.spelling.speller {
            speller.prioritize(languages);
        }
        self.save_settings();
        cx.notify();
    }

    pub(crate) fn reset_spelling_languages(&mut self, cx: &mut Context<Self>) {
        self.settings.spelling.languages = crate::settings::Spelling::default().languages;
        self.save_settings();
        self.load_spelling(cx);
    }

    /// Opens the personal word list in the system's text editor, creating it first if need be.
    pub(crate) fn open_personal_dictionary(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.dictionaries_folder().map(|folder| folder.join(PERSONAL)) else { return };
        if !path.exists() {
            let created = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, PERSONAL_HEADER));
            if let Err(error) = created {
                self.status = Some(format!("Cannot create {}: {error}", path.display()).into());
                return cx.notify();
            }
        }
        let shown = path.display().to_string();
        Self::open_path(path, crate::system::open, cx, move |this, opened, cx| {
            if !matches!(opened, crate::system::Opening::Done) {
                this.status = Some(format!("The system could not open {shown}.").into());
                cx.notify();
            }
        });
    }

    /// Replaces the misspelled word just finished at the caret by its best guess, when Correct
    /// While Typing is on and that guess is one letter away.
    pub(crate) fn autocorrect_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings.spelling.autocorrect {
            return;
        }
        let Some(speller) = self.spelling.speller.clone() else { return };
        let (value, cursor, selected) = {
            let editor = self.editor.read(cx);
            (editor.value().to_string(), editor.cursor().min(editor.value().len()), !editor.selected_range().is_empty())
        };
        if selected || value.len() <= self.typed_len || !value.is_char_boundary(cursor) {
            return;
        }
        let Some((range, fixed)) = speller.autocorrect(&value, cursor) else { return };
        let caret = cursor - range.len() + fixed.len();
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(range, cx);
            editor.replace(fixed, window, cx);
            editor.set_selected_range(caret..caret, cx);
        });
    }

    /// Replaces every misspelled word of the block being edited by its best guess.
    pub(crate) fn fix_spelling(&mut self, _: &FixSpelling, window: &mut Window, cx: &mut Context<Self>) {
        let Some(speller) = self.spelling.speller.clone() else { return };
        let (value, cursor) = {
            let editor = self.editor.read(cx);
            (editor.value().to_string(), editor.cursor())
        };
        match speller.fix_all(&value) {
            Some(fixed) => {
                let mut caret = cursor.min(fixed.len());
                while !fixed.is_char_boundary(caret) {
                    caret -= 1;
                }
                self.replace_text(&value, fixed, caret..caret, window, cx);
            }
            None => self.inform("No misspelled words in this block"),
        }
    }
}

/* === Public Functions === */

/// The editor's right-click menu: on a misspelled word, its guesses, Add to Dictionary and Fix All
/// Spelling in Block, then the usual editing items.
pub fn context_menu(menu: NativeMenu, editor: &Entity<TextareaState>, cx: &App) -> NativeMenu {
    let editor = editor.read(cx);
    let mut menu = menu;
    if let Some(misspelling) = editor.context_menu_misspelling(cx) {
        if misspelling.guesses.is_empty() {
            menu = menu.menu_with_disabled("No Suggestions", true, Box::new(LearnSpelling));
        }
        for guess in misspelling.guesses {
            menu = menu.menu(guess.clone(), Box::new(CorrectSpelling { replacement: guess }));
        }
        menu = menu
            .separator()
            .menu(format!("Add \u{201c}{}\u{201d} to Dictionary", misspelling.word), Box::new(LearnSpelling))
            .menu("Fix All Spelling in Block", Box::new(FixSpelling))
            .separator();
    }
    default_context_menu(menu, editor.context_menu_capabilities())
}

/// Settings > Spelling: whether spelling is checked, in which languages, whether it corrects while
/// typing, and the personal word list.
pub fn settings_page(entity: &Entity<Outliner>) -> SettingPage {
    let check = Row::new(
        "Check Spelling",
        switch(
            entity,
            "check-spelling",
            |this| this.settings.spelling.enabled,
            |this, cx| this.set_spell_checking(!this.settings.spelling.enabled, cx),
        ),
    )
    .description("Underline misspelled words in the block being edited. Code, math, diagrams and Typst calls are never checked.")
    .keywords(["spell", "spelling", "dictionary", "typo"])
    .resets(reader(entity, |this| !this.settings.spelling.enabled), writer(entity, |this, cx| this.set_spell_checking(true, cx)));
    let languages = {
        let outliner = entity.downgrade();
        Row::new("Languages", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            languages(&entity, cx).into_any_element()
        })
        .description("Words are checked in all of these at once, and suggestions from the language at the top come first. English (United States) comes with Kastalia; other languages download once, each under its own licence.")
        .below()
        .keywords(["language", "dictionary", "hunspell", "english", "german", "italian", "french", "priority", "order"])
        .resets(
            reader(entity, |this| this.settings.spelling.languages != crate::settings::Spelling::default().languages),
            writer(entity, |this, cx| this.reset_spelling_languages(cx)),
        )
    };
    let autocorrect = Row::new(
        "Correct While Typing",
        switch(
            entity,
            "autocorrect",
            |this| this.settings.spelling.autocorrect,
            |this, cx| this.set_autocorrect(!this.settings.spelling.autocorrect, cx),
        ),
    )
    .description("A finished word whose best suggestion is one letter away is replaced at once. Undo puts it back.")
    .keywords(["autocorrect", "autofix", "fix"])
    .resets(reader(entity, |this| this.settings.spelling.autocorrect), writer(entity, |this, cx| this.set_autocorrect(false, cx)));
    let personal = {
        let outliner = entity.downgrade();
        Row::new("Personal Dictionary", move |_, _| {
            let outliner = outliner.clone();
            Button::new("open-personal-dictionary").label("Open File").small().outline().on_click(move |_, _, cx| {
                outliner.update(cx, |this, cx| this.open_personal_dictionary(cx)).ok();
            })
        })
        .description("Words added with Add to Dictionary, one per line. Edit the file to remove one.")
        .keywords(["custom words", "word list", "ignore"])
    };
    page(Page::Spelling.title())
        .group(SettingGroup::new().item(check.managed("spelling.enabled").item()).item(languages.managed("spelling.languages").item()))
        .group(SettingGroup::new().title("Corrections").item(autocorrect.managed("spelling.autocorrect").item()).item(personal.item()))
}

/* === Private Functions === */

/// The chosen languages in order of priority, each with arrows that move it and a button that
/// removes it, over a menu that adds another.
fn languages(entity: &Entity<Outliner>, cx: &App) -> impl IntoElement {
    let this = entity.read(cx);
    let palette = Palette::get(cx);
    let chosen = this.settings.spelling.languages.clone();
    let folder = this.dictionaries_folder();
    let mut choices: Vec<(String, String)> = catalog::LANGUAGES
        .iter()
        .map(|language| (language.code.to_owned(), language.name.to_owned()))
        .chain(folder.iter().flat_map(|folder| catalog::added(folder)).map(|code| (code.clone(), code)))
        .filter(|(code, _)| !chosen.contains(code))
        .collect();
    choices.sort_by(|(_, left), (_, right)| left.cmp(right));
    let outliner = entity.downgrade();
    let columns = vec![Column::new("Priority").width(72.), Column::new("Language"), Column::new("").width(96.).end()];
    let count = chosen.len();
    let table = Table::new("spelling-languages", columns, count, LANGUAGE_ROW, move |range, _, _| {
        range
            .map(|index| {
                let code = &chosen[index];
                let tool = |name: &str, icon: &str, tooltip: &'static str| {
                    Button::new(SharedString::from(format!("{name}-language-{code}")))
                        .icon(Icon::empty().path(format!("icons/{icon}.svg")))
                        .ghost()
                        .xsmall()
                        .tooltip(tooltip)
                };
                let shift = |up: bool| {
                    let (outliner, code) = (outliner.clone(), code.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        outliner.update(cx, |this, cx| this.move_spelling_language(&code, up, cx)).ok();
                    }
                };
                let remove = {
                    let (outliner, code) = (outliner.clone(), code.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        outliner.update(cx, |this, cx| this.remove_spelling_language(&code, cx)).ok();
                    }
                };
                TableRow::new(SharedString::from(format!("language-{code}")))
                    .cell(div().text_size(ui(13.)).text_color(palette.muted).child((index + 1).to_string()))
                    .cell(div().min_w_0().truncate().text_size(ui(13.)).text_color(palette.ink).child(catalog::name(code)))
                    .cell(
                        h_stack()
                            .gap_1()
                            .child(tool("raise", "arrow-up", "Move Up").disabled(index == 0).on_click(shift(true)))
                            .child(tool("lower", "arrow-down", "Move Down").disabled(index + 1 == count).on_click(shift(false)))
                            .child(tool("remove", "x", "Remove Language").on_click(remove)),
                    )
            })
            .collect()
    })
    .empty("No languages, so nothing is checked.");
    let outliner = entity.downgrade();
    let add = Button::new("add-language").label("Add Language").small().outline().dropdown_caret(true).dropdown_menu_with_anchor(
        Anchor::TopLeft,
        move |menu, _, _| {
            choices.iter().fold(menu.scrollable(true).max_h(px(360.)), |menu, (code, name)| {
                let (outliner, code) = (outliner.clone(), code.clone());
                menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                    outliner.update(cx, |this, cx| this.add_spelling_language(&code, cx)).ok();
                }))
            })
        },
    );
    let status = if this.spelling.loading {
        Some(("Loading dictionaries\u{2026}".into(), palette.muted))
    } else {
        this.spelling.problem.clone().map(|problem| (problem, palette.danger))
    };
    v_stack().w_full().gap_3().child(table).child(
        h_stack().w_full().gap_3().child(div().flex_shrink_0().child(add)).when_some(
            status,
            |this, (text, color): (SharedString, Hsla)| {
                this.child(div().flex_1().min_w_0().text_size(ui(12.)).text_color(color).child(text))
            },
        ),
    )
}

/// Reads one setting of the outliner, or false once it is gone.
fn reader(entity: &Entity<Outliner>, read: impl Fn(&Outliner) -> bool + 'static) -> impl Fn(&App) -> bool + 'static {
    let outliner = entity.downgrade();
    move |cx| outliner.upgrade().is_some_and(|entity| read(entity.read(cx)))
}

/// Runs `run` on the outliner, if it is still open.
fn writer(
    entity: &Entity<Outliner>, run: impl Fn(&mut Outliner, &mut Context<Outliner>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let outliner = entity.downgrade();
    move |_, cx| {
        outliner.update(cx, |this, cx| run(this, cx)).ok();
    }
}

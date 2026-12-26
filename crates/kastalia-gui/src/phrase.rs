/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Keep Your Recovery Phrase: shows an account's 12 words once and makes sure they were kept. Saving
// or printing them is enough; otherwise the person types two of them back. Making an account, a new
// phrase and a new account key after a lost device all end with it.

/* === Imports === */

// Standard Library Imports
use std::path::Path;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use kastalia_crypto::phrase::RecoveryPhrase;

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, v_stack};
use crate::theme::{mono_family, ui};

/* === Constants === */

/// How many words a phrase has, and in how many columns they are shown.
const WORDS: usize = 12;
const COLUMNS: usize = 3;

/* === Structs === */

/// The phrase being shown.
pub(crate) struct Keep {
    phrase: Arc<RecoveryPhrase>,

    /// The server it is for.
    url: String,

    /// The two words to type back, counted from 0, and where they are typed.
    asked: (usize, usize),
    typed: Entity<InputState>,

    /// Whether the words were saved or sent to the printer.
    kept: bool,

    /// Whether the person types a phrase they have already, and where.
    own: bool,
    words: Entity<InputState>,

    /// Whether a phrase of their own may take this one's place.
    replaceable: bool,
    printing: bool,
    error: Option<String>,
}

/* === Implementations === */

impl Keep {
    /// A new phrase for the server at `url`. With `replaceable`, the person may use one they have
    /// already instead.
    pub(crate) fn new(url: &str, replaceable: bool, window: &mut Window, cx: &mut App) -> Result<Self, String> {
        let asked = asked();
        let placeholder = format!("Words {} and {}", asked.0 + 1, asked.1 + 1);
        let phrase = Arc::new(RecoveryPhrase::generate().map_err(|error| error.to_string())?);
        let typed = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        // The Next Thing to Do, and Where the Keys of the Step Before Would Be Lost.
        typed.update(cx, |input, cx| input.focus(window, cx));
        Ok(Self {
            phrase,
            url: url.to_owned(),
            asked,
            typed,
            kept: false,
            own: false,
            words: words_field(window, cx),
            replaceable,
            printing: false,
            error: None,
        })
    }

    /// The phrase, once it is certain that the person has it.
    pub(crate) fn phrase(&self, cx: &App) -> Option<Arc<RecoveryPhrase>> {
        if self.own {
            return RecoveryPhrase::parse(&self.words.read(cx).value()).ok().map(Arc::new);
        }
        (self.kept || is_right(&self.phrase.words(), self.asked, &self.typed.read(cx).value())).then(|| Arc::clone(&self.phrase))
    }
}

impl Outliner {
    /// The words, the ways to keep them and the two to type back.
    pub(crate) fn render_keep(&self, outliner: WeakEntity<Self>) -> AnyElement {
        let palette = self.palette;
        let Some(keep) = &self.keep else { return div().into_any_element() };
        let note = |text: &str| div().text_size(ui(13.)).text_color(palette.muted).child(text.to_owned());
        let button = |id: &'static str, text: &'static str, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let outliner = outliner.clone();
            Button::new(id).label(text).small().outline().on_click(move |_, window, cx| {
                outliner.update(cx, |this, cx| run(this, window, cx)).ok();
            })
        };
        let error = keep.error.clone().map(|error| div().text_size(ui(13.)).text_color(palette.danger).child(error));
        if keep.own {
            return v_stack()
                .gap_2()
                .text_size(ui(14.))
                .child(div().child("Type the 12 words you use on another server. No server can tell that they are the same."))
                .child(Input::new(&keep.words).mask_toggle().small())
                .child(h_stack().child(button("phrase-new", "Use a New Phrase", |this, _, cx| this.use_own_phrase(false, cx))))
                .children(error)
                .into_any_element();
        }
        let words = keep.phrase.words();
        let words: Vec<&str> = words.split(' ').collect();
        let rows = words.len().div_ceil(COLUMNS);
        let word = |index: usize, word: &str| {
            h_stack()
                .flex_1()
                .gap_2()
                .child(div().w(ui(18.)).text_size(ui(12.)).text_color(palette.faint).child(format!("{}", index + 1)))
                .child(div().font_family(mono_family()).child(word.to_owned()))
        };
        // Numbered Down the Columns, as People Copy a List.
        let grid = v_stack().gap_1().p_3().rounded_md().border_1().border_color(palette.rule).children((0..rows).map(|row| {
            h_stack().w_full().children((0..COLUMNS).map(|column| {
                let index = column * rows + row;
                word(index, words.get(index).copied().unwrap_or_default())
            }))
        }));
        let after = match keep.kept {
            true => note("Keep them in a password manager or offline. A saved file is not encrypted."),
            false => note(&format!("Save them, or type words {} and {} to continue.", keep.asked.0 + 1, keep.asked.1 + 1)),
        };
        v_stack()
            .gap_3()
            .text_size(ui(14.))
            .child(div().child("If you lose every device, only these 12 words open your graphs. Nobody can reset them."))
            .child(grid)
            .child(
                h_stack()
                    .gap_2()
                    .child(button("phrase-save", "Save as Text…", Self::save_phrase))
                    .child(
                        button("phrase-print", if keep.printing { "Printing…" } else { "Print" }, Self::print_phrase)
                            .disabled(keep.printing),
                    )
                    .child(div().flex_1())
                    .when(keep.replaceable, |row| {
                        row.child(button("phrase-own", "Use a Phrase I Already Have", |this, _, cx| this.use_own_phrase(true, cx)).ghost())
                    }),
            )
            .child(after)
            .when(!keep.kept, |body| body.child(Input::new(&keep.typed).small()))
            .children(error)
            .into_any_element()
    }

    fn use_own_phrase(&mut self, own: bool, cx: &mut Context<Self>) {
        if let Some(keep) = &mut self.keep {
            keep.own = own;
            keep.error = None;
        }
        cx.notify();
    }

    /// Asks where to save the words, with the server they are for and how to use them.
    fn save_phrase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = format!("{} Recovery Phrase.txt", crate::pack::label());
        let chosen = cx.prompt_for_new_path(&crate::system::downloads(), Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else { return };
            this.update(cx, |this, cx| {
                let Some(keep) = &mut this.keep else { return };
                let written = match in_a_graph(&path) {
                    // It Would Be Synced or Backed Up With the Graph It Opens.
                    true => Err("This folder belongs to a graph. Choose another one.".to_owned()),
                    false => std::fs::write(&path, sheet(&keep.phrase.words(), &keep.url)).map_err(|error| error.to_string()),
                };
                keep.kept |= written.is_ok();
                keep.error = written.err();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn print_phrase(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(keep) = &mut self.keep else { return };
        keep.printing = true;
        let text = sheet(&keep.phrase.words(), &keep.url);
        let printing = cx.background_spawn(async move { crate::system::print(&text) });
        cx.spawn(async move |this, cx| {
            let printed = printing.await;
            this.update(cx, |this, cx| {
                let Some(keep) = &mut this.keep else { return };
                keep.printing = false;
                keep.kept |= printed.is_ok();
                keep.error = printed.err();
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

/* === Public Functions === */

/// A field for the 12 words.
pub(crate) fn words_field(window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("The 12 words, with spaces between them"))
}

/* === Private Functions === */

/// Two different words to ask for, in order. Which ones is no secret, so the clock decides.
fn asked() -> (usize, usize) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let nanos = now.as_nanos() as usize / 100;
    let first = nanos % WORDS;
    let second = (first + 1 + nanos / WORDS % (WORDS - 1)) % WORDS;
    (first.min(second), first.max(second))
}

/// Whether `typed` is the two asked words of `words`.
fn is_right(words: &str, asked: (usize, usize), typed: &str) -> bool {
    let words: Vec<&str> = words.split(' ').collect();
    let typed: Vec<String> =
        typed.split(|letter: char| !letter.is_alphabetic()).filter(|word| !word.is_empty()).map(str::to_lowercase).collect();
    typed == [words[asked.0], words[asked.1]]
}

/// What a saved or printed phrase says.
fn sheet(words: &str, url: &str) -> String {
    let label = crate::pack::label();
    format!(
        "{label} Recovery Phrase\n\n{words}\n\nServer: {url}\n\n\
         If you lose every device, only these 12 words open your graphs. Nobody can reset them.\n\n\
         To use them, open {label} and choose File > Add Server. Type the server's address, choose \
         \"Yes, Bring My Graphs Here\" and then Use Recovery Phrase.\n\n\
         This page is not encrypted. Keep it in a password manager or offline, and not in a graph.\n"
    )
}

/// Whether the file at `path` would lie inside a graph's folder.
fn in_a_graph(path: &Path) -> bool {
    path.ancestors().skip(1).any(|folder| folder.join(kastalia_registry::DATABASE).is_file())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn two_words_typed_back_show_that_the_phrase_was_kept() {
        let words = "a b c d e f g h i j k l";
        assert!(is_right(words, (2, 8), " C,  i "));
        assert!(!is_right(words, (2, 8), "i c"));
        assert!(!is_right(words, (2, 8), "c"));
        let (first, second) = asked();
        assert!(first < second && second < WORDS);
    }

    #[::core::prelude::v1::test]
    fn a_phrase_is_not_saved_inside_a_graph() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("files").join("phrase.txt");
        assert!(!in_a_graph(&file));
        std::fs::write(folder.path().join(kastalia_registry::DATABASE), "").unwrap();
        assert!(in_a_graph(&file));
        assert!(sheet("one two", "https://notes.example").contains("https://notes.example"));
    }
}

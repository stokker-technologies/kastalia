/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Add Bibliography Source dialog: one source typed in, or every source of a BibTeX or Hayagriva
// file. Both append to the graph's `typst/bibliography.yml`, which stays the person's to edit.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::rc::Rc;

// Third Party Imports
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, label, v_stack};
use crate::dialog::{Confirm, Form};
use crate::settings_dialog::{Pick, dropdown};
use crate::theme::{Palette, ui};
use kastalia_bibliography::{Added, Bibliography, Draft, Entry, EntryType, Field, suggest_key};
use kastalia_runtime::project::PersonalSources;

/* === Constants === */

/// The kinds offered, with the inputs each one shows below Title, Authors and Date.
const KINDS: &[(&str, EntryType, &[Slot])] = &[
    ("Book", EntryType::Book, &[Slot::Publisher, Slot::Isbn, Slot::Doi, Slot::Url]),
    ("Article", EntryType::Article, &[Slot::Container, Slot::Volume, Slot::Issue, Slot::Pages, Slot::Doi, Slot::Url]),
    ("Chapter", EntryType::Chapter, &[Slot::Container, Slot::Publisher, Slot::Pages, Slot::Isbn, Slot::Doi]),
    ("Web Page", EntryType::Web, &[Slot::Container, Slot::Url, Slot::Accessed]),
    ("Report", EntryType::Report, &[Slot::Publisher, Slot::Doi, Slot::Url]),
    ("Thesis", EntryType::Thesis, &[Slot::Publisher, Slot::Doi, Slot::Url]),
    ("Other", EntryType::Misc, &[Slot::Container, Slot::Publisher, Slot::Doi, Slot::Url]),
];

/// The inputs every kind shows first.
const COMMON: &[Slot] = &[Slot::Title, Slot::Authors, Slot::Date];

/* === Macros === */

gpui_kit::actions!(kastalia, [AddBibliographySource]);

/* === Type Aliases === */

/* === Structs === */

/// What the dialog holds while it is open.
pub struct SourceForm {
    inputs: Vec<(Slot, Entity<InputState>)>,

    /// The chosen row of [`KINDS`].
    kind: usize,

    /// What to do with the person's own sources, once they say; see [`PersonalSources`]. The
    /// choice holds for their sources as they were when it was made.
    personal: PersonalSources,
    consented: Option<Vec<u8>>,

    /// Problems beside the input they are about, and the one that is about no input.
    errors: Vec<(Slot, String)>,
    error: Option<String>,

    /// Whether sources are being written.
    busy: bool,
}

/* === Enums === */

/// One input of the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Title,
    Authors,
    Date,
    Container,
    Publisher,
    Volume,
    Issue,
    Pages,
    Isbn,
    Doi,
    Url,
    Accessed,
    Key,
}

/* === Traits === */

/* === Implementations === */

impl Slot {
    const ALL: [Self; 13] = [
        Self::Title,
        Self::Authors,
        Self::Date,
        Self::Container,
        Self::Publisher,
        Self::Volume,
        Self::Issue,
        Self::Pages,
        Self::Isbn,
        Self::Doi,
        Self::Url,
        Self::Accessed,
        Self::Key,
    ];

    /// What the input is called for a source of `kind`.
    fn name(self, kind: EntryType) -> &'static str {
        match (self, kind) {
            (Self::Title, _) => "Title",
            (Self::Authors, _) => "Authors",
            (Self::Date, _) => "Date",
            (Self::Container, EntryType::Article) => "Journal",
            (Self::Container, EntryType::Chapter) => "Book Title",
            (Self::Container, EntryType::Web) => "Website",
            (Self::Container, _) => "Published In",
            (Self::Publisher, EntryType::Report | EntryType::Thesis) => "Institution",
            (Self::Publisher, _) => "Publisher",
            (Self::Volume, _) => "Volume",
            (Self::Issue, _) => "Issue",
            (Self::Pages, _) => "Pages",
            (Self::Isbn, _) => "ISBN",
            (Self::Doi, _) => "DOI",
            (Self::Url, _) => "URL",
            (Self::Accessed, _) => "Accessed",
            (Self::Key, _) => "Key",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Authors => "Family, Given; Family, Given",
            Self::Date | Self::Accessed => "2026-12-20, or only the year",
            Self::Pages => "12-34",
            Self::Doi => "10.1000/xyz",
            Self::Url => "https://",
            Self::Key => "Made from the author and year",
            _ => "",
        }
    }
}

impl SourceForm {
    pub fn new(window: &mut Window, cx: &mut Context<Outliner>) -> Self {
        let inputs = Slot::ALL.map(|slot| (slot, cx.new(|cx| InputState::new(window, cx).placeholder(slot.placeholder()))));
        Self {
            inputs: inputs.into(),
            kind: 0,
            personal: PersonalSources::Ask,
            consented: None,
            errors: Vec::new(),
            error: None,
            busy: false,
        }
    }

    fn input(&self, slot: Slot) -> &Entity<InputState> {
        &self.inputs.iter().find(|(own, _)| *own == slot).expect("every slot has an input").1
    }

    /// The source as typed. Inputs the chosen kind does not show are left out, and an empty key is
    /// suggested from what is there, avoiding the keys of `sources`.
    fn draft(&self, sources: &Bibliography, cx: &App) -> Draft {
        let (_, kind, slots) = KINDS[self.kind];
        let text = |slot: Slot| {
            let shown = slot == Slot::Key || COMMON.contains(&slot) || slots.contains(&slot);
            if shown { self.input(slot).read(cx).value().trim().to_owned() } else { String::new() }
        };
        let mut draft = Draft {
            key: text(Slot::Key).trim_start_matches('@').to_owned(),
            kind,
            title: text(Slot::Title),
            authors: text(Slot::Authors).split(';').map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned).collect(),
            date: text(Slot::Date),
            publisher: text(Slot::Publisher),
            container_title: text(Slot::Container),
            volume: text(Slot::Volume),
            issue: text(Slot::Issue),
            pages: text(Slot::Pages),
            doi: text(Slot::Doi),
            isbn: text(Slot::Isbn),
            url: text(Slot::Url),
            access_date: text(Slot::Accessed),
        };
        if draft.key.is_empty() {
            draft.key = suggest_key(&draft, sources.keys());
        }
        draft
    }
}

impl From<Field> for Slot {
    fn from(field: Field) -> Self {
        match field {
            Field::Key => Self::Key,
            Field::Title => Self::Title,
            Field::Author(_) => Self::Authors,
            Field::Date => Self::Date,
            Field::Publisher => Self::Publisher,
            Field::ContainerTitle => Self::Container,
            Field::Doi => Self::Doi,
            Field::Isbn => Self::Isbn,
            Field::Url => Self::Url,
            Field::AccessDate => Self::Accessed,
        }
    }
}

impl Outliner {
    /// Opens the dialog, empty.
    pub(crate) fn open_add_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let refusal = if self.graph_typst_folder().is_none() || self.config_dir.is_none() {
            Some("This graph is not saved to a folder, so it has no bibliography.".to_owned())
        } else if self.read_only() {
            Some("You can only read this graph, so you cannot add sources to it.".to_owned())
        } else {
            None
        };
        if let Some(refusal) = refusal {
            self.status = Some(refusal.into());
            return cx.notify();
        }
        for (_, input) in &self.source_form.inputs {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        let form = &mut self.source_form;
        (form.kind, form.personal, form.busy) = (0, PersonalSources::Ask, false);
        form.consented = None;
        form.errors.clear();
        form.error = None;
        let outliner = cx.entity().downgrade();
        let (body, confirm) = (outliner.clone(), outliner.clone());
        Form::new("Add Bibliography Source", move |window, cx| {
            outliner.update(cx, |this, cx| this.add_typed_source(window, cx)).ok();
        })
        .body(move |_, cx| {
            body.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_add_source(this.downgrade(), cx))
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let this = this.read(cx);
            Some(Confirm::primary("Add Source").enabled(this.can_add_sources()))
        })
        .keep_open()
        .open(window, cx);
        self.source_form.input(Slot::Title).update(cx, |input, cx| input.focus(window, cx));
    }

    /// Whether sources can be written now: not while some are, nor before the person said what
    /// happens to their own.
    fn can_add_sources(&self) -> bool {
        !self.source_form.busy && !(self.typst.project.personal_sources() && self.source_form.personal == PersonalSources::Ask)
    }

    fn render_add_source(&self, outliner: WeakEntity<Self>, cx: &App) -> AnyElement {
        let palette = self.palette;
        let form = &self.source_form;
        let (_, kind, slots) = KINDS[form.kind];
        let kinds = KINDS.iter().enumerate().map(|(index, (name, ..))| {
            let outliner = outliner.clone();
            let pick: Pick = Rc::new(move |_, cx| {
                outliner
                    .update(cx, |this, cx| {
                        this.source_form.kind = index;
                        this.source_form.errors.clear();
                        cx.notify();
                    })
                    .ok();
            });
            ((*name).to_owned(), index == form.kind, pick)
        });
        let import = outliner.clone();
        let suggested = form.draft(self.typst.project.bibliography(), cx).key;
        v_stack()
            .gap_2()
            .text_size(ui(14.))
            .child(h_stack().justify_between().child(dropdown("source-kind", kinds.collect())).child(
                Button::new("source-import").label("Import File…").small().outline().disabled(!self.can_add_sources()).on_click(
                    move |_, window, cx| {
                        import.update(cx, |this, cx| this.import_sources(window, cx)).ok();
                    },
                ),
            ))
            .children(COMMON.iter().chain(slots).map(|slot| form.render_field(*slot, kind, &palette)))
            .child(form.render_field(Slot::Key, kind, &palette))
            .when(!suggested.is_empty(), |body| body.child(note(format!("Cite it as {}", citation(&suggested)), &palette)))
            .when(self.typst.project.personal_sources(), |body| body.child(self.render_personal_choice(&outliner, &palette)))
            .when_some(form.error.clone(), |body, error| body.child(div().text_size(ui(13.)).text_color(palette.danger).child(error)))
            .into_any_element()
    }

    /// Asks what happens to the person's own sources, which a graph with its own no longer shows.
    fn render_personal_choice(&self, outliner: &WeakEntity<Self>, palette: &Palette) -> Div {
        let choice = |value: PersonalSources, name: &str| {
            let outliner = outliner.clone();
            let pick: Pick = Rc::new(move |_, cx| {
                outliner
                    .update(cx, |this, cx| {
                        this.source_form.personal = value;
                        this.source_form.consented = personal_file(&this.typst.project);
                        cx.notify();
                    })
                    .ok();
            });
            (name.to_owned(), self.source_form.personal == value, pick)
        };
        v_stack()
            .gap_1()
            .child(label("Your Own Sources", palette))
            .child(note(
                "This graph uses the sources in your own Typst folder. Once it has its own, it uses only those. \
                 Copied sources are shared with everyone in this graph."
                    .into(),
                palette,
            ))
            .child(h_stack().child(dropdown(
                "source-personal",
                vec![
                    choice(PersonalSources::Ask, "Choose…"),
                    choice(PersonalSources::Copy, "Copy Mine Into This Graph"),
                    choice(PersonalSources::StartEmpty, "Start Without Mine"),
                ],
            )))
    }

    fn add_typed_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_add_sources() {
            return;
        }
        match self.source_form.draft(self.typst.project.bibliography(), cx).entry() {
            Ok(entry) => self.add_sources(vec![entry], window, cx),
            Err(errors) => {
                self.source_form.error = None;
                self.source_form.errors = errors.into_iter().map(|error| (error.field.into(), error.message)).collect();
                cx.notify();
            }
        }
    }

    /// Asks for a `.bib`, `.yml` or `.yaml` file and adds its sources.
    fn import_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let graph = self.workspace.path().map(std::path::Path::to_path_buf);
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import Sources".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let read = cx
                .background_spawn(async move {
                    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                    let text = std::fs::read_to_string(&path).map_err(|error| format!("Cannot read {name}: {error}"))?;
                    kastalia_bibliography::import(&name, &text).map_err(|error| format!("Cannot import {name}: {error}"))
                })
                .await;
            this.update_in(cx, |this, window, cx| match read {
                // The Sources Were Chosen for the Graph Open Then, and Go Nowhere Else.
                _ if this.workspace.path() != graph.as_deref() => {}
                Ok(import) if import.entries.is_empty() => this.source_failed("This file has no sources.".into(), cx),
                Ok(import) => this.add_sources(import.entries, window, cx),
                Err(error) => this.source_failed(error, cx),
            })
            .ok();
        })
        .detach();
    }

    fn source_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.source_form.busy = false;
        self.source_form.error = Some(error);
        cx.notify();
    }

    /// Appends `entries` to the graph's bibliography in the background, then lets the usual pass
    /// load and sync the file.
    fn add_sources(&mut self, entries: Vec<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        self.source_form.errors.clear();
        self.source_form.error = None;
        let Some(user) = self.user_typst_folder() else { return };
        let project = match self.typst_project() {
            Ok(project) => project,
            Err(error) => return self.source_failed(error, cx),
        };
        if project.personal_sources() && personal_file(&project) != self.source_form.consented {
            self.source_form.personal = PersonalSources::Ask;
            return self.source_failed("Your own sources changed since you chose. Choose again.".into(), cx);
        }
        let task = match self.workspace.prepare_project(&user, self.read_only()) {
            Ok(task) => task,
            Err(error) => return self.source_failed(error.to_string(), cx),
        };
        self.source_form.busy = true;
        cx.notify();
        let (graph, personal) = (self.workspace.path().map(std::path::Path::to_path_buf), self.source_form.personal);
        let adding = cx.background_spawn(async move { task.add_sources(&project, entries, personal) });
        cx.spawn_in(window, async move |this, cx| {
            let added = adding.await;
            this.update_in(cx, |this, window, cx| {
                // Another Graph Opened Meanwhile Has a Form and a Folder of Its Own.
                if this.workspace.path() != graph.as_deref() {
                    return;
                }
                this.source_form.busy = false;
                match added {
                    Ok(added) => {
                        this.schedule_typst(std::time::Duration::ZERO, cx);
                        match summary(&added) {
                            Ok(notice) => {
                                window.close_dialog(cx);
                                this.inform(notice);
                                cx.notify();
                            }
                            Err(problem) => this.source_failed(problem, cx),
                        }
                    }
                    Err(error) => this.source_failed(error.to_string(), cx),
                }
            })
            .ok();
        })
        .detach();
    }
}

impl SourceForm {
    fn render_field(&self, slot: Slot, kind: EntryType, palette: &Palette) -> Div {
        let problem = self.errors.iter().find(|(own, _)| *own == slot).map(|(_, message)| message.clone());
        v_stack()
            .gap_1()
            .child(label(slot.name(kind), palette))
            .child(Input::new(self.input(slot)).small())
            .when_some(problem, |field, problem| field.child(div().text_size(ui(12.)).text_color(palette.danger).child(problem)))
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn note(text: String, palette: &Palette) -> Div {
    div().text_size(ui(12.)).text_color(palette.faint).child(text)
}

/// How `key` is cited in a block.
fn citation(key: &str) -> String {
    match kastalia_bibliography::valid_key(key) {
        true => format!("#cite(<{key}>)"),
        false => format!("#cite(label({key:?}))"),
    }
}

/// The person's own bibliography as it reads now, when it is the one in effect.
fn personal_file(project: &kastalia_typst::Project) -> Option<Vec<u8>> {
    project.personal_sources().then(|| project.files().get(kastalia_typst::BIBLIOGRAPHY).cloned()).flatten()
}

/// What was added, or why the dialog stays open: a key another source has.
fn summary(added: &Added) -> Result<String, String> {
    let cited = |keys: &[String]| keys.iter().map(|key| citation(key)).collect::<Vec<_>>().join(", ");
    let mut said = match added.added.as_slice() {
        [] => String::new(),
        keys if keys.len() <= 3 => format!("Added {}. ", cited(keys)),
        keys => format!("Added {} sources. ", keys.len()),
    };
    if !added.refused.is_empty() {
        let (them, have) = if added.refused.len() == 1 { ("another source", "has") } else { ("other sources", "have") };
        said.push_str(&format!("Not added, because {them} already {have} the key: {}.", cited(&added.refused)));
        return Err(said);
    }
    if added.added.is_empty() {
        said.push_str("The bibliography already has this.");
    }
    Ok(said.trim_end().to_owned())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::{Slot, summary};
    use crate::app::Outliner;
    use gpui_kit::base::Root;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{AppContext as _, TestAppContext, px, size};
    use kastalia_bibliography::Added;
    use kastalia_runtime::Workspace;

    #[gpui_kit::test]
    fn a_typed_source_lands_in_the_graphs_bibliography(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        cx.update(gpui_kit::init);
        let mut content = None;
        let window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
            let workspace = Workspace::open(folder.path().join("graph.db")).unwrap();
            let view = cx.new(|cx| {
                let mut this = Outliner::construct(workspace, "test".into(), Some(folder.path().join("config")), None, window, cx);
                this.follow_typst_folders(cx);
                this
            });
            content = Some(view.clone());
            Root::new(view, window, cx)
        });
        let outliner = content.unwrap();
        cx.run_until_parked();
        let mut act = |action: &mut dyn FnMut(&mut gpui_kit::Window, &mut gpui_kit::App)| {
            cx.update_window(window.into(), |_, window, cx| action(window, cx)).unwrap();
            cx.executor().advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
        };
        act(&mut |window, cx| outliner.update(cx, |this, cx| this.open_add_source(window, cx)));
        act(&mut |window, cx| {
            assert!(window.has_active_dialog(cx));
            outliner.update(cx, |this, cx| this.add_typed_source(window, cx));
            assert_eq!(outliner.read(cx).source_form.errors.first().map(|(slot, _)| *slot), Some(Slot::Title), "a title is needed");
        });
        act(&mut |window, cx| {
            outliner.update(cx, |this, cx| {
                for (slot, text) in [(Slot::Title, "Don Quixote"), (Slot::Authors, "Cervantes, Miguel de"), (Slot::Date, "1605")] {
                    this.source_form.input(slot).clone().update(cx, |input, cx| input.set_value(text, window, cx));
                }
                this.add_typed_source(window, cx);
            });
        });
        act(&mut |window, cx| {
            assert_eq!(outliner.read(cx).source_form.error, None);
            assert!(!window.has_active_dialog(cx), "the dialog closed");
            let this = outliner.read(cx);
            assert!(this.typst.project.bibliography().get("cervantes1605").is_some(), "the pass loaded it");
        });
        let text = std::fs::read_to_string(folder.path().join("typst/bibliography.yml")).unwrap();
        assert!(text.contains("cervantes1605") && text.contains("Don Quixote"), "{text}");
    }

    #[test]
    fn a_taken_key_keeps_the_dialog_open() {
        let added = Added {
            added: vec!["a1".into()],
            identical: Vec::new(),
            refused: vec!["b2".into()],
        };
        assert_eq!(summary(&added).unwrap_err(), "Added #cite(<a1>). Not added, because another source already has the key: #cite(<b2>).");
        assert_eq!(summary(&Added::default()).unwrap(), "The bibliography already has this.");
    }
}

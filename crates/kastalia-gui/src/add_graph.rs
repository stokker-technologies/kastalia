/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Add Graph dialog: create a graph, open an existing one, or connect to a server.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kastalia_registry::Registry;

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, label, v_stack};
use crate::dialog::Confirm;
use crate::theme::{mono_family, ui};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The dialogs that add, copy and rename a graph: they share the name field and the error line.
pub struct GraphForm {
    /// What the Add Graph dialog is doing.
    pub(crate) mode: AddMode,
    pub(crate) name: Entity<InputState>,

    /// The folder a new graph goes in.
    pub(crate) location: PathBuf,
    pub(crate) error: Option<String>,
}

/* === Enums === */

/// What the Add Graph dialog is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddMode {
    Create = 0,
    Open = 1,
    Connect = 2,
}

/* === Traits === */

/* === Implementations === */

impl GraphForm {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            mode: AddMode::Create,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Graph name")),
            location: PathBuf::new(),
            error: None,
        }
    }
}

impl Outliner {
    /// Opens the Add Graph dialog on `mode`, with new graphs placed under the data folder by default.
    pub(crate) fn open_add_graph(&mut self, mode: AddMode, window: &mut Window, cx: &mut Context<Self>) {
        self.graph_form.mode = mode;
        self.graph_form.error = None;
        self.graph_form.location = self.library();
        self.graph_form.name.update(cx, |input, cx| input.set_value("", window, cx));
        self.server.error = None;
        let outliner = cx.entity().downgrade();
        let (body, confirm, dismiss) = (outliner.clone(), outliner.clone(), outliner.clone());
        crate::dialog::Form::new("Add Graph", move |window, cx| {
            outliner
                .update(cx, |this, cx| match this.graph_form.mode {
                    AddMode::Create => this.create_from_dialog(window, cx),
                    AddMode::Open => {}
                    AddMode::Connect => this.server_create_graph(window, cx),
                })
                .ok();
        })
        .body(move |_, cx| {
            body.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_add_graph(this.downgrade(), cx))
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let this = this.read(cx);
            match this.graph_form.mode {
                AddMode::Create => Some(Confirm::primary("Create Graph")),
                // Opening Picks a Folder or File With Buttons of Its Own.
                AddMode::Open => None,
                AddMode::Connect => {
                    let ready = !this.server.busy && !this.graph_form.name.read(cx).value().trim().is_empty();
                    this.server.session.is_some().then(|| Confirm::primary("Create on Server").enabled(ready))
                }
            }
        })
        .on_dismiss(move |_, cx| {
            dismiss.update(cx, |this, _| this.server.error = None).ok();
        })
        .keep_open()
        .open(window, cx);
        self.list_chosen_account(window, cx);
        self.graph_form.name.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Lists the graphs of the server Add Graph shows: the one chosen before, else the first one
    /// signed in. A fresh list also brings graphs added elsewhere since.
    fn list_chosen_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self
            .server
            .session
            .as_ref()
            .map(|session| (session.url.clone(), session.account.clone()))
            .filter(|(url, account)| self.registry.server(url, account).is_some_and(|server| !server.logged_out))
            .or_else(|| self.registry.signed_in().next().map(|server| (server.url.clone(), server.account.clone())));
        match chosen {
            Some((url, account)) => self.choose_account(&url, &account, window, cx),
            None => self.server.session = None,
        }
    }

    fn render_add_graph(&self, outliner: WeakEntity<Self>, cx: &App) -> AnyElement {
        let palette = self.palette;
        let mode = self.graph_form.mode;
        let action = |id: &'static str, text: &'static str, run: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            let outliner = outliner.clone();
            Button::new(id).label(text).small().primary().on_click(move |_, window, cx| {
                outliner.update(cx, |this, cx| run(this, window, cx)).ok();
            })
        };
        let field = |text: &'static str| div().pt_1().child(label(text, &palette));
        let body = match mode {
            AddMode::Create => v_stack()
                .gap_1()
                .child(field("Name"))
                .child(Input::new(&self.graph_form.name).small())
                .child(field("Location"))
                .child(
                    h_stack()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(mono_family())
                                .text_size(ui(12.))
                                .text_color(palette.muted)
                                .child(self.graph_form.location.display().to_string()),
                        )
                        .child({
                            let outliner = outliner.clone();
                            Button::new("add-location").label("Choose…").small().outline().on_click(move |_, window, cx| {
                                outliner.update(cx, |this, cx| this.choose_location(window, cx)).ok();
                            })
                        }),
                )
                .child(
                    div()
                        .text_size(ui(12.))
                        .text_color(palette.faint)
                        .child("The graph gets a folder of its own here, holding its graph.db and attached files."),
                ),
            AddMode::Open => v_stack()
                .gap_2()
                .child(div().text_size(ui(14.)).child("Choose a graph's folder, or its graph.db file. It stays where it is."))
                .child(
                    h_stack()
                        .gap_2()
                        .justify_end()
                        .child(action("add-open-folder", "Choose Folder…", |this, window, cx| this.choose_existing(true, window, cx)))
                        .child(action("add-open-file", "Choose File…", |this, window, cx| this.choose_existing(false, window, cx))),
                ),
            AddMode::Connect => self.render_connect(outliner.clone(), cx),
        };
        v_stack()
            .gap_3()
            .text_size(ui(14.))
            .child({
                let outliner = outliner.clone();
                TabBar::new("add-mode")
                    .segmented()
                    .selected_index(mode as usize)
                    .on_click(move |index: &usize, window, cx| {
                        let mode = [AddMode::Create, AddMode::Open, AddMode::Connect][(*index).min(2)];
                        outliner
                            .update(cx, |this, cx| {
                                this.graph_form.mode = mode;
                                this.graph_form.error = None;
                                if mode == AddMode::Create {
                                    this.graph_form.name.update(cx, |input, cx| input.focus(window, cx));
                                }
                                cx.notify();
                            })
                            .ok();
                    })
                    .child(Tab::new().flex_1().label("Create New"))
                    .child(Tab::new().flex_1().label("Open Existing"))
                    .child(Tab::new().flex_1().label("From Server"))
            })
            .child(body)
            .when_some(self.graph_form.error.clone(), |dialog, error| {
                dialog.child(div().text_size(ui(13.)).text_color(palette.danger).child(error))
            })
            .into_any_element()
    }

    fn choose_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose Location".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| {
                this.graph_form.location = path;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn create_from_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.graph_form.name.read(cx).value().trim().to_owned();
        match self.registry.create_in(&name, &self.graph_form.location) {
            Ok(graph) => {
                let name = graph.name.clone();
                self.finish_add(&name, window, cx);
            }
            Err(kastalia_registry::Error::Io(error)) if error.kind() == std::io::ErrorKind::AlreadyExists => self.fail_add(
                format!("There is already a folder named {name} there. Choose another name, or open the folder if it holds a graph."),
                cx,
            ),
            Err(error) => self.fail_add(error.to_string(), cx),
        }
    }

    fn choose_existing(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some("Open Graph".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update_in(cx, |this, window, cx| this.add_existing(path, window, cx)).ok();
        })
        .detach();
    }

    /// Registers the graph at `path`, a database or a folder holding `graph.db`, and opens it.
    pub(crate) fn add_existing(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let database = Registry::database_at(&path);
        if !database.is_file() {
            return self.fail_add(format!("No graph.db in {}.", path.display()), cx);
        }
        let name = match self.registry.find_path(&database) {
            Some(graph) => graph.name.clone(),
            None => {
                let name = self.registry.free_name(&kastalia_registry::name_for(&database));
                if let Err(error) = self.registry.add(&name, &database) {
                    return self.fail_add(error.to_string(), cx);
                }
                name
            }
        };
        self.finish_add(&name, window, cx);
    }

    fn finish_add(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.graph_form.error = None;
        window.close_dialog(cx);
        self.switch_graph(name, window, cx);
    }

    fn fail_add(&mut self, error: String, cx: &mut Context<Self>) {
        self.graph_form.error = Some(error);
        cx.notify();
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

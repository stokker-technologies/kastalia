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
use gpui_kit::component::input::Input;
use gpui_kit::component::{Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kastalia_registry::{Auth, Registry};

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, label, v_stack};
use crate::theme::{MONO, ui};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/// What the Add Graph dialog is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddMode {
    Create,
    Open,
    Connect,
}

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Opens the Add Graph dialog on `mode`, with new graphs placed under the data folder by default.
    pub(crate) fn open_add_graph(&mut self, mode: AddMode, window: &mut Window, cx: &mut Context<Self>) {
        self.add_mode = mode;
        self.add_error = None;
        self.add_location = self.library();
        self.remote_auth = Auth::Password;
        for input in [&self.add_name, &self.remote_url, &self.remote_account, &self.remote_secret] {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.server.error = None;
        self.server.shown = None;
        let outliner = cx.entity().downgrade();
        crate::dialog::open(window, cx, "Add Graph", move |_, cx| {
            outliner.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_add_graph(this.downgrade(), cx))
        });
        self.add_name.update(cx, |input, cx| input.focus(window, cx));
    }

    fn render_add_graph(&self, outliner: WeakEntity<Self>, cx: &App) -> AnyElement {
        let palette = self.palette;
        let mode = self.add_mode;
        let tab = |id: &'static str, text: &'static str, target: AddMode| {
            let outliner = outliner.clone();
            Button::new(id).label(text).small().outline().selected(mode == target).on_click(move |_, _, cx| {
                outliner
                    .update(cx, |this, cx| {
                        this.add_mode = target;
                        this.add_error = None;
                        cx.notify();
                    })
                    .ok();
            })
        };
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
                .child(Input::new(&self.add_name).small())
                .child(field("Location"))
                .child(
                    h_stack()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(MONO)
                                .text_size(ui(12.))
                                .text_color(palette.muted)
                                .child(self.add_location.display().to_string()),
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
                )
                .child(h_stack().pt_2().justify_end().child(action("add-create", "Create Graph", Self::create_from_dialog))),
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
            .child(
                h_stack()
                    .gap_2()
                    .child(tab("mode-create", "Create New", AddMode::Create))
                    .child(tab("mode-open", "Open Existing", AddMode::Open))
                    .child(tab("mode-connect", "Connect to Server", AddMode::Connect)),
            )
            .child(body)
            .when_some(self.add_error.clone(), |dialog, error| {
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
                this.add_location = path;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn create_from_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.add_name.read(cx).value().trim().to_owned();
        match self.registry.create_in(&name, &self.add_location) {
            Ok(graph) => {
                let name = graph.name.clone();
                self.finish_add(&name, window, cx);
            }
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
        self.add_error = None;
        window.close_dialog(cx);
        self.switch_graph(name, window, cx);
    }

    fn fail_add(&mut self, error: String, cx: &mut Context<Self>) {
        self.add_error = Some(error);
        cx.notify();
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

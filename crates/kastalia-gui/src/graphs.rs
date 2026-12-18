/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Graphs view: every registered graph, where it lives, and its remote.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kastalia_registry::{Auth, Remote};

// Local Imports
use crate::add_graph::AddMode;
use crate::app::Outliner;
use crate::components::{h_stack, icon, label, v_stack};
use crate::page::column;
use crate::theme::{MONO, ui};
use crate::views::{empty, heading};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    pub(crate) fn render_graphs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let graphs = self.registry.graphs.clone();
        column()
            .pt_10()
            .child(
                h_stack().child(div().flex_1().child(heading("Graphs", &count(graphs.len(), "graph", "graphs")))).child(
                    div().pb_6().child(
                        Button::new("add-graph")
                            .label("Add Graph…")
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.open_add_graph(AddMode::Create, window, cx))),
                    ),
                ),
            )
            .when(graphs.is_empty(), |page| page.child(empty("Add a graph with Add Graph.", &palette)))
            .child(self.render_library(cx))
            .children(graphs.into_iter().enumerate().map(|(index, graph)| {
                let current = graph.name.eq_ignore_ascii_case(&self.graph_name);
                let default = self.registry.is_default(&graph.name);
                let star = graph.name.clone();
                let (open, remove, disconnect) = (graph.name.clone(), graph.name.clone(), graph.name.clone());
                let where_ = graph.remote.as_ref().map_or_else(|| "Local only".to_owned(), describe_remote);
                let disconnectable = graph.remote.as_ref().is_some_and(|remote| remote.auth != Auth::Invite);
                v_stack()
                    .group("graph-row")
                    .py_3()
                    .gap_1()
                    .border_b_1()
                    .border_color(palette.rule)
                    .child(
                        h_stack()
                            .gap_3()
                            .child(
                                div()
                                    .id(("graph-default", index))
                                    .cursor_pointer()
                                    .when(!default, |star| star.opacity(0.).group_hover("graph-row", |style| style.opacity(1.)))
                                    .child(icon(
                                        if default { "star-fill" } else { "star" },
                                        if default { palette.bronze } else { palette.faint },
                                        16.,
                                    ))
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(if default { "Default Graph" } else { "Set as Default Graph" }).build(window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| this.set_default_graph(&star, cx))),
                            )
                            .child(div().flex_1().text_size(ui(16.)).font_weight(FontWeight::MEDIUM).child(graph.name.clone()))
                            .when(current, |row| row.child(label("Open", &palette)))
                            .when(!current, |row| {
                                row.child(
                                    Button::new(("graph-open", index))
                                        .label("Open")
                                        .small()
                                        .outline()
                                        .on_click(cx.listener(move |this, _, window, cx| this.switch_graph(&open, window, cx))),
                                )
                            })
                            .when(disconnectable, |row| {
                                row.child(
                                    Button::new(("graph-disconnect", index))
                                        .label("Disconnect")
                                        .small()
                                        .outline()
                                        .tooltip("Stop syncing, and keep this graph on this device")
                                        .on_click(cx.listener(move |this, _, window, cx| this.disconnect_remote(&disconnect, window, cx))),
                                )
                            })
                            .child(
                                Button::new(("graph-remove", index))
                                    .label("Remove")
                                    .small()
                                    .ghost()
                                    .disabled(current)
                                    .on_click(cx.listener(move |this, _, window, cx| this.confirm_remove(&remove, window, cx))),
                            ),
                    )
                    .child(div().font_family(MONO).text_size(ui(12.)).text_color(palette.muted).child(graph.path.display().to_string()))
                    .child(div().text_size(ui(13.)).text_color(palette.faint).child(where_))
            }))
    }

    /// Where Add Graph creates new graphs, with a button to choose another folder.
    fn render_library(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        v_stack()
            .gap_1()
            .pb_6()
            .child(label("Graph Library", &palette))
            .child(
                h_stack()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(MONO)
                            .text_size(ui(12.))
                            .text_color(palette.muted)
                            .child(self.library().display().to_string()),
                    )
                    .child(
                        Button::new("choose-library")
                            .label("Choose…")
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| this.choose_library(window, cx))),
                    ),
            )
            .child(
                div()
                    .text_size(ui(13.))
                    .text_color(palette.muted)
                    .child("New graphs are created here. Existing graphs stay where they are."),
            )
    }

    /// Asks how to remove a graph: take it off the list and keep its files, or delete it and all
    /// its data, which takes typing its name. Cancel and Confirm sit at the bottom.
    pub(crate) fn confirm_remove(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_confirm.update(cx, |input, cx| input.set_value("", window, cx));
        self.removal = Removal::default();
        let outliner = cx.entity().downgrade();
        let (body, confirm, run) = (outliner.clone(), outliner.clone(), outliner);
        let (name, confirm_name, run_name) = (name.to_owned(), name.to_owned(), name.to_owned());
        crate::dialog::Form::new("Remove Graph", move |_, cx| {
            run.update(cx, |this, cx| match this.removal {
                Removal::Forget => this.forget_graph(&run_name, cx),
                Removal::Delete => this.delete_graph(&run_name, cx),
            })
            .ok();
        })
        .body(move |_, cx| {
            body.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_remove(&name, this.downgrade(), cx))
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let this = this.read(cx);
            Some(match this.removal {
                Removal::Forget => crate::dialog::Confirm::primary("Remove From List"),
                Removal::Delete => crate::dialog::Confirm::danger("Delete Permanently")
                    .enabled(this.delete_confirm.read(cx).value().trim() == confirm_name),
            })
        })
        .open(window, cx);
    }

    fn render_remove(&self, name: &str, outliner: WeakEntity<Self>, _: &App) -> AnyElement {
        let palette = self.palette;
        let removal = self.removal;
        let option = |id: &'static str, title: &'static str, text: String| {
            Radio::new(id).label(title).child(div().text_size(ui(13.)).text_color(palette.muted).child(text))
        };
        let choose = outliner.clone();
        v_stack()
            .gap_3()
            .pt_1()
            .text_size(ui(14.))
            .child(div().child(format!("How should Kastalia remove {name}?")))
            .child(
                RadioGroup::vertical("removal")
                    .selected_index(Some(removal as usize))
                    .child(option(
                        "removal-forget",
                        "Remove From List",
                        "Kastalia forgets it. Its folder and files stay where they are, so Add Graph can open it again.".into(),
                    ))
                    .child(option(
                        "removal-delete",
                        "Delete Permanently",
                        "Moves the database, attached files and backups to the trash, and forgets its sign-in.".into(),
                    ))
                    .on_click(move |index, window, cx| {
                        let removal = if *index == Removal::Delete as usize { Removal::Delete } else { Removal::Forget };
                        choose
                            .update(cx, |this, cx| {
                                this.removal = removal;
                                if removal == Removal::Delete {
                                    this.delete_confirm.update(cx, |input, cx| input.focus(window, cx));
                                }
                                cx.notify();
                            })
                            .ok();
                    }),
            )
            .when(removal == Removal::Delete, |body| {
                body.child(
                    v_stack()
                        .gap_1()
                        .child(div().text_size(ui(13.)).child(format!("Type {name} to confirm.")))
                        .child(Input::new(&self.delete_confirm).small()),
                )
            })
            .into_any_element()
    }
}

/// How the Remove Graph dialog removes its graph, in the order it offers them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Removal {
    /// Takes the graph off the list and keeps its files.
    #[default]
    Forget = 0,
    /// Moves the graph's folder to the trash.
    Delete = 1,
}

/* === Public Functions === */

/// `1 graph`, `2 graphs`: a count with its noun in the right number.
pub fn count(value: usize, one: &str, many: &str) -> String {
    format!("{value} {}", if value == 1 { one } else { many })
}

/* === Private Functions === */

/// Where a graph syncs, in a line: a server and who it syncs as, the PC it was joined from, or a
/// remote that never finished signing in, which Disconnect clears.
fn describe_remote(remote: &Remote) -> String {
    match remote.auth {
        Auth::Token if !remote.account.is_empty() => format!("Syncs with {} as {}", remote.host(), remote.who()),
        Auth::Invite if !remote.name.is_empty() => format!("Joined from {}", remote.name),
        Auth::Invite => "Joined from another PC".to_owned(),
        _ => format!("Not signed in to {}. Disconnect it, then use File > Connect to Server.", remote.host()),
    }
}

/* === Tests === */

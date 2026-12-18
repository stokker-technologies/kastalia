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

/// Lists longer than this get a filter line.
pub(crate) const FILTER_FROM: usize = 8;

/// The most height a graph list takes before it scrolls on its own.
pub(crate) const LIST_HEIGHT: f32 = 560.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    pub(crate) fn render_graphs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let total = self.registry.graphs.len();
        let shown = self.shown_graphs(cx).len();
        column()
            .pt_10()
            .child(
                h_stack().child(div().flex_1().child(heading("Graphs", &count(total, "graph", "graphs")))).child(
                    div().pb_6().child(
                        Button::new("add-graph")
                            .label("Add Graph…")
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.open_add_graph(AddMode::Create, window, cx))),
                    ),
                ),
            )
            .when(total == 0, |page| page.child(empty("Add a graph with Add Graph.", &palette)))
            .child(self.render_library(cx))
            .when(total > FILTER_FROM, |page| page.child(div().pt_4().child(Input::new(&self.graph_filter).small())))
            .when(total > 0 && shown == 0, |page| page.child(empty("No graph matches the filter.", &palette)))
            // Only the Rows on Screen Are Built: a Library Can Hold Hundreds of Graphs.
            .child(
                uniform_list(
                    "graph-rows",
                    shown,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let graphs = this.shown_graphs(cx);
                        graphs[range].iter().map(|(index, graph)| this.render_graph_row(*index, graph, cx)).collect::<Vec<_>>()
                    }),
                )
                .with_sizing_behavior(ListSizingBehavior::Infer)
                .max_h(px(LIST_HEIGHT)),
            )
    }

    /// The registered graphs whose names hold the filter's text, with their places in the registry.
    pub(crate) fn shown_graphs(&self, cx: &App) -> Vec<(usize, kastalia_registry::Graph)> {
        let filter = self.graph_filter.read(cx).value().trim().to_lowercase();
        self.registry
            .graphs
            .iter()
            .enumerate()
            .filter(|(_, graph)| filter.is_empty() || graph.name.to_lowercase().contains(&filter))
            .map(|(index, graph)| (index, graph.clone()))
            .collect()
    }

    fn render_graph_row(&self, index: usize, graph: &kastalia_registry::Graph, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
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
                    .child(div().flex_1().min_w_0().truncate().text_size(ui(16.)).font_weight(FontWeight::MEDIUM).child(graph.name.clone()))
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
            .child(div().truncate().font_family(MONO).text_size(ui(12.)).text_color(palette.muted).child(graph.path.display().to_string()))
            .child(div().truncate().text_size(ui(13.)).text_color(palette.faint).child(where_))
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

    /// Asks how to remove a graph. A local graph comes off the list with its files kept, or is
    /// deleted with all its data; a graph synced with a server leaves this device only, or is
    /// deleted everywhere. Only the permanent choice asks for the graph's name.
    pub(crate) fn confirm_remove(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_confirm.update(cx, |input, cx| input.set_value("", window, cx));
        self.removal = Removal::default();
        let server = self
            .registry
            .get(name)
            .and_then(|graph| graph.remote.as_ref())
            .filter(|remote| remote.is_server())
            .map(|remote| remote.host().to_owned());
        let synced = server.is_some();
        let outliner = cx.entity().downgrade();
        let (body, confirm, run) = (outliner.clone(), outliner.clone(), outliner);
        let (name, confirm_name, run_name) = (name.to_owned(), name.to_owned(), name.to_owned());
        crate::dialog::Form::new("Remove Graph", move |window, cx| {
            run.update(cx, |this, cx| match (this.removal, synced) {
                (Removal::Keep, false) => this.forget_graph(&run_name, cx),
                (Removal::Destroy, false) => this.delete_graph(&run_name, cx),
                (Removal::Keep, true) => this.leave_server_graph(&run_name, cx),
                (Removal::Destroy, true) => this.delete_server_graph(&run_name, window, cx),
            })
            .ok();
        })
        .body(move |_, cx| {
            body.upgrade().map_or_else(
                || div().into_any_element(),
                |this| this.read(cx).render_remove(&name, server.as_deref(), this.downgrade(), cx),
            )
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let this = this.read(cx);
            let (keep, destroy) = Removal::labels(synced);
            Some(match this.removal {
                Removal::Keep => crate::dialog::Confirm::primary(keep),
                Removal::Destroy => {
                    crate::dialog::Confirm::danger(destroy).enabled(this.delete_confirm.read(cx).value().trim() == confirm_name)
                }
            })
        })
        .open(window, cx);
    }

    /// The Remove Graph dialog's body: the two ways to remove `name`, and the name to type for the
    /// permanent one. `server` names the server a synced graph lives on.
    fn render_remove(&self, name: &str, server: Option<&str>, outliner: WeakEntity<Self>, _: &App) -> AnyElement {
        let palette = self.palette;
        let removal = self.removal;
        let (keep, destroy) = Removal::labels(server.is_some());
        let (keep_text, destroy_text) = match server {
            None => (
                "Kastalia forgets it. Its folder and files stay where they are, so Add Graph can open it again.".to_owned(),
                "Moves the database, attached files and backups to the trash, and forgets its sign-in.".to_owned(),
            ),
            Some(server) => (
                format!(
                    "Stops syncing it here and moves this copy to the trash. It stays on {server}, so Connect to Server can bring it back."
                ),
                format!("Deletes it on {server} for every device, then moves this copy to the trash. Only its owner can."),
            ),
        };
        let option = |id: &'static str, title: &'static str, text: String| {
            // The Radio's Text Column Is as Wide as the Radio, Beside Its Indicator, So the Text Leaves That Room.
            Radio::new(id).w_full().label(title).child(div().pr_6().text_size(ui(13.)).text_color(palette.muted).child(text))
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
                    .child(option("removal-keep", keep, keep_text))
                    .child(option("removal-destroy", destroy, destroy_text))
                    .on_click(move |index, window, cx| {
                        let removal = if *index == Removal::Destroy as usize { Removal::Destroy } else { Removal::Keep };
                        choose
                            .update(cx, |this, cx| {
                                this.removal = removal;
                                if removal == Removal::Destroy {
                                    this.delete_confirm.update(cx, |input, cx| input.focus(window, cx));
                                }
                                cx.notify();
                            })
                            .ok();
                    }),
            )
            .when(removal == Removal::Destroy, |body| {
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
    /// Keeps the graph's data: off the list for a local graph, off this device for a synced one.
    #[default]
    Keep = 0,
    /// Deletes the graph's data: here for a local graph, everywhere for a synced one.
    Destroy = 1,
}

impl Removal {
    /// The two choices' names, for a local or a server-synced graph.
    fn labels(synced: bool) -> (&'static str, &'static str) {
        if synced { ("Remove From This Device", "Delete Everywhere") } else { ("Remove From List", "Delete Permanently") }
    }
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

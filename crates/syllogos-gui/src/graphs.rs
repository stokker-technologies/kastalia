/* ***
 *
 * syllogos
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
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use syllogos_registry::Auth;

// Local Imports
use crate::add_graph::AddMode;
use crate::app::Outliner;
use crate::components::{h_stack, label, v_stack};
use crate::page::column;
use crate::theme::MONO;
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
            .children(graphs.into_iter().enumerate().map(|(index, graph)| {
                let current = graph.name.eq_ignore_ascii_case(&self.graph_name);
                let editing = self.remote_of.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(&graph.name));
                let (open, remove, remote) = (graph.name.clone(), graph.name.clone(), graph.name.clone());
                let where_ = graph
                    .remote
                    .as_ref()
                    .map_or_else(|| "Local only".to_owned(), |remote| format!("Syncs with {} as {}", remote.url, remote.account));
                v_stack()
                    .py_3()
                    .gap_1()
                    .border_b_1()
                    .border_color(palette.rule)
                    .child(
                        h_stack()
                            .gap_3()
                            .child(div().flex_1().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(graph.name.clone()))
                            .when(current, |row| row.child(label("Open", &palette)))
                            .child(
                                Button::new(("graph-open", index))
                                    .label("Open")
                                    .small()
                                    .outline()
                                    .disabled(current)
                                    .on_click(cx.listener(move |this, _, window, cx| this.switch_graph(&open, window, cx))),
                            )
                            .child(
                                Button::new(("graph-remote", index))
                                    .label("Remote…")
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(move |this, _, window, cx| this.edit_remote(&remote, window, cx))),
                            )
                            .child(
                                Button::new(("graph-remove", index))
                                    .label("Remove")
                                    .small()
                                    .ghost()
                                    .disabled(current)
                                    .on_click(cx.listener(move |this, _, _, cx| this.forget_graph(&remove, cx))),
                            ),
                    )
                    .child(div().font_family(MONO).text_size(px(12.)).text_color(palette.muted).child(graph.path.display().to_string()))
                    .child(div().text_size(px(13.)).text_color(palette.faint).child(where_))
                    .when(editing, |card| card.child(self.render_remote_form(cx)))
            }))
    }

    fn render_remote_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let auth = self.remote_auth;
        v_stack()
            .mt_2()
            .p_3()
            .gap_2()
            .rounded(px(2.))
            .bg(palette.plate)
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(palette.muted)
                    .child("Stored for when the sync server arrives; nothing connects yet. Secrets go to the system keychain."),
            )
            .child(Input::new(&self.remote_url).small())
            .child(Input::new(&self.remote_account).small())
            .child(
                h_stack()
                    .gap_2()
                    .child(Button::new("auth-password").label("Password").small().outline().selected(auth == Auth::Password).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.remote_auth = Auth::Password;
                            cx.notify();
                        }),
                    ))
                    .child(Button::new("auth-token").label("Token").small().outline().selected(auth == Auth::Token).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.remote_auth = Auth::Token;
                            cx.notify();
                        },
                    ))),
            )
            .child(Input::new(&self.remote_secret).small())
            .child(
                h_stack()
                    .gap_2()
                    .child(
                        Button::new("remote-save")
                            .label("Save Remote")
                            .small()
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.save_remote(window, cx))),
                    )
                    .child(Button::new("remote-cancel").label("Close").small().ghost().on_click(cx.listener(|this, _, _, cx| {
                        this.remote_of = None;
                        cx.notify();
                    }))),
            )
    }
}

/* === Public Functions === */

/// `1 graph`, `2 graphs`: a count with its noun in the right number.
pub fn count(value: usize, one: &str, many: &str) -> String {
    format!("{value} {}", if value == 1 { one } else { many })
}

/* === Private Functions === */

/* === Tests === */

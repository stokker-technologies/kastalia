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
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kastalia_registry::Auth;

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
                let editing = self.remote_of.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(&graph.name));
                let (open, remove, remote) = (graph.name.clone(), graph.name.clone(), graph.name.clone());
                let where_ = graph
                    .remote
                    .as_ref()
                    .map_or_else(|| "Local only".to_owned(), |remote| format!("Syncs with {} as {}", remote.url, remote.account));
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
                                    .on_click(cx.listener(move |this, _, window, cx| this.confirm_remove(&remove, window, cx))),
                            ),
                    )
                    .child(div().font_family(MONO).text_size(ui(12.)).text_color(palette.muted).child(graph.path.display().to_string()))
                    .child(div().text_size(ui(13.)).text_color(palette.faint).child(where_))
                    .when(editing, |card| card.child(self.render_remote_form(cx)))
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

    /// Asks how to remove a graph: forget it, or delete it with all its data after typing its name.
    pub(crate) fn confirm_remove(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_confirm.update(cx, |input, cx| input.set_value("", window, cx));
        let (outliner, name) = (cx.entity().downgrade(), name.to_owned());
        crate::dialog::open(window, cx, "Remove Graph", move |_, cx| {
            let Some(entity) = outliner.upgrade() else { return div().into_any_element() };
            let this = entity.read(cx);
            let palette = this.palette;
            let typed = this.delete_confirm.read(cx).value().trim().to_owned();
            let confirmed = typed == name;
            let (forget, delete) = (entity.downgrade(), entity.downgrade());
            let (forget_name, delete_name) = (name.clone(), name.clone());
            v_stack()
                .gap_2()
                .text_size(ui(14.))
                .child(div().child(format!("Remove {name} from the list, keeping its files, or delete it and all its data.")))
                .child(h_stack().justify_end().child(Button::new("remove-forget").label("Remove From List").small().outline().on_click(
                    move |_, window, cx| {
                        window.close_dialog(cx);
                        forget.update(cx, |this, cx| this.forget_graph(&forget_name, cx)).ok();
                    },
                )))
                .child(div().pt_2().child(label("Delete Graph and All Data", &palette)))
                .child(div().text_size(ui(13.)).text_color(palette.muted).child(format!(
                    "Moves the database, attached files and backups to the trash, and forgets its remote secret. Type {name} to confirm."
                )))
                .child(Input::new(&this.delete_confirm).small())
                .child(h_stack().justify_end().child(
                    Button::new("remove-delete").label("Delete Graph and All Data").small().danger().disabled(!confirmed).on_click(
                        move |_, window, cx| {
                            window.close_dialog(cx);
                            delete.update(cx, |this, cx| this.delete_graph(&delete_name, cx)).ok();
                        },
                    ),
                ))
                .into_any_element()
        });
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
                    .text_size(ui(13.))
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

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
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use kastalia_registry::{Auth, Remote};

// Local Imports
use crate::add_graph::AddMode;
use crate::app::Outliner;
use crate::components::{LIST_ROW, ListRow, LongList, h_stack, icon, label, matches_words, v_stack};
use crate::page::column;
use crate::theme::{mono_family, ui};
use crate::views::{empty, heading};

/* === Constants === */

/// Lists longer than this get a filter line.
pub(crate) const FILTER_FROM: usize = 8;

/// The window height above and below the Graphs view's list: the toolbar, heading, library and filter.
const RESERVED: f32 = 340.;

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
        column(cx)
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
            .when(total > 0, |page| {
                page.child(
                    div().pt_4().child(
                        LongList::new(
                            "graph-rows",
                            shown,
                            LIST_ROW,
                            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                let graphs = this.shown_graphs(cx);
                                graphs[range.clone()]
                                    .iter()
                                    .zip(range)
                                    .map(|((index, graph), row)| this.render_graph_row(row, *index, graph, cx))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .fill_window(RESERVED)
                        .empty("No graph matches the filter."),
                    ),
                )
            })
    }

    /// The registered graphs whose names hold the filter's text, with their places in the registry.
    pub(crate) fn shown_graphs(&self, cx: &App) -> Vec<(usize, kastalia_registry::Graph)> {
        let filter = self.graph_filter.read(cx).value();
        self.registry
            .graphs
            .iter()
            .enumerate()
            .filter(|(_, graph)| matches_words(&filter, &[&graph.name]))
            .map(|(index, graph)| (index, graph.clone()))
            .collect()
    }

    /// The graph at `index` of the registry, drawn as row `row` of the list: the default star, its
    /// name, where it syncs and its folder, and Open, Disconnect and Remove.
    fn render_graph_row(&self, row: usize, index: usize, graph: &kastalia_registry::Graph, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let current = graph.name.eq_ignore_ascii_case(&self.graph_name);
        let default = self.registry.is_default(&graph.name);
        let star = graph.name.clone();
        let (open, remove, disconnect, rename) = (graph.name.clone(), graph.name.clone(), graph.name.clone(), graph.name.clone());
        let where_ = if graph.remotes.is_empty() {
            "On this device".to_owned()
        } else {
            graph
                .remotes
                .iter()
                .map(|remote| {
                    let mut description = describe_remote(remote);
                    if current && let Some(state) = self.peers.describe(remote) {
                        description.push_str(&format!(" / {state}"));
                    }
                    description
                })
                .collect::<Vec<_>>()
                .join("  |  ")
        };
        let star = div()
            .id(("graph-default", index))
            .cursor_pointer()
            .when(!default, |star| star.opacity(0.).group_hover("graph-row", |style| style.opacity(1.)))
            .child(icon(if default { "star-fill" } else { "star" }, if default { palette.bronze } else { palette.faint }, 16.))
            .tooltip(move |window, cx| Tooltip::new(if default { "Default Graph" } else { "Set as Default Graph" }).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.set_default_graph(&star, cx)));
        // The Open Graph Can Be Removed When Another Can Take Its Place; the Only Graph Cannot.
        let removable = !current || self.fallback_graph(&graph.name).is_some();
        let open = match current {
            true => label("Current", &palette).into_any_element(),
            false => Button::new(("graph-open", index))
                .label("Open")
                .small()
                .outline()
                .on_click(cx.listener(move |this, _, window, cx| this.switch_graph(&open, window, cx)))
                .into_any_element(),
        };
        let held = current.then(|| self.workspace.store().graph_keys().is_ok_and(|keys| !keys.is_empty()));
        let mut row = ListRow::new(row, graph.name.clone()).detail(format!("{where_} · {}", graph.path.display())).leading(star);
        if let Some(badge) = crate::security::encryption_badge(("graph-encrypted", index), graph, held, &palette) {
            row = row.trailing(badge);
        }
        let row = row.trailing(open);
        let mut row = row.trailing(
            Button::new(SharedString::from(format!("publish-{}", graph.name)))
                .label("Publish")
                .small()
                .outline()
                .tooltip("Sync this graph with another server")
                .on_click(cx.listener(move |this, _, window, cx| this.open_publish(&disconnect, window, cx))),
        );
        let choices: Vec<_> = graph.remotes.iter().filter(|r| r.auth != Auth::Invite).cloned().collect();
        if !choices.is_empty() {
            let name = graph.name.clone();
            let outliner = cx.entity().downgrade();
            let button = Button::new(SharedString::from(format!("disconnect-{name}")))
                .label("Disconnect")
                .small()
                .outline()
                .tooltip("Stop syncing with one server and keep this graph on this device");
            row = if let [remote] = choices.as_slice() {
                let remote = remote.clone();
                row.trailing(button.on_click(cx.listener(move |this, _, window, cx| this.disconnect_remote(&name, &remote, window, cx))))
            } else {
                row.trailing(button.dropdown_caret(true).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    choices.iter().fold(menu, |menu, remote| {
                        let (outliner, name, remote) = (outliner.clone(), name.clone(), remote.clone());
                        let title = format!("{} ({})", remote.host(), remote.who());
                        menu.item(PopupMenuItem::new(title).on_click(move |_, window, cx| {
                            outliner.update(cx, |this, cx| this.disconnect_remote(&name, &remote, window, cx)).ok();
                        }))
                    })
                }))
            };
        }
        let row = row.trailing(
            Button::new(("graph-rename", index))
                .label("Rename")
                .small()
                .ghost()
                .on_click(cx.listener(move |this, _, window, cx| this.open_rename_graph(&rename, window, cx))),
        );
        div()
            .group("graph-row")
            .child(
                row.trailing(
                    Button::new(("graph-remove", index))
                        .label("Remove")
                        .small()
                        .ghost()
                        .disabled(!removable)
                        .when(!removable, |button| button.tooltip("Add another graph before removing the only one"))
                        .on_click(cx.listener(move |this, _, window, cx| this.confirm_remove(&remove, window, cx))),
                ),
            )
            .into_any_element()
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
                            .font_family(mono_family())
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

    /// Asks for a new name for the graph `name`.
    pub(crate) fn open_rename_graph(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(graph) = self.registry.get(name).cloned() else { return };
        self.add_error = None;
        self.add_name.update(cx, |input, cx| input.set_value(graph.name.clone(), window, cx));
        let outliner = cx.entity().downgrade();
        let (body, confirm, run) = (outliner.clone(), outliner.clone(), outliner);
        let (old, body_name) = (graph.name.clone(), graph.name.clone());
        let synced = (!graph.remotes.is_empty()).then(|| graph.remotes.iter().map(Remote::host).collect::<Vec<_>>().join(", "));
        crate::dialog::Form::new("Rename Graph", move |window, cx| {
            run.update(cx, |this, cx| {
                let to = this.add_name.read(cx).value().trim().to_owned();
                if this.rename_graph(&old, &to, cx) {
                    window.close_dialog(cx);
                }
            })
            .ok();
        })
        .body(move |_, cx| {
            let Some(this) = body.upgrade() else { return div().into_any_element() };
            let this = this.read(cx);
            let palette = this.palette;
            let open = body_name.eq_ignore_ascii_case(&this.graph_name);
            let note = match (&synced, open) {
                (Some(server), _) => format!("Only its name on this device changes. On {server} it keeps its own name."),
                (None, true) => "Its folder keeps its name while the graph is open.".to_owned(),
                (None, false) => "Its folder is renamed too, when it is named after the graph.".to_owned(),
            };
            v_stack()
                .gap_2()
                .text_size(ui(14.))
                .child(Input::new(&this.add_name).small())
                .child(div().text_size(ui(12.)).text_color(palette.faint).child(note))
                .when_some(this.add_error.clone(), |body, error| {
                    body.child(div().text_size(ui(13.)).text_color(palette.danger).child(error))
                })
                .into_any_element()
        })
        .confirm(move |cx| {
            let this = confirm.upgrade()?;
            let empty = this.read(cx).add_name.read(cx).value().trim().is_empty();
            Some(crate::dialog::Confirm::primary("Rename").enabled(!empty))
        })
        .keep_open()
        .open(window, cx);
        self.add_name.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Renames the graph `name` to `to`, with everything kept under its name: its sign-ins, its
    /// recent pages, its approved agents and whether it opens on start. A closed graph's own folder
    /// is renamed too. Whether it was renamed; a failure shows in the dialog.
    pub(crate) fn rename_graph(&mut self, name: &str, to: &str, cx: &mut Context<Self>) -> bool {
        if self.refuse_deleting(name, cx) {
            return false;
        }
        let open = name.eq_ignore_ascii_case(&self.graph_name);
        let Some(was) = self.registry.get(name).map(|graph| graph.name.clone()) else { return false };
        let renamed = match self.registry.rename(name, to, !open) {
            Ok(graph) => graph.clone(),
            Err(error) => {
                self.add_error = Some(error.to_string());
                cx.notify();
                return false;
            }
        };
        let old = self.settings_key(name);
        for remote in &renamed.remotes {
            let (from, into) = (remote.secret_key(&was), remote.secret_key(&renamed.name));
            if let Some(secret) = self.secrets.get(&from)
                && from != into
            {
                match self.secrets.set(&into, &secret) {
                    Ok(_) => {
                        if let Err(error) = self.secrets.delete(&from) {
                            tracing::warn!(%error, "cannot delete a renamed graph's old secret");
                        }
                    }
                    Err(error) => tracing::warn!(%error, "cannot move a renamed graph's secret"),
                }
            }
        }
        if let Some(recent) = self.settings.recent.remove(&old) {
            self.settings.recent.insert(renamed.name.clone(), recent);
        }
        if let Some(agents) = self.settings.agents.remove(&old) {
            self.settings.agents.insert(renamed.name.clone(), agents);
        }
        if let Some(pair) = self.settings.translate.remove(&old) {
            self.settings.translate.insert(renamed.name.clone(), pair);
        }
        if let Some(filter) = self.settings.graph_view.remove(&old) {
            self.settings.graph_view.insert(renamed.name.clone(), filter);
        }
        if self.settings.graph.as_deref().is_some_and(|graph| graph.eq_ignore_ascii_case(name)) {
            self.settings.graph = Some(renamed.name.clone());
        }
        if open {
            self.graph_name.clone_from(&renamed.name);
        }
        self.save_registry();
        self.save_settings();
        self.add_error = None;
        self.inform(format!("Renamed {was} to {}.", renamed.name));
        cx.notify();
        true
    }

    /// The name `name` is stored under in the settings and the keychain: the graph's own spelling.
    fn settings_key(&self, name: &str) -> String {
        let keys = self.settings.recent.keys().chain(self.settings.agents.keys());
        keys.chain(self.settings.graph.iter()).find(|key| key.eq_ignore_ascii_case(name)).cloned().unwrap_or_else(|| name.to_owned())
    }

    /// The graph to open in place of `name` when `name` is removed while open: the default graph,
    /// or else the first other one on the list.
    pub(crate) fn fallback_graph(&self, name: &str) -> Option<String> {
        let others = || self.registry.graphs.iter().filter(|graph| !graph.name.eq_ignore_ascii_case(name));
        others().find(|graph| self.registry.is_default(&graph.name)).or_else(|| others().next()).map(|graph| graph.name.clone())
    }

    /// Opens another graph when `name` is the open one, so it can be removed. Whether `name` is no
    /// longer open: false when there is no other graph or the open one cannot be left yet.
    fn leave_graph(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !name.eq_ignore_ascii_case(&self.graph_name) {
            return true;
        }
        let Some(fallback) = self.fallback_graph(name) else {
            self.status = Some("Add another graph before removing the only one.".into());
            cx.notify();
            return false;
        };
        self.switch_graph(&fallback, window, cx);
        !name.eq_ignore_ascii_case(&self.graph_name)
    }

    /// Asks how to remove a graph. A local graph comes off the list with its files kept, or is
    /// deleted with all its data; a graph synced with a server leaves this device only, or is
    /// deleted everywhere. Only the permanent choice asks for the graph's name. Removing the open
    /// graph opens the default graph, or another one, first.
    pub(crate) fn confirm_remove(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_confirm.update(cx, |input, cx| input.set_value("", window, cx));
        self.removal = Removal::default();
        let servers =
            self.registry.get(name).into_iter().flat_map(|g| &g.remotes).filter(|r| r.is_server()).map(Remote::host).collect::<Vec<_>>();
        let server = (!servers.is_empty()).then(|| servers.join(", "));
        let synced = server.is_some();
        let outliner = cx.entity().downgrade();
        let (body, confirm, run) = (outliner.clone(), outliner.clone(), outliner);
        let (name, confirm_name, run_name) = (name.to_owned(), name.to_owned(), name.to_owned());
        crate::dialog::Form::new("Remove Graph", move |window, cx| {
            run.update(cx, |this, cx| {
                if !this.leave_graph(&run_name, window, cx) {
                    return;
                }
                match (this.removal, synced) {
                    (Removal::Keep, false) => this.forget_graph(&run_name, cx),
                    (Removal::Destroy, false) => this.delete_graph(&run_name, format!("Deleted {run_name}; its data is in the trash."), cx),
                    (Removal::Keep, true) => this.leave_server_graph(&run_name, cx),
                    (Removal::Destroy, true) => this.delete_server_graph(&run_name, window, cx),
                }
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

    /// The graph that opens in place of `name` when it is removed, if `name` is the open one.
    fn replacing(&self, name: &str) -> Option<String> {
        name.eq_ignore_ascii_case(&self.graph_name).then(|| self.fallback_graph(name)).flatten()
    }

    /// The Remove Graph dialog's body: the two ways to remove `name`, and the name to type for the
    /// permanent one. `server` names the server a synced graph lives on.
    fn render_remove(&self, name: &str, server: Option<&str>, outliner: WeakEntity<Self>, _: &App) -> AnyElement {
        let palette = self.palette;
        let multiple = self.registry.get(name).is_some_and(|g| g.remotes.len() > 1);
        let removal = self.removal;
        let (keep, destroy) = Removal::labels(server.is_some());
        let (keep_text, destroy_text) = match server {
            None => (
                "Kastalia forgets it. Its folder and files stay where they are, so Add Graph can open it again.".to_owned(),
                "Moves the database, attached files and backups to the trash, and forgets its sign-in.".to_owned(),
            ),
            Some(server) => (
                format!(
                    "Stops syncing it here and moves this copy to the trash. It stays on {server}, so Add Graph > From Server can bring it back."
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
            .when_some(self.replacing(name), |body, fallback| {
                body.child(
                    div()
                        .text_size(ui(13.))
                        .text_color(palette.muted)
                        .child(format!("{name} is open, so Kastalia opens {fallback} first.")),
                )
            })
            .child(
                RadioGroup::vertical("removal")
                    .selected_index(Some(removal as usize))
                    .child(option("removal-keep", keep, keep_text))
                    .when(!multiple, |group| group.child(option("removal-destroy", destroy, destroy_text)))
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
        _ => format!("Not signed in to {}. Sign in again with File > Add Server….", remote.host()),
    }
}

/* === Tests === */

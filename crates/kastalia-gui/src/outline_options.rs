/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Two outline settings under Settings > Editor: Collapse Blocks by Default folds every block with
// children when a page opens, and Delete Empty Journals removes past journal days nobody wrote in.
// Both change the graph as upkeep, outside the undo history: opening a page or a graph is not an
// edit to take back, and a deleted journal comes back by itself when its day is opened again.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use kastalia_domain::edits::{DeleteNode, Op, Patch};
use kastalia_domain::{CollapseBlocks, Graph, Index, Kind, NodeId};
use kastalia_runtime::UPKEEP;

/* === Implementations === */

impl Outliner {
    /// Turns Collapse Blocks by Default on or off.
    pub(crate) fn set_collapse_by_default(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.editor.collapsed = on;
        self.save_settings();
        cx.notify();
    }

    /// Turns Delete Empty Journals on or off; turning it on clears them at once.
    pub(crate) fn set_prune_journals(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.editor.prune_journals = on;
        self.save_settings();
        if on {
            self.prune_journals();
        }
        cx.notify();
    }

    /// Folds every open block with children on `page`, when Collapse Blocks by Default is on, or
    /// when the page's own setting says so.
    pub(crate) fn collapse_on_open(&mut self, page: NodeId) {
        let own = self.workspace.read(|graph| graph.node(page).and_then(kastalia_domain::layout::collapse));
        if !own.unwrap_or(self.settings.editor.collapsed) {
            return;
        }
        let blocks: Vec<NodeId> = self.workspace.read(|graph| {
            graph
                .subtree(page)
                .into_iter()
                .filter(|id| graph.node(*id).is_some_and(|node| node.kind == Kind::Block && !node.children.is_empty() && !node.collapsed))
                .collect()
        });
        if blocks.is_empty() {
            return;
        }
        if let Err(error) = self.workspace.apply_as(UPKEEP, CollapseBlocks { blocks, collapsed: true }) {
            tracing::warn!(%error, "cannot fold the page's blocks");
        }
    }

    /// Deletes past journal days nobody wrote in, when Delete Empty Journals is on.
    pub(crate) fn prune_journals(&mut self) {
        if !self.settings.editor.prune_journals {
            return;
        }
        let before = kastalia_runtime::journal::key(kastalia_runtime::journal::today().previous_day().unwrap_or(time::Date::MIN));
        let empty = self.workspace.read(|graph| empty_journals(graph, self.workspace.index(), before));
        if empty.is_empty() {
            return;
        }
        let count = empty.len();
        let ops = empty.into_iter().map(|page| Op::Delete(DeleteNode { node: page })).collect();
        match self.workspace.apply_as(UPKEEP, Patch { ops }) {
            Ok(()) => tracing::info!(count, "deleted empty journal days"),
            Err(error) => tracing::warn!(%error, "cannot delete empty journal days"),
        }
    }
}

/* === Public Functions === */

/// Journal pages of days before `before` (a `YYYYMMDD` key) with nothing in them: no properties, no
/// files and blocks with no text, and no block referencing them.
pub(crate) fn empty_journals(graph: &Graph, index: &Index, before: u32) -> Vec<NodeId> {
    graph
        .journals()
        .into_iter()
        .filter(|page| {
            let Some(node) = graph.node(*page) else { return false };
            node.journal.is_some_and(|day| day < before)
                && node.properties.is_empty()
                && node.files.is_empty()
                && index.reference_count(*page) == 0
                && graph.subtree(*page).into_iter().skip(1).all(|id| {
                    graph
                        .node(id)
                        .is_some_and(|block| block.content.trim().is_empty() && block.properties.is_empty() && block.files.is_empty())
                })
        })
        .collect()
}

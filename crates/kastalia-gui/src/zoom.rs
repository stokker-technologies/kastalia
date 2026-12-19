/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Zooming into a block and folding many blocks at once. A click on a bullet, or Alt+. while a block
// is edited or selected, shows that block alone with its children, under a trail of the page and the
// blocks above it; Alt+, steps back out one level. Ctrl+Up and Ctrl+Down fold and unfold the edited
// or selected blocks, and View > Collapse All Blocks and Expand All Blocks fold the whole page, each
// as one step that a single Undo reverts.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::{JOURNAL_DAYS, Outliner, Route, key};
use crate::components::{h_stack, v_stack};
use crate::page::column;
use crate::theme::ui;
use kastalia_domain::markup::plain;
use kastalia_domain::{CollapseBlocks, Kind, NodeId};

/* === Constants === */

/// The most characters of a block's text a trail step shows.
const STEP_CHARS: usize = 40;

/* === Macros === */

gpui_kit::actions!(kastalia, [ZoomIn, ZoomOut, CollapseBlock, ExpandBlock, CollapseAll, ExpandAll]);

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// The page the main column shows, also while it is zoomed into one of its blocks.
    pub(crate) fn shown_page(&self) -> Option<NodeId> {
        match self.route {
            Route::Page(page) => Some(page),
            Route::Block(block) => self.workspace.read(|graph| graph.page_of(block)),
            _ => None,
        }
    }

    /// Shows `block` alone with its children.
    pub(crate) fn zoom_into(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.read(|graph| graph.node(block).is_some_and(|node| node.kind == Kind::Block)) {
            self.navigate(Route::Block(block), window, cx);
        }
    }

    /// Zooms into the edited block, or the first selected one.
    pub(crate) fn zoom_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = self.editing.or_else(|| self.selected_roots().first().copied()) {
            self.zoom_into(block, window, cx);
        }
    }

    /// Steps out to the zoomed block's parent block, or to its page.
    pub(crate) fn zoom_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Route::Block(block) = self.route else { return };
        let up = self.workspace.read(|graph| {
            let id = graph.node(block)?.parent?;
            Some(match graph.node(id)?.kind {
                Kind::Block => Route::Block(id),
                Kind::Page => Route::Page(id),
            })
        });
        if let Some(route) = up {
            self.navigate(route, window, cx);
        }
    }

    /// Folds or unfolds the edited or selected blocks that have children.
    pub(crate) fn fold_current(&mut self, collapsed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut blocks = self.selected();
        if blocks.is_empty() {
            blocks.extend(self.editing);
        }
        if self.editing.is_some() && !self.commit_text(window, cx) {
            return cx.notify();
        }
        self.fold(blocks, collapsed, cx);
    }

    /// Folds or unfolds every block with children in the shown page, zoomed block or journal days.
    pub(crate) fn fold_all(&mut self, collapsed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.commit_text(window, cx) {
            return cx.notify();
        }
        let roots: Vec<NodeId> = match self.route {
            Route::Page(page) => vec![page],
            Route::Block(block) => vec![block],
            Route::Journals => self.derived.journals(&self.workspace).iter().take(JOURNAL_DAYS).copied().collect(),
            _ => Vec::new(),
        };
        let blocks: Vec<NodeId> = self.workspace.read(|graph| roots.iter().flat_map(|root| graph.subtree(*root)).collect());
        // A Zoomed Block Stays Open: Folding It Would Leave Nothing to Show.
        let zoomed = match self.route {
            Route::Block(block) => Some(block),
            _ => None,
        };
        self.fold(blocks.into_iter().filter(|block| Some(*block) != zoomed).collect(), collapsed, cx);
    }

    /// Folds or unfolds those of `blocks` that have children and are not that way already.
    fn fold(&mut self, blocks: Vec<NodeId>, collapsed: bool, cx: &mut Context<Self>) {
        let blocks: Vec<NodeId> = self.workspace.read(|graph| {
            blocks
                .into_iter()
                .filter(|block| {
                    graph
                        .node(*block)
                        .is_some_and(|node| node.kind == Kind::Block && !node.children.is_empty() && node.collapsed != collapsed)
                })
                .collect()
        });
        if blocks.is_empty() {
            return;
        }
        let result = self.workspace.apply(CollapseBlocks { blocks, collapsed });
        self.report(result);
        cx.notify();
    }

    /// A zoomed block: the trail to it, then it and its children as the page's outline.
    pub(crate) fn render_zoom(&self, block: NodeId, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let trail = self.workspace.read(|graph| {
            let mut steps = Vec::new();
            let mut current = graph.node(block).and_then(|node| node.parent);
            while let Some((id, node)) = current.and_then(|id| Some((id, graph.node(id)?))) {
                let text = match node.kind {
                    Kind::Page => kastalia_domain::namespace::display(&graph.short_title(id)),
                    Kind::Block => step_text(&node.content),
                };
                steps.push((id, node.kind, text));
                current = node.parent;
            }
            steps.reverse();
            (graph.node(block).is_some()).then_some(steps)
        });
        let Some(trail) = trail else { return column().child("This block no longer exists.").into_any_element() };
        let visible = self.workspace.read(|graph| graph.visible(block));
        column()
            .pt_10()
            .child(h_stack().id("zoom-trail").gap_1p5().flex_wrap().pb_4().text_size(ui(13.)).text_color(palette.muted).children(
                trail.into_iter().enumerate().flat_map(|(position, (id, kind, text))| {
                    let route = match kind {
                        Kind::Page => Route::Page(id),
                        Kind::Block => Route::Block(id),
                    };
                    let step = div()
                        .id(("zoom-step", key(id)))
                        .test_support()
                        .cursor_pointer()
                        .hover(|step| step.text_color(palette.link))
                        .child(text)
                        .on_click(cx.listener(move |this, _, window, cx| this.navigate(route, window, cx)))
                        .into_any_element();
                    let separator = (position > 0).then(|| crate::components::crumb_separator(&palette).into_any_element());
                    separator.into_iter().chain(std::iter::once(step))
                }),
            ))
            .child(
                v_stack()
                    .id(("zoomed", key(block)))
                    .child(self.render_block(block, 0, cx))
                    .children(visible.into_iter().map(|(id, depth)| self.render_block(id, depth + 1, cx))),
            )
            .into_any_element()
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// A block's first line as plain text, cut short for the trail.
fn step_text(content: &str) -> String {
    let text = plain(content);
    let line = text.lines().find(|line| !line.trim().is_empty()).unwrap_or("Untitled").trim();
    let mut out: String = line.chars().take(STEP_CHARS).collect();
    if line.chars().count() > STEP_CHARS {
        out.push('…');
    }
    out
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn trail_steps_are_short_plain_first_lines() {
        assert_eq!(step_text("*Plan* for [[Acme]]\nmore"), "Plan for Acme");
        assert_eq!(step_text(""), "Untitled");
        assert_eq!(step_text(&"a".repeat(50)).chars().count(), STEP_CHARS + 1);
    }
}

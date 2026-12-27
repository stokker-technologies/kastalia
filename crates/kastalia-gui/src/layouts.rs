/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Column and grid layouts: a block written as `#columns(2)` or `#grid(columns: 3)` lays its child
// blocks out side by side, one column or cell each, every one an ordinary block edited in place.
// The layout block's bullet is the one that stays in sight: its label shows while the pointer is on
// its row, and a column's own bullet while the pointer is in the column.
// Columns wrap under each other once the page is too narrow for them, at any text size.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner, key};
use crate::components::{CELL_GROUP, INDENT, h_stack, icon, indent_guides, v_stack};
use crate::files::Row;
use crate::theme::{line_px, ui};
use kastalia_domain::NodeId;
use kastalia_domain::edits::{ImportedBlock, PasteBlocks};
use kastalia_domain::markup::{self, LayoutKind};
use kastalia_domain::order;

/* === Constants === */

/// The narrowest a column gets before the columns wrap under each other.
const COLUMN_MIN: f32 = 200.;

/// The narrowest a grid cell gets before the cells wrap into more rows.
const CELL_MIN: f32 = 140.;

/// The space between columns and between cells.
const GUTTER: f32 = 8.;

/* === Implementations === */

impl Outliner {
    /// How `id` lays out its children, if it is a layout block whose children are open.
    pub(crate) fn layout_of(&self, id: NodeId) -> Option<(LayoutKind, usize)> {
        self.workspace.read(|graph| {
            let node = graph.node(id).filter(|node| !node.collapsed && !node.children.is_empty())?;
            markup::layout(&node.content).map(|layout| (layout.kind, layout.tracks))
        })
    }

    /// The layout block of `row` and the blocks inside it: the block's own row, then its children
    /// side by side, each with its own subtree nested inside it.
    pub(crate) fn render_layout(
        &self, row: &Row, (kind, tracks): (LayoutKind, usize), hosts: &[NodeId], cx: &mut Context<Self>,
    ) -> AnyElement {
        let (id, depth) = (row.block, row.depth);
        let palette = self.palette;
        let mut cells: Vec<Vec<(NodeId, usize)>> = Vec::new();
        for &(child, level) in &row.inside {
            if level == depth + 1 || cells.is_empty() {
                cells.push(Vec::new());
            }
            if let Some(cell) = cells.last_mut() {
                cell.push((child, level.saturating_sub(depth + 1)));
            }
        }
        let min = match kind {
            LayoutKind::Columns => COLUMN_MIN,
            LayoutKind::Grid => CELL_MIN,
        };
        let share = relative(1. / tracks as f32);
        let head = self.render_block_in(row, hosts, cx);
        let cells: Vec<_> = cells
            .into_iter()
            .map(|cell| {
                let lead = cell[0].0;
                let mut rows = self.rows(&cell);
                if let Some(first) = rows.first_mut() {
                    first.cell = true;
                }
                // The Gutter Is Padding Inside Each Share, So the Shares Add Up to the Full Width.
                div()
                    .id(("cell", key(lead)))
                    .group(CELL_GROUP)
                    .flex_basis(share)
                    .min_w(ui(min))
                    .when(kind == LayoutKind::Columns, |cell| cell.flex_grow(1.))
                    .flex_shrink_0()
                    .p(ui(GUTTER / 2.))
                    .child(
                        v_stack()
                            .h_full()
                            .py_1()
                            .pr_1()
                            .rounded_md()
                            .border_1()
                            .border_color(palette.rule.opacity(0.7))
                            .children(rows.iter().map(|row| self.render_row(row, hosts, cx))),
                    )
            })
            .collect();
        v_stack()
            .id(("layout", key(id)))
            .w_full()
            .child(head)
            .child(
                div()
                    .relative()
                    .w_full()
                    .pl(px((depth + 1) as f32 * INDENT - GUTTER / 2.))
                    .children(indent_guides(depth + 1, &palette))
                    .child(div().flex().flex_row().flex_wrap().w_full().items_stretch().children(cells)),
            )
            .into_any_element()
    }

    /// What a layout block shows at rest: what it lays out and how, and a button adding a column
    /// or cell. A press elsewhere edits the call. While its columns are `drawn` they say as much, so
    /// it shows only on hover.
    pub(crate) fn render_layout_head(
        &self, id: NodeId, kind: LayoutKind, tracks: usize, drawn: bool, cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = self.palette;
        let (glyph, what, add) = match kind {
            LayoutKind::Columns => ("columns-2", format!("{tracks} Columns"), "Add Column"),
            LayoutKind::Grid => ("layout-grid", format!("Grid of {tracks} Columns"), "Add Cell"),
        };
        h_stack()
            .id(("layout-head", key(id)))
            .group("layout-head")
            .h(line_px(cx))
            .gap_1p5()
            .text_size(ui(12.))
            .text_color(palette.faint)
            .cursor_text()
            .when(drawn, |head| head.opacity(0.).group_hover("block", |head| head.opacity(1.)))
            .child(icon(glyph, palette.faint, 13.))
            .child(what)
            .child(
                h_stack()
                    .id(("layout-add", key(id)))
                    .test_support()
                    .gap_1()
                    .px_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .invisible()
                    .group_hover("layout-head", |add| add.visible())
                    .hover(move |add| add.bg(palette.plate).text_color(palette.ink))
                    .child(icon("plus", palette.muted, 12.))
                    .child(add)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.append_block(id, window, cx);
                        }),
                    ),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.edit(id, Caret::End, window, cx);
                }),
            )
            .into_any_element()
    }

    /// Makes `block` the layout `call` with `cells` new children after any it has, as one step,
    /// moves the text it had into the first, and edits that one.
    pub(crate) fn make_layout(
        &mut self, block: NodeId, call: &str, cells: usize, text: String, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let paste = self.workspace.read(|graph| {
            let node = graph.node(block)?;
            let mut before = node.children.last().and_then(|child| graph.node(*child)).map(|child| child.order.clone());
            let blocks: Vec<ImportedBlock> = (0..cells)
                .map(|index| {
                    let order = order::between(before.as_deref(), None);
                    before = Some(order.clone());
                    ImportedBlock {
                        id: NodeId::generate(),
                        parent: block,
                        order,
                        content: if index == 0 { text.clone() } else { String::new() },
                        collapsed: false,
                        properties: Vec::new(),
                    }
                })
                .collect();
            Some(PasteBlocks {
                block,
                content: call.to_owned(),
                properties: Vec::new(),
                blocks,
            })
        });
        let Some(paste) = paste else { return };
        let first = paste.blocks.first().map(|cell| cell.id);
        self.stop_editing();
        let result = self.workspace.apply(paste);
        if self.report(result).is_some()
            && let Some(first) = first
        {
            self.edit(first, Caret::End, window, cx);
        }
        cx.notify();
    }
}

/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Dragging blocks by their bullets. A drag carries the block, or the whole selection when the block is
// selected, with everything beneath. Over another block, the upper half drops before it and the lower
// half after it, or beneath it as its first child when the pointer is well to the right of its bullet;
// a line shows where. A drop is one `MoveBlocks` edit, so one undo puts the blocks back. Blocks can move
// to another page shown beside, such as one in the right sidebar.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::INDENT;
use crate::theme::{Palette, ui};
use kastalia_domain::{MoveBlock, MoveBlocks, NodeId, order};

/* === Constants === */

/// How far right of a block's text start the pointer must be to drop beneath it.
const NEST_OFFSET: f32 = 56.;

/// The width of the bullet column before a block's text, from the row's indent.
const TEXT_START: f32 = 34.;

/* === Structs === */

/// The blocks a drag carries, and what its preview says.
#[derive(Clone, Debug)]
pub struct DraggedBlocks {
    pub blocks: Vec<NodeId>,
    pub label: SharedString,
    pub palette: Palette,
}

/* === Enums === */

/// Where dragged blocks land relative to the block under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Before,
    After,
    Child,
}

/* === Implementations === */

impl Render for DraggedBlocks {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        div()
            .px_2()
            .py_1()
            .max_w(px(360.))
            .truncate()
            .rounded_md()
            .bg(palette.ground)
            .border_1()
            .border_color(palette.accent)
            .shadow_md()
            .text_size(ui(13.))
            .text_color(palette.ink)
            .child(self.label.clone())
    }
}

impl Outliner {
    /// What a drag from `block`'s bullet carries: the selection when `block` is in it, else the block.
    pub(crate) fn dragged(&self, block: NodeId) -> DraggedBlocks {
        let blocks = match self.selected_now.contains(&block) {
            true => self.selected_roots(),
            false => vec![block],
        };
        let first = self
            .workspace
            .read(|graph| graph.node(blocks[0]).map(|node| kastalia_domain::markup::plain(&node.content)).unwrap_or_default());
        let first = first.lines().next().unwrap_or_default().trim().to_owned();
        let label = match blocks.len() {
            1 if first.is_empty() => "1 Block".to_owned(),
            1 => first,
            count => format!("{count} Blocks"),
        };
        DraggedBlocks {
            blocks,
            label: label.into(),
            palette: self.palette,
        }
    }

    /// Follows a drag over `target`, shown at `depth`: where it would drop, from the pointer's place in
    /// the row's `bounds`.
    pub(crate) fn drag_over_block(
        &mut self, target: NodeId, depth: usize, dragged: &DraggedBlocks, position: Point<Pixels>, bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !bounds.contains(&position) {
            return;
        }
        let inside = self.workspace.read(|graph| dragged.blocks.iter().any(|block| graph.is_within(target, *block)));
        let place = if inside {
            None
        } else {
            let text_start = bounds.left() + px(depth as f32 * INDENT + TEXT_START);
            Some(match position.y < bounds.top() + bounds.size.height / 2. {
                true => Place::Before,
                false if position.x > text_start + px(NEST_OFFSET) => Place::Child,
                false => Place::After,
            })
        };
        let next = place.map(|place| (target, place));
        if self.drop_target != next {
            self.drop_target = next;
            cx.notify();
        }
    }

    /// Drops `dragged` where the drag last pointed on `target`.
    pub(crate) fn drop_blocks(&mut self, target: NodeId, dragged: &DraggedBlocks, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.drop_target.take().filter(|(on, _)| *on == target).map(|(_, place)| place);
        let Some(place) = place else { return cx.notify() };
        self.commit_text(window, cx);
        let moves = self.workspace.read(|graph| moves(graph, &dragged.blocks, target, place));
        if let Some(moves) = moves {
            if place == Place::Child && self.workspace.read(|graph| graph.node(target).is_some_and(|node| node.collapsed)) {
                let result = self.workspace.apply(kastalia_domain::SetCollapsed { block: target, collapsed: false });
                self.report(result);
            }
            let result = self.workspace.apply(MoveBlocks { moves });
            self.report(result);
        }
        cx.notify();
    }
}

/* === Public Functions === */

/// The moves that put `blocks`, in order, at `place` beside or beneath `target`; `None` when the drop
/// lands in the blocks' own outline.
pub fn moves(graph: &kastalia_domain::Graph, blocks: &[NodeId], target: NodeId, place: Place) -> Option<Vec<MoveBlock>> {
    if blocks.iter().any(|block| graph.is_within(target, *block)) {
        return None;
    }
    let target_node = graph.node(target)?;
    let (parent, before, after) = match place {
        Place::Child => {
            let first = target_node.children.iter().find(|child| !blocks.contains(child)).and_then(|child| graph.node(*child));
            (target, None, first.map(|first| first.order.clone()))
        }
        Place::Before | Place::After => {
            let parent = target_node.parent?;
            let siblings: Vec<&kastalia_domain::Node> = graph
                .node(parent)?
                .children
                .iter()
                .filter(|child| !blocks.contains(child))
                .filter_map(|child| graph.node(*child))
                .collect();
            let at = siblings.iter().position(|sibling| std::ptr::eq(*sibling, target_node))?;
            match place {
                Place::Before => (parent, at.checked_sub(1).map(|before| siblings[before].order.clone()), Some(target_node.order.clone())),
                _ => (parent, Some(target_node.order.clone()), siblings.get(at + 1).map(|next| next.order.clone())),
            }
        }
    };
    let mut previous = before;
    Some(
        blocks
            .iter()
            .map(|block| {
                let order = order::between(previous.as_deref(), after.as_deref());
                previous = Some(order.clone());
                MoveBlock { block: *block, parent, order }
            })
            .collect(),
    )
}

/// The line that shows where a drop lands, inside a block row shown at `depth`.
pub fn drop_line(place: Place, depth: usize, palette: &Palette) -> Div {
    let indent = depth as f32 * INDENT + TEXT_START + if place == Place::Child { INDENT } else { 0. };
    let line = div().absolute().left(px(indent)).right_0().h(px(2.)).rounded_full().bg(palette.accent);
    match place {
        Place::Before => line.top(px(-1.)),
        Place::After | Place::Child => line.bottom(px(-1.)),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_domain::{CreatePage, Edit, Graph, InsertBlock};

    #[::core::prelude::v1::test]
    fn drops_land_before_after_or_beneath_and_never_inside_themselves() {
        let mut graph = Graph::default();
        let (page, a) = (NodeId::generate(), NodeId::generate());
        Edit::from(CreatePage {
            page,
            block: a,
            title: "Page".into(),
            journal: None,
        })
        .commit_to(&mut graph)
        .unwrap();
        let mut ids = vec![a];
        for _ in 0..3 {
            let block = NodeId::generate();
            let order = graph.order_at(page, ids.len(), None);
            Edit::from(InsertBlock {
                block,
                parent: page,
                order,
                content: String::new(),
            })
            .commit_to(&mut graph)
            .unwrap();
            ids.push(block);
        }
        let [a, b, c, d] = ids[..] else { unreachable!() };
        let apply = |graph: &mut Graph, moves: Vec<MoveBlock>| Edit::from(MoveBlocks { moves }).commit_to(graph).unwrap();
        let children = |graph: &Graph, id: NodeId| graph.node(id).unwrap().children.clone();

        let moved = moves(&graph, &[c, d], a, Place::Before).unwrap();
        apply(&mut graph, moved);
        assert_eq!(children(&graph, page), [c, d, a, b]);
        let moved = moves(&graph, &[c], b, Place::After).unwrap();
        apply(&mut graph, moved);
        assert_eq!(children(&graph, page), [d, a, b, c]);
        let moved = moves(&graph, &[a, b], c, Place::Child).unwrap();
        apply(&mut graph, moved);
        assert_eq!(children(&graph, page), [d, c]);
        assert_eq!(children(&graph, c), [a, b]);
        assert!(moves(&graph, &[c], a, Place::After).is_none(), "a block cannot drop inside its own outline");
    }
}

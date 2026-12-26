/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Selecting blocks and moving outlines through the clipboard. Escape while editing selects the block,
// Shift+Up and Shift+Down at the edge of its text select it and grow the selection, and a Shift+click
// selects from the edited or selected block to the clicked one. A selection is a run of visible
// blocks on one page; what it acts on is its top blocks, each with everything beneath it.
//
// Ctrl+A selects the edited block's text first and, pressed again once all of it is selected, every
// block on the page, or under the block zoomed into, as in Logseq; with blocks selected or none being
// edited, it selects them all at once.
//
// With blocks selected, Backspace or Delete deletes them, Tab and Shift+Tab indent and outdent them,
// Alt+Shift+Up and Down move them, Ctrl+C copies them as a bulleted outline, Ctrl+X cuts them, Enter
// edits the last one, Up and Down move a one-block selection and Escape clears it. Each of these is one
// undoable edit. Pasting an outline into a block, from Kastalia or anywhere else, makes blocks of it:
// the first goes in at the caret and the rest follow, as one `PasteBlocks` edit.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::input;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner};
use kastalia_domain::outline::{self, TextBlock};
use kastalia_domain::{DeleteBlocks, Kind, MoveBlock, MoveBlocks, NodeId};

/* === Constants === */

/// The predicate of the `[Selection]` keybinding table: the outliner carries `selecting` while blocks
/// are selected, and no text box or code editor has focus. A one-line box lets Enter through, so the
/// one that runs a palette command would edit the selected block as well.
pub const SELECTION_PREDICATE: &str = "selecting && !Input && !CodeBlock";

/* === Macros === */

gpui_kit::actions!(
    kastalia,
    [SelectUp, SelectDown, SelectAllBlocks, DeleteSelection, CopySelection, CutSelection, EditSelection, PasteOutline]
);

/* === Structs === */

/// A run of visible blocks on one page, from where it started to where it grew.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: NodeId,
    pub head: NodeId,
}

/* === Implementations === */

impl Outliner {
    /// The selected blocks in outline order, every one of them.
    pub(crate) fn selected(&self) -> Vec<NodeId> {
        let Some(selection) = self.selection else { return Vec::new() };
        let visible = self.workspace.read(|graph| graph.page_of(selection.anchor).map(|page| graph.visible(page)).unwrap_or_default());
        let at = |id: NodeId| visible.iter().position(|(block, _)| *block == id);
        let (Some(anchor), Some(head)) = (at(selection.anchor), at(selection.head)) else { return Vec::new() };
        let (low, high) = (anchor.min(head), anchor.max(head));
        visible[low..=high].iter().map(|(id, _)| *id).collect()
    }

    /// The selected blocks no other selected block holds, in outline order: what the selection acts on.
    pub(crate) fn selected_roots(&self) -> Vec<NodeId> {
        let selected = self.selected();
        self.workspace.read(|graph| {
            selected.iter().copied().filter(|id| !selected.iter().any(|other| other != id && graph.is_within(*id, *other))).collect()
        })
    }

    /// Selects `block` alone, leaving any edit.
    pub(crate) fn select(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        self.stop_editing();
        self.selection = Some(Selection { anchor: block, head: block });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Ctrl+A: selects all of the edited block's text, then every block shown with it.
    pub(crate) fn select_all_blocks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let from = match (self.editing, self.selection) {
            (Some(block), _) => {
                let all = |value: &str, range: std::ops::Range<usize>| value.is_empty() || (range.start == 0 && range.end >= value.len());
                let whole = match self.code_box.open.is_some() {
                    true => {
                        let code = self.code_box.editor.read(cx);
                        all(&code.value(), code.selected_range())
                    }
                    false => {
                        let editor = self.editor.read(cx);
                        all(&editor.value(), editor.selected_range())
                    }
                };
                if !whole {
                    return window.dispatch_action(Box::new(input::SelectAll), cx);
                }
                block
            }
            (None, Some(selection)) => selection.head,
            (None, None) => {
                let first = match self.route {
                    crate::app::Route::Page(root) | crate::app::Route::Block(root) => {
                        self.workspace.read(|graph| graph.visible(root).first().map(|(id, _)| *id))
                    }
                    _ => None,
                };
                let Some(first) = first else { return };
                first
            }
        };
        let rows = self.workspace.read(|graph| {
            let root = match self.route {
                crate::app::Route::Block(zoomed) if graph.is_within(from, zoomed) && from != zoomed => Some(zoomed),
                _ => graph.page_of(from),
            };
            root.map(|root| graph.visible(root)).unwrap_or_default()
        });
        let (Some((first, _)), Some((last, _))) = (rows.first(), rows.last()) else { return };
        self.commit_text(window, cx);
        self.stop_editing();
        self.selection = Some(Selection { anchor: *first, head: *last });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Indents or outdents `block` from its menu: the edited block keeps being edited, a selected one
    /// moves with the rest of the selection, and any other is selected and moved, so Tab and Shift+Tab
    /// go on from there.
    pub(crate) fn shift_block(&mut self, block: NodeId, outdent: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.editing == Some(block) {
            true if outdent => self.outdent(block, window, cx),
            true => self.indent(block, window, cx),
            false => {
                if !self.selected_now.contains(&block) {
                    self.select(block, window, cx);
                }
                self.indent_selection(outdent, cx);
            }
        }
    }

    /// Moves `block` past the sibling above or below it from its menu, as Alt+Shift+Up and Down do.
    pub(crate) fn move_block(&mut self, block: NodeId, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        match self.editing == Some(block) {
            true => self.reorder(block, delta, window, cx),
            false => {
                if !self.selected_now.contains(&block) {
                    self.select(block, window, cx);
                }
                self.reorder_selection(delta, cx);
            }
        }
    }

    pub(crate) fn clear_selection(&mut self, cx: &mut Context<Self>) -> bool {
        if self.selection.take().is_none() {
            return false;
        }
        cx.notify();
        true
    }

    /// Selects from the edited or selected block to `block`, as a Shift+click does.
    pub(crate) fn select_to(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.selection.map(|selection| selection.anchor).or(self.editing).unwrap_or(block);
        let same_page = self.workspace.read(|graph| graph.page_of(anchor) == graph.page_of(block));
        self.commit_text(window, cx);
        self.stop_editing();
        self.selection = Some(Selection {
            anchor: if same_page { anchor } else { block },
            head: block,
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Grows or shrinks the selection by one visible block; while editing, at the edge of the text,
    /// starts one with the edited block.
    fn extend_selection(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = self.editing {
            let at_edge = {
                let editor = self.editor.read(cx);
                let value = editor.value();
                let cursor = editor.cursor().min(value.len());
                match delta < 0 {
                    true => !value[..cursor].contains('\n'),
                    false => !value[cursor..].contains('\n'),
                }
            };
            if !at_edge || self.code_box.open.is_some() {
                let action: Box<dyn Action> =
                    if delta < 0 { Box::new(gpui_kit::base::actions::SelectUp) } else { Box::new(gpui_kit::base::actions::SelectDown) };
                window.dispatch_action(action, cx);
                return;
            }
            self.select(block, window, cx);
            return;
        }
        let Some(selection) = self.selection else { return };
        let visible = self.workspace.read(|graph| graph.page_of(selection.head).map(|page| graph.visible(page)).unwrap_or_default());
        let Some(at) = visible.iter().position(|(id, _)| *id == selection.head) else { return };
        if let Some((head, _)) = at.checked_add_signed(delta).and_then(|at| visible.get(at)) {
            self.selection = Some(Selection { anchor: selection.anchor, head: *head });
            cx.notify();
        }
    }

    /// Up or Down with blocks selected: selects the block above or below the selection.
    pub(crate) fn step_selection(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(selection) = self.selection else { return false };
        let selected = self.selected();
        let edge = if delta < 0 { selected.first() } else { selected.last() }.copied().unwrap_or(selection.head);
        let visible = self.workspace.read(|graph| graph.page_of(edge).map(|page| graph.visible(page)).unwrap_or_default());
        let target = visible
            .iter()
            .position(|(id, _)| *id == edge)
            .and_then(|at| at.checked_add_signed(delta))
            .and_then(|at| visible.get(at))
            .map_or(edge, |(id, _)| *id);
        self.selection = Some(Selection { anchor: target, head: target });
        cx.notify();
        true
    }

    /// Deletes the selected blocks and what is beneath them as one edit, then selects the block that
    /// took their place.
    pub(crate) fn delete_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let roots = self.selected_roots();
        if roots.is_empty() {
            return false;
        }
        let selected = self.selected();
        let after = self.workspace.read(|graph| {
            let page = graph.page_of(roots[0])?;
            let visible = graph.visible(page);
            let last = visible.iter().position(|(id, _)| Some(id) == selected.last())?;
            let first = visible.iter().position(|(id, _)| *id == selected[0])?;
            // The Next Block Not Beneath the Selection, or Else the One Before It.
            let next = visible[last + 1..].iter().map(|(id, _)| *id).find(|id| !roots.iter().any(|root| graph.is_within(*id, *root)));
            next.or_else(|| first.checked_sub(1).map(|before| visible[before].0))
        });
        let result = self.workspace.apply(DeleteBlocks { blocks: roots });
        if self.report(result).is_some() {
            self.selection = after.map(|block| Selection { anchor: block, head: block });
        }
        cx.notify();
        true
    }

    /// Copies the selected blocks as a bulleted outline; false when none are selected.
    pub(crate) fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let roots = self.selected_roots();
        if roots.is_empty() {
            return false;
        }
        let text = self.workspace.read(|graph| outline::write(&outline::of_blocks(graph, &roots)));
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let count = self.selected().len();
        self.inform(if count == 1 { "Copied 1 block.".to_owned() } else { format!("Copied {count} blocks.") });
        cx.notify();
        true
    }

    /// Tab or Shift+Tab with blocks selected: indents them under the block before the first, or
    /// outdents them to follow their parent, as one edit.
    pub(crate) fn indent_selection(&mut self, outdent: bool, cx: &mut Context<Self>) -> bool {
        let roots = self.selected_roots();
        if roots.is_empty() {
            return false;
        }
        let moves = self.workspace.read(|graph| -> Option<Vec<MoveBlock>> {
            let (parent, index) = graph.position(roots[0])?;
            // Only Blocks Side by Side Under One Parent Move Together.
            if roots.iter().any(|root| graph.node(*root).and_then(|node| node.parent) != Some(parent)) {
                return None;
            }
            if outdent {
                let (grandparent, at) = graph.position(parent)?;
                if graph.node(parent)?.kind == Kind::Page {
                    return None;
                }
                let next = graph.node(grandparent)?.children.get(at + 1).and_then(|next| graph.node(*next)).map(|next| next.order.clone());
                let mut before = graph.node(parent)?.order.clone();
                Some(
                    roots
                        .iter()
                        .map(|root| {
                            let order = kastalia_domain::order::between(Some(&before), next.as_deref());
                            before.clone_from(&order);
                            MoveBlock { block: *root, parent: grandparent, order }
                        })
                        .collect(),
                )
            } else {
                let previous = *graph.node(parent)?.children.get(index.checked_sub(1)?)?;
                let mut before = graph.node(previous)?.children.last().and_then(|last| graph.node(*last)).map(|last| last.order.clone());
                Some(
                    roots
                        .iter()
                        .map(|root| {
                            let order = kastalia_domain::order::between(before.as_deref(), None);
                            before = Some(order.clone());
                            MoveBlock { block: *root, parent: previous, order }
                        })
                        .collect(),
                )
            }
        });
        if let Some(moves) = moves {
            // The Block They Go Under Opens, So They Stay in Sight.
            if !outdent && let Some(parent) = moves.first().map(|movement| movement.parent) {
                self.reveal_children(parent);
            }
            let result = self.workspace.apply(MoveBlocks { moves });
            self.report(result);
        }
        cx.notify();
        true
    }

    /// Alt+Shift+Up or Down with blocks selected: moves them past the sibling before or after them.
    pub(crate) fn reorder_selection(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let roots = self.selected_roots();
        if roots.is_empty() {
            return false;
        }
        let movement = self.workspace.read(|graph| -> Option<MoveBlock> {
            let (parent, first) = graph.position(roots[0])?;
            let (_, last) = graph.position(*roots.last()?)?;
            if roots.iter().any(|root| graph.node(*root).and_then(|node| node.parent) != Some(parent)) {
                return None;
            }
            let children = &graph.node(parent)?.children;
            // The Sibling Beside the Selection Moves to Its Other Side, Which Moves the Selection.
            let (sibling, index) = match delta < 0 {
                true => (*children.get(first.checked_sub(1)?)?, last),
                false => (*children.get(last + 1)?, first),
            };
            Some(MoveBlock {
                block: sibling,
                parent,
                order: graph.order_at(parent, index, Some(sibling)),
            })
        });
        if let Some(movement) = movement {
            let result = self.workspace.apply(movement);
            self.report(result);
        }
        cx.notify();
        true
    }

    /// Ctrl+V while editing: an outline on the clipboard becomes blocks; anything else is pasted as text.
    fn paste_outline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        let Some(block) = self.editing.filter(|_| self.code_box.open.is_none() && !self.in_fence(cx)) else {
            window.dispatch_action(Box::new(input::Paste), cx);
            return;
        };
        // An Image Goes In at the Caret as a File When No Text Comes With It, Such as a Screenshot,
        // or Only Its Address, as a Browser's Copy Image Gives.
        if crate::clipboard::image_over_text(text.as_deref()) && self.paste_image(block, window, cx) {
            return;
        }
        let blocks: Vec<TextBlock> = text.as_deref().map(outline::parse).unwrap_or_default();
        if !outline::is_outline(&blocks) {
            // Markdown Habits in Pasted Text, Such as `**bold**` or `[label](url)`, Arrive in Kastalia's Form.
            match text.as_deref().and_then(Self::pasted_habits) {
                Some(converted) => self.editor.update(cx, |editor, cx| editor.replace(converted, window, cx)),
                None => window.dispatch_action(Box::new(input::Paste), cx),
            }
            return;
        }
        let (before, after) = {
            let editor = self.editor.read(cx);
            let value = editor.value();
            let range = editor.selected_range();
            let (start, end) = (range.start.min(value.len()), range.end.min(value.len()));
            (value[..start].to_owned(), value[end..].to_owned())
        };
        let edit = self.workspace.read(|graph| outline::paste(graph, block, &before, &after, &blocks, NodeId::generate));
        let caret = before.len() + blocks[0].content.len();
        let count: usize = blocks.iter().map(TextBlock::count).sum();
        let result = match edit {
            Ok(edit) => self.workspace.apply(edit),
            Err(error) => Err(error.into()),
        };
        if self.report(result).is_some() {
            // The Editor Shows the Block's New Text, Which Is Already Saved.
            self.stop_editing();
            self.edit(block, Caret::At(caret), window, cx);
            self.inform(format!("Pasted {count} blocks."));
        }
        cx.notify();
    }

    /// Unfolds `block` when folded, so blocks moved under it show.
    fn reveal_children(&mut self, block: NodeId) {
        if self.workspace.read(|graph| graph.node(block).is_some_and(|node| node.collapsed)) {
            let result = self.workspace.apply(kastalia_domain::SetCollapsed { block, collapsed: false });
            self.report(result);
        }
    }

    /// Registers the selection's commands on the outliner's root.
    pub(crate) fn selection_actions(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &SelectUp, window, cx| this.extend_selection(-1, window, cx)))
            .on_action(cx.listener(|this, _: &SelectDown, window, cx| this.extend_selection(1, window, cx)))
            .on_action(cx.listener(|this, _: &SelectAllBlocks, window, cx| this.select_all_blocks(window, cx)))
            .on_action(cx.listener(|this, _: &DeleteSelection, _, cx| {
                this.delete_selection(cx);
            }))
            .on_action(cx.listener(|this, _: &CopySelection, _, cx| {
                this.copy_selection(cx);
            }))
            .on_action(cx.listener(|this, _: &CutSelection, _, cx| {
                if this.copy_selection(cx) {
                    this.delete_selection(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &EditSelection, window, cx| {
                if let Some(selection) = this.selection.take() {
                    this.edit(selection.head, Caret::End, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PasteOutline, window, cx| this.paste_outline(window, cx)))
    }
}

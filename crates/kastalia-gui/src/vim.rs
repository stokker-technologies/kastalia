/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Vim mode, off by default: View > Vim Mode, Settings > Editor and the ToggleVimMode command turn it
// on. Editing a block is Insert mode and Escape leaves it with the block selected, which is Normal
// mode: there letters move between blocks and act on them, as `[VimNormal]` in the keybindings
// lists (j and k move, J and K grow the selection, i, a and o start editing, dd deletes, yy copies,
// p pastes below, >> and << indent, u undoes, gg and G jump, / finds and : opens the command
// palette). A badge in the window's corner names the mode. Text inside a block is edited as usual.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner, Route};
use crate::components::label;
use crate::selection::Selection;
use crate::theme::{mono_family, ui};
use kastalia_domain::NodeId;

/* === Constants === */

/// The predicate of the `[VimNormal]` keybinding table: the outliner carries `vim_normal` in Normal
/// mode, and no text box or code editor has focus.
pub const VIM_NORMAL_PREDICATE: &str = "vim_normal && !Input && !CodeBlock";

/* === Macros === */

gpui_kit::actions!(
    kastalia,
    [ToggleVimMode, VimDown, VimUp, VimFirst, VimLast, VimInsert, VimAppend, VimOpenBelow, VimOpenAbove, VimPasteBelow,]
);

/* === Implementations === */

impl Outliner {
    /// Whether the outliner is in Vim's Normal mode: Vim mode on and no block, title, sketch or
    /// diagram being edited.
    pub(crate) fn vim_normal(&self) -> bool {
        self.settings.editor.vim && self.editing.is_none() && self.renaming.is_none() && self.drawing.sketch.is_none()
    }

    /// Turns Vim mode on or off, from the menu, the palette, a key or Settings.
    pub(crate) fn set_vim(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.editor.vim = on;
        self.save_settings();
        self.refresh_menus(cx);
        self.inform(if on { "Vim mode on: Escape for Normal mode, i to edit" } else { "Vim mode off" });
        cx.notify();
    }

    /// The block Normal mode starts from when nothing is selected: the first one shown.
    fn first_shown(&mut self) -> Option<NodeId> {
        let root = match self.route {
            Route::Page(page) | Route::Block(page) => page,
            Route::Journals => self.workspace.today().ok()?,
            _ => return None,
        };
        self.workspace.read(|graph| graph.visible(root).first().map(|(id, _)| *id))
    }

    /// The selected block, or the first one shown, selected.
    fn vim_target(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<NodeId> {
        if let Some(selection) = self.selection {
            return Some(selection.head);
        }
        let first = self.first_shown()?;
        self.select(first, window, cx);
        None
    }

    /// j and k: the block below or above, or the first block when none is selected.
    fn vim_step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.vim_target(window, cx).is_some() {
            self.step_selection(delta, cx);
        }
    }

    /// gg and G: the first or the last block of the selected block's page.
    fn vim_jump(&mut self, last: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.vim_target(window, cx).or_else(|| self.selection.map(|selection| selection.head)) else { return };
        let target = self.workspace.read(|graph| {
            let page = graph.page_of(block)?;
            let visible = graph.visible(page);
            if last { visible.last() } else { visible.first() }.map(|(id, _)| *id)
        });
        if let Some(target) = target {
            self.selection = Some(Selection { anchor: target, head: target });
            cx.notify();
        }
    }

    /// i and a: edit the selected block with the caret at its start or end.
    fn vim_edit(&mut self, caret: Caret, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = self.vim_target(window, cx) {
            self.selection = None;
            self.edit(block, caret, window, cx);
        }
    }

    /// o and O: a new block below or above the selected one, edited.
    fn vim_open(&mut self, above: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.vim_target(window, cx) else { return };
        self.selection = None;
        match above {
            false => self.insert_after(block, window, cx),
            true => self.insert_before(block, window, cx),
        }
    }

    /// p: the clipboard's outline pasted as blocks below the selected one.
    fn vim_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.vim_target(window, cx) else { return };
        self.selection = None;
        self.insert_after(block, window, cx);
        window.dispatch_action(Box::new(crate::selection::PasteOutline), cx);
        // Leaving the Pasted Blocks Selected Returns to Normal Mode, as Vim's p Does.
        if let Some(pasted) = self.editing {
            self.select(pasted, window, cx);
        }
    }

    /// Adds an empty block before `block`, as its sibling, and edits it.
    pub(crate) fn insert_before(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let Some((parent, index)) = self.workspace.read(|graph| graph.position(block)) else { return };
        let next = self.workspace.allocate();
        let order = self.workspace.read(|graph| graph.order_at(parent, index, None));
        let result = self.workspace.apply(kastalia_domain::InsertBlock {
            block: next,
            parent,
            order,
            content: String::new(),
        });
        if self.report(result).is_some() {
            self.edit(next, Caret::Start, window, cx);
        }
    }

    /// The mode badge in the window's corner while Vim mode is on.
    pub(crate) fn render_vim_badge(&self) -> Option<impl IntoElement> {
        if !self.settings.editor.vim {
            return None;
        }
        let palette = self.palette;
        let normal = self.editing.is_none();
        Some(
            div()
                .id("vim-mode")
                .absolute()
                .right(px(16.))
                .bottom(px(12.))
                .px_2()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(palette.rule)
                .bg(palette.plate)
                .font_family(mono_family())
                .text_size(ui(11.))
                .child(label(if normal { "NORMAL" } else { "INSERT" }, &palette).text_color(if normal {
                    palette.muted
                } else {
                    palette.accent
                })),
        )
    }

    /// Registers Vim's commands on the outliner's root.
    pub(crate) fn vim_actions(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &ToggleVimMode, _, cx| this.set_vim(!this.settings.editor.vim, cx)))
            .on_action(cx.listener(|this, _: &VimDown, window, cx| this.vim_step(1, window, cx)))
            .on_action(cx.listener(|this, _: &VimUp, window, cx| this.vim_step(-1, window, cx)))
            .on_action(cx.listener(|this, _: &VimFirst, window, cx| this.vim_jump(false, window, cx)))
            .on_action(cx.listener(|this, _: &VimLast, window, cx| this.vim_jump(true, window, cx)))
            .on_action(cx.listener(|this, _: &VimInsert, window, cx| this.vim_edit(Caret::Start, window, cx)))
            .on_action(cx.listener(|this, _: &VimAppend, window, cx| this.vim_edit(Caret::End, window, cx)))
            .on_action(cx.listener(|this, _: &VimOpenBelow, window, cx| this.vim_open(false, window, cx)))
            .on_action(cx.listener(|this, _: &VimOpenAbove, window, cx| this.vim_open(true, window, cx)))
            .on_action(cx.listener(|this, _: &VimPasteBelow, window, cx| this.vim_paste(window, cx)))
    }
}

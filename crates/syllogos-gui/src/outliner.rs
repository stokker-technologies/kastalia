/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The outliner window: a page list on the left, the open page's blocks, and its linked references.
// One shared text input edits the focused block; every other block renders as text with live links.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::ops::Deref;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{self, Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, ThemeColor, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use syllogos_domain::links::{ReferenceKind, Segment, segments};
use syllogos_domain::{DeleteBlock, EditBlock, InsertBlock, Kind, MoveBlock, NodeId, SetCollapsed};
use syllogos_runtime::{Result, Workspace};

/* === Constants === */

const INDENT: f32 = 22.;

/// Key context of the outliner window.
const OUTLINER: &str = "Outliner";

/// Bindings that override the text input's own while it edits a block. A binding naming the input
/// inside the block editor matches as deep as the input's own bindings and, registered later, wins.
const BLOCK_INPUT: &str = "BlockEditor > Input";

/* === Macros === */

gpui_kit::actions!(
    syllogos,
    [IndentBlock, OutdentBlock, MoveBlockUp, MoveBlockDown, PreviousBlock, NextBlock, BackspaceBlock, StopEditing, UndoEdit, RedoEdit]
);

/* === Type Aliases === */

/* === Structs === */

pub struct Outliner {
    workspace: Workspace,
    page: NodeId,
    editing: Option<NodeId>,
    editor: Entity<InputState>,
    finder: Entity<InputState>,
    focus: FocusHandle,
    status: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

/* === Enums === */

/// Where the caret lands when a block starts editing.
#[derive(Clone, Copy)]
enum Caret {
    Start,
    End,
    At(usize),
}

/* === Traits === */

/* === Implementations === */

impl Outliner {
    pub fn new(mut workspace: Workspace, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| InputState::new(window, cx));
        let finder = cx.new(|cx| InputState::new(window, cx).placeholder("Open or create a page"));
        let subscriptions = vec![cx.subscribe_in(&editor, window, Self::on_editor), cx.subscribe_in(&finder, window, Self::on_finder)];
        let (page, status) = match workspace.today() {
            Ok(page) => (page, None),
            Err(error) => (workspace.graph().pages().first().copied().unwrap_or_default(), Some(error.to_string().into())),
        };
        let focus = cx.focus_handle();
        window.on_window_should_close(cx, {
            let this = cx.entity().downgrade();
            move |window, cx| {
                if let Some(this) = this.upgrade() {
                    this.update(cx, |this, cx| this.commit_text(window, cx));
                }
                true
            }
        });
        Self {
            workspace,
            page,
            editing: None,
            editor,
            finder,
            focus,
            status,
            _subscriptions: subscriptions,
        }
    }

    /* --- Events --- */

    fn on_editor(&mut self, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::PressEnter { shift: false, secondary: false } => self.split(window, cx),
            InputEvent::Blur => {
                self.commit_text(window, cx);
                self.editing = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn on_finder(&mut self, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let InputEvent::PressEnter { .. } = event {
            let title = self.finder.read(cx).value().trim().to_owned();
            if title.is_empty() {
                return;
            }
            self.finder.update(cx, |finder, cx| finder.set_value("", window, cx));
            self.open_title(&title, window, cx);
        }
    }

    fn on_indent(&mut self, _: &IndentBlock, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = self.editing {
            self.indent(block, window, cx);
        }
    }

    fn on_outdent(&mut self, _: &OutdentBlock, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = self.editing {
            self.outdent(block, window, cx);
        }
    }

    fn on_move_up(&mut self, _: &MoveBlockUp, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = self.editing {
            self.reorder(block, -1, window, cx);
        }
    }

    fn on_move_down(&mut self, _: &MoveBlockDown, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = self.editing {
            self.reorder(block, 1, window, cx);
        }
    }

    fn on_previous(&mut self, _: &PreviousBlock, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = self.editing {
            self.step(block, -1, Caret::End, window, cx);
        }
    }

    fn on_next(&mut self, _: &NextBlock, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = self.editing {
            self.step(block, 1, Caret::Start, window, cx);
        }
    }

    /// Backspace at the very start merges into the block above; anywhere else it edits text as usual.
    fn on_backspace(&mut self, _: &BackspaceBlock, window: &mut Window, cx: &mut Context<Self>) {
        let at_start = {
            let editor = self.editor.read(cx);
            editor.cursor() == 0 && editor.selected_range().is_empty()
        };
        let merged = match self.editing {
            Some(block) if at_start => self.merge_up(block, window, cx),
            _ => false,
        };
        if !merged {
            window.dispatch_action(Box::new(input::Backspace), cx);
        }
    }

    fn on_stop(&mut self, _: &StopEditing, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        self.editing = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Undo reverts unsaved typing first, then the Harmos history of committed edits.
    fn on_undo(&mut self, _: &UndoEdit, window: &mut Window, cx: &mut Context<Self>) {
        if self.text_changed(cx) {
            window.dispatch_action(Box::new(input::Undo), cx);
        } else {
            self.history(true, window, cx);
        }
    }

    fn on_redo(&mut self, _: &RedoEdit, window: &mut Window, cx: &mut Context<Self>) {
        if self.text_changed(cx) {
            window.dispatch_action(Box::new(input::Redo), cx);
        } else {
            self.history(false, window, cx);
        }
    }

    /* --- Commands --- */

    fn report<T>(&mut self, result: Result<T>) -> Option<T> {
        match result {
            Ok(value) => {
                self.status = None;
                Some(value)
            }
            Err(error) => {
                self.status = Some(error.to_string().into());
                None
            }
        }
    }

    fn text_changed(&self, cx: &App) -> bool {
        let Some(block) = self.editing else { return false };
        let content = self.workspace.graph().node(block).map(|node| node.content.as_str()).unwrap_or_default();
        self.editor.read(cx).value().as_ref() != content
    }

    /// Stores the editor's text into the block it edits, when it changed.
    fn commit_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.editing else { return };
        if !self.text_changed(cx) || self.workspace.graph().node(block).is_none() {
            return;
        }
        let content = self.editor.read(cx).value().to_string();
        let result = self.workspace.apply(EditBlock { block, content });
        self.report(result);
    }

    fn edit(&mut self, block: NodeId, caret: Caret, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing != Some(block) {
            self.commit_text(window, cx);
        }
        let Some(content) = self.workspace.graph().node(block).map(|node| node.content.clone()) else { return };
        let offset = match caret {
            Caret::Start => 0,
            Caret::End => content.len(),
            Caret::At(offset) => offset.min(content.len()),
        };
        self.editing = Some(block);
        self.editor.update(cx, |editor, cx| {
            editor.set_value(content, window, cx);
            editor.set_selected_range(offset..offset, cx);
        });
        // Focus After the Mouse Event Settles, Once the Input Is Rendered in the Block's Place.
        let editor = self.editor.clone();
        window.defer(cx, move |window, cx| editor.update(cx, |editor, cx| editor.focus(window, cx)));
        cx.notify();
    }

    fn open(&mut self, page: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        self.editing = None;
        self.page = page;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn open_title(&mut self, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let result = self.workspace.page(title);
        if let Some(page) = self.report(result) {
            self.open(page, window, cx);
        }
    }

    fn open_today(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let result = self.workspace.today();
        if let Some(page) = self.report(result) {
            self.open(page, window, cx);
        }
    }

    /// Enter: keeps the text before the caret and moves the rest into a new block below.
    fn split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.editing else { return };
        let Some((parent, index)) = self.workspace.graph().position(block) else { return };
        let (value, cursor) = {
            let editor = self.editor.read(cx);
            (editor.value().to_string(), editor.cursor().min(editor.value().len()))
        };
        let (before, after) = value.split_at(cursor);
        let result = self.workspace.apply(EditBlock { block, content: before.to_owned() });
        if self.report(result).is_none() {
            return;
        }
        let next = self.workspace.allocate();
        let result = self.workspace.apply(InsertBlock {
            block: next,
            parent,
            index: index as u32 + 1,
            content: after.to_owned(),
        });
        if self.report(result).is_some() {
            self.edit(next, Caret::Start, window, cx);
        }
    }

    /// Tab: makes the block the last child of its previous sibling.
    fn indent(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let graph = self.workspace.graph();
        let Some((parent, index)) = graph.position(block) else { return true };
        let Some(previous) = index.checked_sub(1).and_then(|index| graph.node(parent)?.children.get(index).copied()) else { return true };
        let (len, collapsed) = graph.node(previous).map(|node| (node.children.len(), node.collapsed)).unwrap_or_default();
        self.restructure(block, window, cx, |workspace| {
            if collapsed {
                workspace.apply(SetCollapsed { block: previous, collapsed: false })?;
            }
            workspace.apply(MoveBlock {
                block,
                parent: previous,
                index: len as u32,
            })
        })
    }

    /// Shift+Tab: moves the block out to follow its parent.
    fn outdent(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let graph = self.workspace.graph();
        let Some((parent, _)) = graph.position(block) else { return true };
        let Some((grandparent, index)) = graph.position(parent) else { return true };
        if graph.node(parent).is_none_or(|node| node.kind == Kind::Page) {
            return true;
        }
        self.restructure(block, window, cx, |workspace| {
            workspace.apply(MoveBlock {
                block,
                parent: grandparent,
                index: index as u32 + 1,
            })
        })
    }

    /// Alt+Shift+Up/Down: swaps the block with a sibling.
    fn reorder(&mut self, block: NodeId, delta: isize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let graph = self.workspace.graph();
        let Some((parent, index)) = graph.position(block) else { return true };
        let len = graph.node(parent).map_or(0, |node| node.children.len());
        let Some(target) = index.checked_add_signed(delta).filter(|target| *target < len) else { return true };
        self.restructure(block, window, cx, |workspace| workspace.apply(MoveBlock { block, parent, index: target as u32 }))
    }

    /// Backspace at the start: appends the block's text to the block above and removes it.
    fn merge_up(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let graph = self.workspace.graph();
        if graph.node(block).is_none_or(|node| !node.children.is_empty()) {
            return false;
        }
        let visible = graph.visible(self.page);
        let Some(position) = visible.iter().position(|(id, _)| *id == block) else { return false };
        let Some(&(previous, _)) = position.checked_sub(1).and_then(|position| visible.get(position)) else { return false };
        let head = graph.node(previous).map(|node| node.content.clone()).unwrap_or_default();
        let tail = self.editor.read(cx).value().to_string();
        let caret = head.len();
        let result = self
            .workspace
            .apply(EditBlock {
                block: previous,
                content: format!("{head}{tail}"),
            })
            .and_then(|()| self.workspace.apply(DeleteBlock { block }));
        self.editing = None;
        if self.report(result).is_some() {
            self.edit(previous, Caret::At(caret), window, cx);
        }
        true
    }

    /// Up/Down: moves editing to the neighbouring visible block.
    fn step(&mut self, block: NodeId, delta: isize, caret: Caret, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let visible = self.workspace.graph().visible(self.page);
        let target = visible
            .iter()
            .position(|(id, _)| *id == block)
            .and_then(|position| position.checked_add_signed(delta))
            .and_then(|position| visible.get(position));
        if let Some(&(target, _)) = target {
            self.edit(target, caret, window, cx);
        }
        true
    }

    fn history(&mut self, undo: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.commit_text(window, cx);
        let result = if undo { self.workspace.undo() } else { self.workspace.redo() };
        self.report(result);
        self.editing = self.editing.filter(|block| self.workspace.graph().node(*block).is_some());
        if let Some(block) = self.editing {
            let caret = self.editor.read(cx).cursor();
            self.edit(block, Caret::At(caret), window, cx);
        }
        if self.workspace.graph().node(self.page).is_none() {
            self.open_today(window, cx);
        }
        cx.notify();
        true
    }

    /// Commits pending text, runs a structural change and keeps editing the same block and caret.
    fn restructure(
        &mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>, change: impl FnOnce(&mut Workspace) -> Result<()>,
    ) -> bool {
        let caret = self.editor.read(cx).cursor();
        self.commit_text(window, cx);
        let result = change(&mut self.workspace);
        self.report(result);
        self.edit(block, Caret::At(caret), window, cx);
        true
    }

    fn toggle(&mut self, block: NodeId, cx: &mut Context<Self>) {
        let collapsed = self.workspace.graph().node(block).is_some_and(|node| node.collapsed);
        let result = self.workspace.apply(SetCollapsed { block, collapsed: !collapsed });
        self.report(result);
        cx.notify();
    }

    fn append_block(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let index = self.workspace.graph().node(self.page).map_or(0, |page| page.children.len());
        let block = self.workspace.allocate();
        let result = self.workspace.apply(InsertBlock {
            block,
            parent: self.page,
            index: index as u32,
            content: String::new(),
        });
        if self.report(result).is_some() {
            self.edit(block, Caret::Start, window, cx);
        }
    }

    /* --- Rendering --- */

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let graph = self.workspace.graph();
        let theme = colors(cx);
        let pages = graph.pages().into_iter().filter_map(|id| graph.node(id).map(|node| (id, node.title.clone(), node.journal.is_some())));
        v_flex()
            .w(px(240.))
            .h_full()
            .flex_shrink_0()
            .gap_2()
            .p_3()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(div().text_lg().font_weight(FontWeight::BOLD).child("Syllogos"))
            .child(
                Button::new("today")
                    .label("Today's journal")
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| this.open_today(window, cx))),
            )
            .child(Input::new(&self.finder))
            .child(div().pt_2().text_xs().text_color(theme.muted_foreground).child("PAGES"))
            .child(v_flex().id("pages").flex_1().overflow_y_scroll().children(pages.map(|(id, title, journal)| {
                let active = id == self.page;
                div()
                    .id(("page", id.0))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(active, |row| row.bg(theme.list_active))
                    .when(journal, |row| row.text_color(theme.muted_foreground))
                    .hover(|row| row.bg(theme.accent))
                    .child(title)
                    .on_click(cx.listener(move |this, _, window, cx| this.open(id, window, cx)))
            })))
    }

    fn render_text(&self, id: NodeId, content: &str, cx: &mut Context<Self>) -> Div {
        let theme = colors(cx);
        if content.is_empty() {
            return div().min_h(px(22.)).w_full();
        }
        h_flex().flex_wrap().w_full().min_h(px(22.)).children(segments(content).into_iter().enumerate().map(
            |(index, segment)| match segment {
                Segment::Text(text) => div().child(text.to_owned()).into_any_element(),
                Segment::Reference(title, kind) => {
                    let label = match kind {
                        ReferenceKind::Link => title.to_owned(),
                        ReferenceKind::Tag => format!("#{title}"),
                    };
                    let title = title.to_owned();
                    div()
                        .id(SharedString::from(format!("ref-{}-{index}", id.0)))
                        .test_support()
                        .text_color(theme.link)
                        .cursor_pointer()
                        .hover(|link| link.underline())
                        .child(label)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_title(&title, window, cx);
                            }),
                        )
                        .into_any_element()
                }
            },
        ))
    }

    fn render_block(&self, id: NodeId, depth: usize, cx: &mut Context<Self>) -> AnyElement {
        let graph = self.workspace.graph();
        let Some(node) = graph.node(id) else { return div().into_any_element() };
        let theme = colors(cx);
        let parent_marker = !node.children.is_empty();
        let bullet = match (parent_marker, node.collapsed) {
            (true, true) => "▸",
            (true, false) => "▾",
            (false, _) => "•",
        };
        let body = if self.editing == Some(id) {
            div().w_full().key_context("BlockEditor").child(Input::new(&self.editor).appearance(false)).into_any_element()
        } else {
            self.render_text(id, &node.content, cx)
                .cursor_text()
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| this.edit(id, Caret::End, window, cx)))
                .into_any_element()
        };
        h_flex()
            .id(("block", id.0))
            .test_support()
            .items_start()
            .gap_2()
            .pl(px(INDENT * depth as f32))
            .py(px(2.))
            .child(
                div()
                    .id(("bullet", id.0))
                    .w(px(14.))
                    .flex_shrink_0()
                    .text_color(theme.muted_foreground)
                    .when(parent_marker, |bullet| bullet.cursor_pointer())
                    .child(bullet)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.workspace.graph().node(id).is_some_and(|node| !node.children.is_empty()) {
                            this.toggle(id, cx);
                        }
                    })),
            )
            .child(div().flex_1().child(body))
            .into_any_element()
    }

    fn render_backlinks(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let graph = self.workspace.graph();
        let groups = graph.backlinks(self.page);
        let count: usize = groups.iter().map(|(_, blocks)| blocks.len()).sum();
        let theme = colors(cx);
        let sections: Vec<AnyElement> = groups
            .into_iter()
            .map(|(source, blocks)| {
                let title = graph.node(source).map(|node| node.title.clone()).unwrap_or_default();
                v_flex()
                    .gap_1()
                    .p_3()
                    .rounded_md()
                    .bg(theme.muted)
                    .child(
                        div()
                            .id(("backlink-page", source.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.link)
                            .cursor_pointer()
                            .child(title)
                            .on_click(cx.listener(move |this, _, window, cx| this.open(source, window, cx))),
                    )
                    .children(blocks.into_iter().map(|block| {
                        let content = graph.node(block).map(|node| node.content.clone()).unwrap_or_default();
                        h_flex().gap_2().child(div().text_color(theme.muted_foreground).child("•")).child(
                            self.render_text(block, &content, cx).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    this.open(source, window, cx);
                                    this.edit(block, Caret::End, window, cx);
                                }),
                            ),
                        )
                    }))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .gap_2()
            .pt_6()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(format!("{count} Linked References")),
            )
            .children(sections)
    }
}

impl Focusable for Outliner {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Outliner {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let graph = self.workspace.graph();
        let title = graph.node(self.page).map(|page| page.title.clone()).unwrap_or_default();
        let visible = graph.visible(self.page);
        let reversals = self.workspace.reversals().unwrap_or(harmos_reversals());
        let theme = colors(cx);
        let blocks: Vec<AnyElement> = visible.into_iter().map(|(id, depth)| self.render_block(id, depth, cx)).collect();
        let empty = blocks.is_empty();
        h_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context(OUTLINER)
            .on_action(cx.listener(Self::on_indent))
            .on_action(cx.listener(Self::on_outdent))
            .on_action(cx.listener(Self::on_move_up))
            .on_action(cx.listener(Self::on_move_down))
            .on_action(cx.listener(Self::on_previous))
            .on_action(cx.listener(Self::on_next))
            .on_action(cx.listener(Self::on_backspace))
            .on_action(cx.listener(Self::on_stop))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(self.render_sidebar(cx))
            .child(
                v_flex()
                    .id("page")
                    .flex_1()
                    .h_full()
                    .overflow_y_scroll()
                    .px_10()
                    .py_8()
                    .gap_1()
                    .child(
                        h_flex().justify_between().pb_4().child(div().text_3xl().font_weight(FontWeight::BOLD).child(title)).child(
                            h_flex()
                                .gap_1()
                                .child(Button::new("undo").label("Undo").ghost().disabled(!reversals.undoable).on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.history(true, window, cx);
                                    },
                                )))
                                .child(Button::new("redo").label("Redo").ghost().disabled(!reversals.redoable).on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.history(false, window, cx);
                                    },
                                ))),
                        ),
                    )
                    .children(blocks)
                    .when(empty, |page| {
                        page.child(
                            Button::new("add")
                                .label("Add a block")
                                .ghost()
                                .on_click(cx.listener(|this, _, window, cx| this.append_block(window, cx))),
                        )
                    })
                    .child(self.render_backlinks(cx))
                    .when_some(self.status.clone(), |page, status| {
                        page.child(div().pt_4().text_sm().text_color(colors(cx).danger).child(status))
                    }),
            )
    }
}

/* === Public Functions === */

/// Registers the outliner's key bindings; call after the component library's own.
pub fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", IndentBlock, Some(BLOCK_INPUT)),
        KeyBinding::new("shift-tab", OutdentBlock, Some(BLOCK_INPUT)),
        KeyBinding::new("alt-shift-up", MoveBlockUp, Some(BLOCK_INPUT)),
        KeyBinding::new("alt-shift-down", MoveBlockDown, Some(BLOCK_INPUT)),
        KeyBinding::new("up", PreviousBlock, Some(BLOCK_INPUT)),
        KeyBinding::new("down", NextBlock, Some(BLOCK_INPUT)),
        KeyBinding::new("backspace", BackspaceBlock, Some(BLOCK_INPUT)),
        KeyBinding::new("escape", StopEditing, Some(BLOCK_INPUT)),
        KeyBinding::new("ctrl-z", UndoEdit, Some(BLOCK_INPUT)),
        KeyBinding::new("ctrl-shift-z", RedoEdit, Some(BLOCK_INPUT)),
        KeyBinding::new("ctrl-y", RedoEdit, Some(BLOCK_INPUT)),
        KeyBinding::new("ctrl-z", UndoEdit, Some(OUTLINER)),
        KeyBinding::new("ctrl-shift-z", RedoEdit, Some(OUTLINER)),
        KeyBinding::new("ctrl-y", RedoEdit, Some(OUTLINER)),
    ]);
}

/* === Private Functions === */

/// A copy of the theme colors, so rendering can keep borrowing the context mutably.
fn colors(cx: &App) -> ThemeColor {
    *cx.theme().deref()
}

fn harmos_reversals() -> syllogos_runtime::Reversals {
    syllogos_runtime::Reversals { undoable: false, redoable: false }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Explicit Imports: GPUI's Glob Would Shadow the Built-In Test Attribute the Harness Expands To.
    use super::{Outliner, Workspace};
    use gpui_kit::base::Root;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{App, AppContext, Entity, SharedString, TestAppContext, Window, WindowHandle, px, size};

    fn open(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<Outliner>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            super::bind(cx);
        });
        let mut content = None;
        let window = cx.open_window(size(px(1000.), px(700.)), |window, cx| {
            let workspace = Workspace::open_in_memory().unwrap();
            let view = cx.new(|cx| Outliner::new(workspace, window, cx));
            content = Some(view.clone());
            Root::new(view, window, cx)
        });
        (window, content.unwrap())
    }

    fn act(window: WindowHandle<Root>, cx: &mut TestAppContext, action: impl FnOnce(&mut Window, &mut App)) {
        cx.update_window(window.into(), |_, window, cx| action(window, cx)).unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn typing_structure_links_and_undo(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (today, first) = outliner.read_with(cx, |this, _| (this.page, this.workspace.graph().node(this.page).unwrap().children[0]));

        // Type a Block With a Link, Split It and Indent the New Block
        act(window, cx, |window, cx| window.click(("block", first.0), cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.editing, Some(first), "click starts editing"));
        act(window, cx, |window, cx| window.input("Learn [[Rust]]", cx));
        outliner.read_with(cx, |this, cx| assert_eq!(this.editor.read(cx).value().as_ref(), "Learn [[Rust]]", "typed text"));
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| assert_ne!(this.editing, Some(first), "enter moves to a new block {:?}", this.status));
        act(window, cx, |window, cx| window.input("ownership", cx));
        act(window, cx, |window, cx| window.press("tab", cx));
        act(window, cx, |window, cx| window.press("escape", cx));
        let second = outliner.read_with(cx, |this, _| {
            let graph = this.workspace.graph();
            assert_eq!(graph.node(first).unwrap().content, "Learn [[Rust]]");
            let second = graph.node(first).unwrap().children[0];
            assert_eq!(graph.node(second).unwrap().content, "ownership");
            assert_eq!(graph.visible(today), vec![(first, 0), (second, 1)]);
            second
        });

        // Follow the Link: the Page Is Created and Lists the Journal Block as a Backlink
        act(window, cx, |window, cx| window.click(SharedString::from(format!("ref-{}-1", first.0)), cx));
        outliner.read_with(cx, |this, _| {
            let graph = this.workspace.graph();
            assert_eq!(graph.node(this.page).unwrap().title, "Rust");
            assert_eq!(graph.backlinks(this.page), vec![(today, vec![first])]);
        });

        // Undo Removes the Page Again and Returns to the Journal
        act(window, cx, |window, cx| window.press("ctrl-z", cx));
        outliner.read_with(cx, |this, _| {
            assert!(this.workspace.graph().find_page("Rust").is_none());
            assert_eq!(this.page, today);
            assert!(this.workspace.graph().node(second).is_some());
        });
    }
}

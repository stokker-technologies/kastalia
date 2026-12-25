/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Text boxes on a drawing: the field one is typed in, painting the box as it is typed, and the bar that
// formats it.
//
// The text tool puts a text box where it is clicked and types into it in place, in a field over the
// canvas with the box's font, size and wrapping. Escape or a click elsewhere ends it, as one edit;
// a double click with the select tool types in a box again. `kastalia-ink` breaks the lines, so the
// text the app paints with its own text system matches the outlines exports fill.
//
// A bar beside the text box typed in or selected, and the block editor's shortcuts, format its text: the
// part selected in the field, what is typed next when nothing is, or the whole box when it is not typed
// in. The bar also aligns the text across and down the box. gpui-kit's fields align no text of more than
// one line, so the field is laid out but not shown: it takes the keys, and keeps the text, its undo steps
// and the selection, while `Typed` paints the box as it is painted at rest, with the selection and the
// caret in it, and takes the pointer. So nothing moves when typing ends.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

// Third Party Imports
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::{
    self, Editor, EditorState, GutterStyle, InputEvent, TextDecoration, TextDecorationCollection, WrappingIndent,
};
use gpui_kit::*;

// Local Imports
use super::look::{Look, PlacedRow, highlight, kerned, paint_ink, place_rows};
use super::sketch::{FRAME_GAP, Sketch};
use crate::app::Outliner;
use crate::board;
use crate::components::ToolButton;
use crate::page::{EDITOR_INSET_X, EDITOR_INSET_Y};
use crate::theme::SANS;
use kastalia_ink::{Item, Mark, Marks, Point as Sample, Span, TextAlign, TextBox, TextPlace};

/* === Constants === */

/// How far before its right edge a gpui-kit text field wraps, and how far a code editor insets its text
/// from the left, in logical pixels.
const FIELD_WRAP_MARGIN: f32 = 10.;
const FIELD_INSET_LEFT: f32 = 6.;

/// The size of the bar that formats a text box, and its distance from the box's frame, in logical pixels.
const TEXT_BAR: (f32, f32) = (328., 34.);
const TEXT_BAR_GAP: f32 = 8.;

/// How long the caret of a text box shows, and then does not, in milliseconds; and its width, in logical
/// pixels.
const CARET_BLINK: u128 = 500;
const CARET_WIDTH: f32 = 1.;

/// How many texts with formatting that was deleted are kept, so undoing that brings the formatting back.
const DROPPED_LIMIT: usize = 50;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A text box being typed in: where it is in the drawing, nowhere while it is new, and the box as it
/// will be stored, its text aside, which the field holds.
pub(super) struct Typing {
    pub(super) index: Option<usize>,

    /// The box with the text of the field, as of the field's last change, and its formatting.
    pub(super) text: TextBox,

    /// The formatting chosen for what is typed next, and the caret it was chosen at.
    next: Option<(usize, Marks)>,

    /// Texts that lost formatting to an edit, which take it back when the field's undo brings them back.
    dropped: Vec<(String, Vec<Span>)>,

    /// The lines of the box as last painted, in which the pointer and the caret find their place.
    shown: Rc<RefCell<Typed>>,

    /// What the press that is held selected, which moving the pointer extends.
    pressed: Option<Range<usize>>,

    /// The caret as last moved up or down, and how far across it aims, so short lines do not pull it in.
    aim: Option<(usize, Pixels)>,
}

/// The lines of the text box being typed in, where they are in the window.
#[derive(Default)]
pub(super) struct Typed {
    rows: Vec<PlacedRow>,

    /// The height of each line.
    height: Pixels,

    /// The caret and the selection's other end as last painted, and since when they are there.
    caret: Option<((usize, usize), Instant)>,
}

/// The field text boxes are typed in, and the formatting it shows.
pub(crate) struct TextField {
    pub(crate) state: Entity<EditorState>,
    marks: TextDecorationCollection,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Typing {
    pub(super) fn new(index: Option<usize>, text: &TextBox) -> Self {
        Self {
            index,
            text: text.as_shown(),
            next: None,
            dropped: Vec::new(),
            shown: Rc::default(),
            pressed: None,
            aim: None,
        }
    }

    /// Follows the field, whose text is now `value` with the caret at `caret`.
    fn follow(&mut self, value: &str, caret: usize) {
        let next = self.next.take();
        if value == self.text.text {
            return;
        }
        if let Some(index) = self.dropped.iter().position(|(text, _)| text == value) {
            (self.text.text, self.text.spans) = self.dropped.swap_remove(index);
            return;
        }
        // The Formatting Chosen Is for What Is Typed Where It Was Chosen.
        let typed_at = (self.text.text.len() + caret).checked_sub(value.len());
        let next = next.filter(|(at, _)| Some(*at) == typed_at).map(|(_, marks)| marks);
        let formatted = |text: &TextBox| text.spans.iter().map(|span| span.range.len()).sum::<usize>();
        let before = self.text.clone();
        self.text.retype(value, caret, next);
        if formatted(&self.text) < formatted(&before) {
            self.dropped.truncate(DROPPED_LIMIT - 1);
            self.dropped.insert(0, (before.text, before.spans));
        }
    }

    /// The formatting of all of `selection`, or of what is typed next when it is empty.
    fn marks(&self, selection: &Range<usize>) -> Marks {
        let next = self.next.filter(|(at, _)| selection.is_empty() && *at == selection.start);
        next.map_or_else(|| self.text.marks_in(selection.clone()), |(_, marks)| marks)
    }
}

impl Typed {
    /// The line the caret at `at` is on. Where a line wraps that is the next one, unless the field, whose
    /// caret is at the height `y`, has it at the end of the line before, as the End key does.
    fn row_of(&self, at: usize, y: Option<Pixels>) -> usize {
        let row = self.rows.partition_point(|row| row.start <= at).saturating_sub(1);
        let above = y.is_some_and(|y| self.rows.get(row).is_some_and(|line| line.start == at && y < line.corner.y));
        if above { row.saturating_sub(1) } else { row }
    }

    /// Where the byte `at` is on the line `row`, across the window.
    fn across(&self, row: usize, at: usize) -> Option<Pixels> {
        let row = self.rows.get(row)?;
        Some(row.corner.x + row.line.x_for_index(at.saturating_sub(row.start).min(row.line.len())))
    }

    /// The byte of the text nearest to `x` on the line `row`.
    fn nearest(&self, row: usize, x: Pixels) -> usize {
        self.rows.get(row).map_or(0, |row| row.start + row.line.closest_index_for_x(x - row.corner.x))
    }

    /// The byte of the text nearest to `at`, a place in the window.
    fn byte_at(&self, at: Point<Pixels>) -> usize {
        self.nearest(self.rows.partition_point(|row| row.corner.y <= at.y).saturating_sub(1), at.x)
    }

    /// The parts of the lines `selection` covers. A selected line break shows as a narrow part.
    fn selected(&self, selection: &Range<usize>) -> Vec<Bounds<Pixels>> {
        let covered = self.rows.iter().enumerate().filter_map(|(index, row)| {
            let end = row.start + row.line.len();
            let next = self.rows.get(index + 1).map(|next| next.start);
            let (from, to) = (selection.start.max(row.start), selection.end.min(end));
            // Of the Text After a Line Its Break Is Left Out, or the Spaces It Wrapped at.
            let past = next.is_some_and(|next| selection.start < next && selection.end >= next);
            if from > to || (from == to && !past) || selection.is_empty() {
                return None;
            }
            let (left, right) = (self.across(index, from)?, self.across(index, to)?);
            let right = if past { right + self.height / 6. } else { right };
            Some(Bounds::from_corners(point(left, row.corner.y), point(right, row.corner.y + self.height)))
        });
        covered.collect()
    }

    /// Whether the caret shows now, blinking since it or the selection last moved.
    fn lit(&mut self, caret: (usize, usize)) -> bool {
        let since = match self.caret {
            Some((there, since)) if there == caret => since,
            _ => Instant::now(),
        };
        self.caret = Some((caret, since));
        (since.elapsed().as_millis() / CARET_BLINK).is_multiple_of(2)
    }
}

impl TextField {
    /// The field text boxes are typed in: Enter writes a new line.
    pub(super) fn new(window: &mut Window, cx: &mut App) -> Self {
        let state = cx.new(|cx| {
            // Nothing a Code Editor Adds to Text.
            EditorState::new(window, cx)
                .line_number(false)
                .folding(false)
                .indent_guides(false)
                .auto_close(false)
                .smart_indent(false)
                .indent_with_tab(false)
                .searchable(false)
                .scroll_beyond_last_line(Some(0))
                // `TextBox::lines` Does Not Indent the Rest of a Wrapped Line Like Its Start.
                .wrapping_indent(WrappingIndent::None)
        });
        let marks = state.update(cx, |field, cx| field.create_decorations_collection(Vec::new(), cx));
        Self { state, marks }
    }
}

impl Outliner {
    /// Changes the text box typed in, or else the selected one, as one edit; false when there is neither.
    pub(crate) fn change_text(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut TextBox)) -> bool {
        let Some(changed) = self.drawing.sketch.as_mut().and_then(|sketch| sketch.change_text(change)) else { return false };
        self.sketch_changed(changed, cx);
        true
    }

    /// Puts `mark` on the text selected in the field, on what is typed next when nothing is, or on the
    /// whole selected text box; or takes it off when all of that has it. False when there is no text box.
    pub(crate) fn mark_text(&mut self, mark: Mark, cx: &mut Context<Self>) -> bool {
        let selection = self.drawing.text_box.state.read(cx).selected_range();
        if let Some(typing) = self.drawing.sketch.as_mut().and_then(|sketch| sketch.typing.as_mut())
            && selection.is_empty()
        {
            let marks = typing.marks(&selection);
            typing.next = Some((selection.start, marks.with(mark, !marks.has(mark))));
            cx.notify();
            return true;
        }
        let typing = self.drawing.sketch.as_ref().is_some_and(|sketch| sketch.typing.is_some());
        self.change_text(cx, |text| {
            let range = if typing { selection } else { 0..text.text.len() };
            let on = !text.marks_in(range.clone()).has(mark);
            text.set_mark(range, mark, on);
        })
    }

    /// Whether a text box is selected or typed in, so that the formatting shortcuts are for it.
    pub(crate) fn has_text_box(&self) -> bool {
        self.drawing.sketch.as_ref().is_some_and(|sketch| sketch.typing.is_some() || sketch.selected_text().is_some())
    }

    /// The text box being typed in with the text its field holds now.
    fn typed(&self, cx: &App) -> Option<TextBox> {
        let mut text = self.drawing.sketch.as_ref()?.typing.as_ref()?.text.clone();
        let value = self.drawing.text_box.state.read(cx).value();
        if text.text != *value {
            text.retype(&value, value.len(), None);
        }
        Some(text)
    }

    /// Takes a press at `at` that has to do with text: ends typing, or with the text tool, or on a
    /// double click with the select tool, types in the text box there or in a new one. False leaves
    /// the press to `sketch_press`.
    pub(crate) fn type_at(&mut self, at: Sample, clicks: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.stop_typing(window, cx) {
            return true;
        }
        let Some(value) = self.drawing.sketch.as_mut().and_then(|sketch| sketch.start_typing(at, clicks)) else { return false };
        let field = self.drawing.text_box.state.clone();
        field.update(cx, |field, cx| field.set_value(value, window, cx));
        // The Press Itself Would Take the Focus Back.
        window.defer(cx, move |window, cx| field.update(cx, |field, cx| field.focus(window, cx)));
        cx.notify();
        true
    }

    /// Stores the text box being typed in, or the line or arrow being drawn point by point, and gives
    /// the keys back to the drawing; false when there is neither.
    pub(crate) fn stop_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let stored = self.store_typing(cx);
        if stored {
            window.focus(&self.focus, cx);
        }
        stored
    }

    /// Stores the text box being typed in as one edit, selected and ready to move, colour or size; one
    /// left empty is removed. A line or arrow being drawn point by point is stored up to its last point.
    /// False when there is neither.
    pub(crate) fn store_typing(&mut self, cx: &mut Context<Self>) -> bool {
        if self.finish_points(false, cx) {
            return true;
        }
        let Some(text) = self.typed(cx) else { return false };
        let Some(sketch) = &mut self.drawing.sketch else { return false };
        let changed = sketch.finish_typing(text);
        self.sketch_changed(changed, cx);
        true
    }

    /// The field over the canvas while a text box is typed in, a canvas point `p` being at
    /// `offset + p * scale` from the corner of the canvas's element.
    pub(super) fn render_typing(
        &self, sketch: &Sketch, offset: (f32, f32), scale: f32, cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let text = self.typed(cx)?;
        let palette = self.palette;
        let size = text.size * scale;
        // The Field's Width Is Rounded to Pixels, Which Must Not Move a Word to Another Line.
        let spare = (text.steady_width(1. / scale.max(0.01)) - text.width) * scale;
        // The Field Measures Bold Text as Drawn, So Its Lines Break Where the Painted Ones Do.
        let marks = text.spans.iter().map(|span| TextDecoration::new(span.range.clone(), highlight(span.marks, size))).collect();
        self.drawing.text_box.marks.set(marks, cx);
        // The Field Lies So That Its Caret Is Where the Painted One Is, and With It What an Input Method Shows.
        let caret = self.drawing.text_box.state.read(cx).cursor();
        let lines = text.lines();
        let on = lines.partition_point(|line| line.start <= caret).saturating_sub(1);
        let indent = lines.get(on).map_or(0., |line| text.indent(line)) * scale;
        let field = Editor::new(&self.drawing.text_box.state)
            .appearance(false)
            .gutter_style(GutterStyle::default().with_gap(px(0.)))
            // Of an Editor's Menu Only What Is for Text.
            .context_menu(|menu, _, _| {
                menu.menu("Cut", Box::new(input::Cut))
                    .menu("Copy", Box::new(input::Copy))
                    .menu("Paste", Box::new(input::Paste))
                    .separator()
                    .menu("Select All", Box::new(input::SelectAll))
            })
            .p_0()
            .h(px(text.text_height() * scale + 2. * EDITOR_INSET_Y))
            .font_family(SANS)
            .font_features(kerned())
            .text_size(px(size))
            .line_height(px(size * TextBox::LINE_HEIGHT));
        let top = (text.text_top() - text.y) * scale;
        let place = (offset.0 + text.x * scale, offset.1 + text.y * scale);
        let (width, height) = (text.width * scale, text.height() * scale);
        let layer = self.typed_layer(sketch, text, scale, cx)?;
        Some(
            div()
                .id("text-box-field")
                .key_context("TextBox")
                .absolute()
                .left(px(place.0))
                .top(px(place.1))
                .w(px(width))
                .h(px(height))
                // A Press in the Box Moves the Caret and Draws Nothing.
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_action(cx.listener(|this, _: &input::Escape, window, cx| {
                    this.stop_typing(window, cx);
                }))
                // The Field Would Look for the Line Above as if All Lines Started at the Left.
                .capture_action(cx.listener(|this, _: &input::MoveUp, _, cx| this.move_caret(false, false, cx)))
                .capture_action(cx.listener(|this, _: &input::MoveDown, _, cx| this.move_caret(true, false, cx)))
                .capture_action(cx.listener(|this, _: &gpui_kit::base::actions::SelectUp, _, cx| this.move_caret(false, true, cx)))
                .capture_action(cx.listener(|this, _: &gpui_kit::base::actions::SelectDown, _, cx| this.move_caret(true, true, cx)))
                .child(div().absolute().inset(px(-FRAME_GAP)).rounded(px(2.)).border_1().border_color(palette.accent))
                .child(
                    // The Field Pads Its Text and Wraps It Short of Its Own Width, So It Is Wider Than the Box.
                    div()
                        .absolute()
                        .left(px(indent - FIELD_INSET_LEFT))
                        .right(px(-indent - EDITOR_INSET_X - FIELD_WRAP_MARGIN - spare))
                        .top(px(top - EDITOR_INSET_Y))
                        .opacity(0.)
                        .child(field),
                )
                .child(layer),
        )
    }

    /// The text box being typed in as it is painted at rest, with the selection under its text and the
    /// caret over it. A press in it moves the caret and a drag selects, as they do in a field.
    fn typed_layer(&self, sketch: &Sketch, text: TextBox, scale: f32, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let palette = self.palette;
        let shown = sketch.typing.as_ref()?.shown.clone();
        let image = sketch.image.is_some().then_some((sketch.inked.drawing.width, sketch.inked.drawing.height));
        let field = self.drawing.text_box.state.clone();
        let (selecting, caret_colour) = (cx.theme().selection, cx.theme().caret);
        let outliner = cx.entity().downgrade();
        let item = Item::Text(text.clone());
        let look = Look::of(&item);
        let paint = move |bounds: Bounds<Pixels>, hitbox: Hitbox, window: &mut Window, cx: &mut App| {
            let origin = bounds.origin;
            let (x, y) = (text.x, text.y);
            let to_window = move |at_x: f32, at_y: f32| point(origin.x + px((at_x - x) * scale), origin.y + px((at_y - y) * scale));
            let Look::Lines(rows) = &look else { return };
            // Placed Like the Painted Lines, Whose Colour Does Not Move Them.
            let rows = place_rows(window, &text, rows, scale, palette.ink, to_window);
            let (selection, caret, focused, y) = {
                let field = field.read(cx);
                let y = field.prepaint_caret_geometry().map(|caret| caret.cursor_bounds().center().y);
                (field.selected_range(), field.cursor(), field.focus_handle(cx).is_focused(window), y)
            };
            let height = px(text.size * TextBox::LINE_HEIGHT * scale);
            let mut typed = shown.borrow_mut();
            (typed.rows, typed.height) = (rows, height);
            for part in typed.selected(&selection) {
                window.paint_quad(fill(part, selecting));
            }
            let within = window.content_mask().bounds;
            let image = image.map(|(width, height)| Bounds::from_corners(to_window(0., 0.), to_window(width, height)));
            paint_ink(window, &item, &look, within, image, scale, &palette, to_window, cx);
            let other = if caret == selection.start { selection.end } else { selection.start };
            let row = typed.row_of(caret, y);
            if focused
                && window.is_window_active()
                && typed.lit((caret, other))
                && let Some(left) = typed.across(row, caret)
                && let Some(top) = typed.rows.get(row).map(|row| row.corner.y)
            {
                // As Tall as the Letters, With a Little Room.
                let inset = height * 0.1;
                let line = Bounds::new(point(left, top + inset), size(px(CARET_WIDTH), height - inset * 2.));
                window.paint_quad(fill(line, caret_colour));
            }
            drop(typed);

            window.set_cursor_style(CursorStyle::IBeam, &hitbox);
            let (pressed, held) = (outliner.clone(), outliner.clone());
            let (pressed_in, held_in) = (shown.clone(), shown.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                    return;
                }
                let at = pressed_in.borrow().byte_at(event.position);
                match event.button {
                    MouseButton::Left => {
                        cx.stop_propagation();
                        window.prevent_default();
                        pressed.update(cx, |this, cx| this.press_text(at, event.click_count, event.modifiers.shift, window, cx)).ok();
                    }
                    // The Field Opens Its Menu, but Would Move the Caret by Its Own Lines.
                    MouseButton::Right => {
                        let pressed = pressed.clone();
                        let selection = pressed.read_with(cx, |this, cx| this.drawing.text_box.state.read(cx).selected_range());
                        let Ok(selection) = selection else { return };
                        let selection = if selection.contains(&at) { selection } else { at..at };
                        window.defer(cx, move |_, cx| {
                            pressed.update(cx, |this, cx| this.select_text(selection, false, cx)).ok();
                        });
                    }
                    _ => {}
                }
            });
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && event.pressed_button == Some(MouseButton::Left) {
                    let at = held_in.borrow().byte_at(event.position);
                    held.update(cx, |this, cx| this.drag_text(at, cx)).ok();
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    outliner
                        .update(cx, |this, _| {
                            if let Some(typing) = this.drawing.sketch.as_mut().and_then(|sketch| sketch.typing.as_mut()) {
                                typing.pressed = None;
                            }
                        })
                        .ok();
                }
            });
        };
        Some(canvas(|bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal), paint).absolute().size_full())
    }

    /// Selects `range` of the text being typed, with the caret at its start when `reversed`.
    fn select_text(&mut self, range: Range<usize>, reversed: bool, cx: &mut Context<Self>) {
        self.drawing.text_box.state.update(cx, |field, cx| field.set_selected_range_with_direction(range, reversed, cx));
        cx.notify();
    }

    /// A press on the byte `at` of the text being typed: moves the caret there, or with `extend` the end
    /// of the selection; a second click selects the word and a third the paragraph.
    pub(crate) fn press_text(&mut self, at: usize, clicks: usize, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.drawing.text_box.state.read(cx);
        let (value, selection, caret) = (field.value(), field.selected_range(), field.cursor());
        let anchor = if caret == selection.start { selection.end } else { selection.start };
        let pressed = match clicks {
            _ if extend => anchor..anchor,
            0 | 1 => at..at,
            2 => word_at(&value, at),
            _ => {
                let start = value[..at].rfind('\n').map_or(0, |index| index + 1);
                start..value[at..].find('\n').map_or(value.len(), |index| at + index)
            }
        };
        let Some(typing) = self.drawing.sketch.as_mut().and_then(|sketch| sketch.typing.as_mut()) else { return };
        typing.pressed = Some(pressed.clone());
        self.drawing.text_box.state.update(cx, |field, cx| field.focus(window, cx));
        if extend {
            self.drag_text(at, cx);
        } else {
            self.select_text(pressed, false, cx);
        }
    }

    /// Selects from what was pressed to the byte `at` while the button is held.
    pub(crate) fn drag_text(&mut self, at: usize, cx: &mut Context<Self>) {
        let typing = self.drawing.sketch.as_ref().and_then(|sketch| sketch.typing.as_ref());
        let Some(pressed) = typing.and_then(|typing| typing.pressed.clone()) else { return };
        if at < pressed.start {
            self.select_text(at..pressed.end, true, cx);
        } else {
            self.select_text(pressed.start..at.max(pressed.end), false, cx);
        }
    }

    /// Moves the caret to the line below it, or the one above, or with `extend` the end of the selection.
    /// From the last or the first line the field moves it, to the end or the start.
    fn move_caret(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let field = self.drawing.text_box.state.read(cx);
        let (selection, caret) = (field.selected_range(), field.cursor());
        let y = field.prepaint_caret_geometry().map(|caret| caret.cursor_bounds().center().y);
        let Some(typing) = self.drawing.sketch.as_mut().and_then(|sketch| sketch.typing.as_mut()) else { return };
        let typed = typing.shown.borrow();
        let row = typed.row_of(caret, y);
        let to = if down { row + 1 } else { row.wrapping_sub(1) };
        if to >= typed.rows.len() {
            return;
        }
        let aim = typing.aim.filter(|(at, _)| *at == caret).map(|(_, x)| x);
        let Some(x) = aim.or_else(|| typed.across(row, caret)) else { return };
        let at = typed.nearest(to, x);
        drop(typed);
        typing.aim = Some((at, x));
        let anchor = if caret == selection.start { selection.end } else { selection.start };
        let anchor = if extend { anchor } else { at };
        self.select_text(anchor.min(at)..anchor.max(at), at < anchor, cx);
        cx.stop_propagation();
    }

    /// The bar that formats and aligns the text box typed in or selected, above the box or, where there is
    /// no room, below it. `room` is the size of the canvas's element, on which a canvas point `p` is at
    /// `offset + p * scale`.
    pub(super) fn render_text_bar(
        &self, sketch: &Sketch, offset: (f32, f32), scale: f32, room: (f32, f32), cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        // While the Box Is Dragged the Bar Would Only Be in the Way.
        if sketch.is_moving() {
            return None;
        }
        let text = self.typed(cx).or_else(|| sketch.selected_text().cloned())?;
        let marks = match &sketch.typing {
            Some(typing) => typing.marks(&self.drawing.text_box.state.read(cx).selected_range()),
            None => text.marks_in(0..text.text.len()),
        };
        let palette = self.palette;
        let (left, top) = (offset.0 + text.x * scale, offset.1 + text.y * scale - FRAME_GAP);
        let bottom = top + text.height() * scale + 2. * FRAME_GAP;
        let above = top - TEXT_BAR_GAP - TEXT_BAR.1;
        let top = if above >= 0. { above } else { bottom + TEXT_BAR_GAP };
        // On the Board the Bar Stays in View Beside a Box Larger Than It.
        let top = if sketch.board.is_some() { top.min(room.1 - TEXT_BAR.1 - TEXT_BAR_GAP).max(0.) } else { top };
        let left = (left - FRAME_GAP).min(room.0 - TEXT_BAR.0).max(0.);
        let marks = Mark::ALL.map(|mark| {
            let (icon, title) = match mark {
                Mark::Bold => ("bold", "Bold"),
                Mark::Italic => ("italic", "Italic"),
                Mark::Underline => ("underline", "Underline"),
                Mark::Strike => ("strikethrough", "Strikethrough"),
            };
            let choose = cx.listener(move |this, _, _, cx| {
                this.mark_text(mark, cx);
            });
            ToolButton::new(("text-mark", mark as usize), icon).tooltip(title).active(marks.has(mark)).on_click(choose)
        });
        let aligns = TextAlign::ALL.map(|align| {
            let (icon, title) = match align {
                TextAlign::Left => ("text-align-start", "Align Left"),
                TextAlign::Center => ("text-align-center", "Align Center"),
                TextAlign::Right => ("text-align-end", "Align Right"),
            };
            let choose = cx.listener(move |this, _, _, cx| {
                this.change_text(cx, |text| text.align = align);
            });
            ToolButton::new(("text-align", align as usize), icon).tooltip(title).active(text.align == align).on_click(choose)
        });
        // A Box as Tall as Its Text Has No Room to Move It in, Which Dragging Its Lower Side Makes.
        let roomy = text.height() > text.text_height();
        let places = TextPlace::ALL.map(|place| {
            let (icon, title) = match place {
                TextPlace::Top => ("align-vertical-justify-start", "Align Top"),
                TextPlace::Middle => ("align-vertical-justify-center", "Align Middle"),
                TextPlace::Bottom => ("align-vertical-justify-end", "Align Bottom"),
            };
            let choose = cx.listener(move |this, _, _, cx| {
                this.change_text(cx, |text| text.place = place);
            });
            let button = ToolButton::new(("text-place", place as usize), icon).tooltip(title).enabled(roomy);
            button.active(roomy && text.place == place).on_click(choose)
        });
        let bar = board::toolbar(palette)
            .id("text-bar")
            .absolute()
            .left(px(left))
            .top(px(top))
            .shadow_md()
            // A Press Keeps the Field Focused, So the Selection Stays.
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                cx.stop_propagation();
                window.prevent_default();
            })
            .children(marks)
            .child(board::separator(palette))
            .children(aligns)
            .child(board::separator(palette))
            .children(places);
        // Over the Blocks Below a Drawing in the Page. The Board Is Itself Deferred and Would Cover It.
        Some(if sketch.board.is_some() { bar.into_any_element() } else { deferred(bar).with_priority(1).into_any_element() })
    }

    /// Follows the text box's field: leaving it stores the text, and tabs become the spaces a text box
    /// shows them as.
    pub(crate) fn on_text_box(&mut self, field: &Entity<EditorState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // The Window Losing the Focus Blurs the Field Too, Which Then Still Holds the Keys.
            InputEvent::Blur if field.focus_handle(cx).is_focused(window) => {
                self.stop_typing(window, cx);
            }
            InputEvent::Blur => {
                self.store_typing(cx);
            }
            InputEvent::Change => {
                cx.notify();
                let value = field.read(cx).value();
                let caret = value[..field.read(cx).selected_range().end].replace('\t', TextBox::TAB).len();
                let tabbed = value.contains('\t');
                let value = value.replace('\t', TextBox::TAB);
                if let Some(typing) = self.drawing.sketch.as_mut().and_then(|sketch| sketch.typing.as_mut()) {
                    typing.follow(&value, caret);
                }
                if tabbed {
                    field.update(cx, |field, cx| {
                        field.set_value(value, window, cx);
                        field.set_selected_range(caret..caret, cx);
                    });
                }
            }
            _ => {}
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// The word around the byte `at` of `text`, or the run of spaces or other characters there.
fn word_at(text: &str, at: usize) -> Range<usize> {
    let kind = |character: char| match character {
        '\n' => 0,
        _ if character.is_whitespace() => 1,
        _ if character.is_alphanumeric() || matches!(character, '_' | '\'' | '\u{2019}') => 2,
        _ => 3,
    };
    // At the End of a Word the Word Before It Is Meant.
    let after = text[at..].chars().next().map(kind).unwrap_or_default();
    let before = text[..at].chars().next_back().map(kind).unwrap_or_default();
    let chosen = if after == 2 || (after != 0 && before != 2) { after } else { before };
    if chosen == 0 {
        return at..at;
    }
    let start = text[..at].char_indices().rev().take_while(|(_, character)| kind(*character) == chosen).last();
    let end = text[at..].char_indices().find(|(_, character)| kind(*character) != chosen);
    start.map_or(at, |(index, _)| index)..end.map_or(text.len(), |(index, _)| at + index)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_ink::Colour;

    #[::core::prelude::v1::test]
    fn a_double_click_selects_the_word() {
        let word = |text: &'static str, at: usize| &text[word_at(text, at)];
        assert_eq!((word("a \u{e9}t\u{e9}, it's", 4), word("a word", 6), word("a word", 1)), ("\u{e9}t\u{e9}", "word", "a"));
        assert_eq!((word("it's", 1), word("a   b", 2), word("a ...", 3)), ("it's", "   ", "..."));
        assert_eq!((word("", 0), word("a\n\nb", 2)), ("", ""));
    }

    #[::core::prelude::v1::test]
    fn typing_keeps_the_formatting_of_the_text() {
        let bold = Marks::default().with(Mark::Bold, true);
        let mut typing = Typing::new(
            None,
            &TextBox {
                text: "a word".into(),
                ..TextBox::new(Colour::Ink, 20., (0., 0.), 200.)
            },
        );
        typing.text.set_mark(2..6, Mark::Bold, true);
        let parts =
            |typing: &Typing| typing.text.spans.iter().map(|span| typing.text.text[span.range.clone()].to_owned()).collect::<Vec<_>>();
        assert_eq!((typing.marks(&(2..6)), typing.marks(&(0..6)), typing.marks(&(6..6))), (bold, Marks::default(), bold));

        // Formatting Chosen With Nothing Selected Is for What Is Typed There Next.
        typing.next = Some((6, Marks::default()));
        assert_eq!(typing.marks(&(6..6)), Marks::default());
        typing.follow("a word!", 7);
        assert_eq!((parts(&typing), typing.next), (vec!["word".to_owned()], None));
        typing.next = Some((0, bold));
        typing.follow("a word!?", 8);
        assert_eq!(parts(&typing), ["word"], "typed elsewhere");

        // Deleting the Word and Undoing That Brings Its Formatting Back.
        typing.follow("a !?", 2);
        assert!(typing.text.spans.is_empty());
        typing.follow("a word!?", 6);
        assert_eq!(parts(&typing), ["word"]);
    }
}

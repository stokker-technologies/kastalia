/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Drawing blocks: a ```` ```drawing ```` fence shown as a canvas of handwritten strokes.
//
// A drawing at rest is painted from its strokes as vector paths, so it is sharp at every zoom, and
// carries the hover Copy button and a right-click menu like diagrams. A click opens it for drawing:
// a toolbar with the pen, highlighter and eraser, the colours and Undo appears above it, and a grip
// under it changes its height. Each finished stroke, erase gesture or resize is one `EditBlock`,
// so it enters the undo history and reaches SQLite like typing does, and nothing runs on the edit
// path while the pen moves except adding a point to the stroke in progress.
//
// GPUI does not deliver pen pressure yet, so a pen draws as a mouse and the width follows the
// speed: fast strokes thin out, as with a real pen. Points keep a pressure value, so real pressure
// can replace the estimate without changing the stored format.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

// Third Party Imports
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner, key};
use crate::clipboard::{self, Copy};
use crate::components::{HoverTools, ToolButton, h_stack, icon, v_stack};
use crate::theme::{Palette, zoom};
use kastalia_domain::NodeId;
use kastalia_domain::edits::EditBlock;
use kastalia_domain::markup::fence;
use kastalia_ink::{Colour, Drawing, LANGUAGE, Point as Sample, Stroke, Tool, outline};

/* === Constants === */

/// Stroke widths at middle pressure, in logical pixels.
const PEN_WIDTH: f32 = 2.5;
const HIGHLIGHTER_WIDTH: f32 = 14.;

/// How far the eraser reaches around the pointer, in logical pixels.
const ERASER_RADIUS: f32 = 6.;

/// How far the pointer must move before a stroke takes another point, in logical pixels.
const MIN_STEP: f32 = 0.75;

/// The pointer travel per event at which a stroke is thinnest, standing in for pen pressure.
const FAST_STEP: f32 = 24.;

/// How much larger a copied drawing is than its canvas, so it stays sharp where it is pasted.
const COPY_SCALE: f32 = 2.;

/// How many drawings at rest keep their outlines between frames.
const CACHE_LIMIT: usize = 64;

/// The space kept around the strokes when a whiteboard canvas grows, in canvas pixels.
const BOARD_MARGIN: f32 = 40.;

/// The space around a whiteboard canvas when it is fitted to the window, in logical pixels.
const BOARD_PADDING: f32 = 40.;

/// How far a whiteboard zooms out and in.
const BOARD_ZOOM: (f32, f32) = (0.1, 8.);

/// The zoom of one toolbar step.
const ZOOM_STEP: f32 = 1.25;

/* === Macros === */

/* === Type Aliases === */

/// A filled outline in canvas pixels, with its colour and opacity.
type Shape = (Vec<(f32, f32)>, Colour, f32);

/* === Structs === */

/// A drawing with its strokes outlined, ready to paint.
#[derive(Debug)]
pub struct Inked {
    pub drawing: Drawing,
    shapes: Vec<Shape>,
}

/// Drawings at rest, outlined once per text and kept while they are shown.
#[derive(Default)]
pub struct Inks {
    inked: RefCell<HashMap<String, Rc<Inked>>>,
}

/// The drawing open for drawing, its tools and the gesture in progress.
pub struct Sketch {
    pub block: NodeId,
    pub brush: Brush,
    pub colour: Colour,
    inked: Rc<Inked>,
    stroke: Option<Stroke>,
    erased: bool,

    /// Where a resize started, in window pixels, and the height then.
    resize: Option<(Pixels, f32)>,

    /// Window pixels per canvas pixel, as last painted.
    scale: Rc<Cell<f32>>,

    /// The view of the drawing when it is open as a whiteboard over the whole window.
    pub board: Option<Rc<Cell<View>>>,
}

/// How a whiteboard shows its canvas: a canvas point `p` is painted at `offset + p * zoom` from the
/// board's corner. The canvas paints it, so panning and zooming with the pointer need no render.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub offset: (f32, f32),
    pub zoom: f32,

    /// False until the first paint fits the canvas to the board.
    pub fitted: bool,

    /// The board's size, as last painted.
    pub size: (f32, f32),

    /// Where a pan started, in window pixels, and the offset then.
    pan: Option<(Point<Pixels>, (f32, f32))>,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brush {
    Pen,
    Highlighter,
    Eraser,
    Hand,
}

/* === Traits === */

/* === Implementations === */

impl Inked {
    fn new(drawing: Drawing) -> Self {
        let shapes = drawing.strokes.iter().map(shape).collect();
        Self { drawing, shapes }
    }
}

impl Inks {
    /// The drawing written as `body`, outlined.
    pub fn get(&self, body: &str) -> Rc<Inked> {
        let mut inked = self.inked.borrow_mut();
        if let Some(found) = inked.get(body) {
            return found.clone();
        }
        if inked.len() >= CACHE_LIMIT {
            inked.clear();
        }
        let made = Rc::new(Inked::new(Drawing::parse(body)));
        inked.insert(body.to_owned(), made.clone());
        made
    }
}

impl Brush {
    fn icon(self) -> &'static str {
        match self {
            Self::Pen => "pen",
            Self::Highlighter => "highlighter",
            Self::Eraser => "eraser",
            Self::Hand => "hand",
        }
    }
}

impl View {
    fn new() -> Self {
        Self {
            offset: (0., 0.),
            zoom: 1.,
            fitted: false,
            size: (0., 0.),
            pan: None,
        }
    }

    /// Shows all of a canvas of `width` by `height` in the middle of the board.
    fn fit(&mut self, width: f32, height: f32) {
        let (w, h) = self.size;
        let zoom = ((w - 2. * BOARD_PADDING) / width.max(1.)).min((h - 2. * BOARD_PADDING) / height.max(1.));
        self.zoom = zoom.clamp(BOARD_ZOOM.0, BOARD_ZOOM.1.min(2.));
        self.offset = ((w - width * self.zoom) / 2., (h - height * self.zoom) / 2.);
        self.fitted = true;
    }

    /// Zooms by `factor`, keeping the point at `at` (from the board's corner) where it is.
    fn zoom_at(&mut self, factor: f32, at: (f32, f32)) {
        let zoom = (self.zoom * factor).clamp(BOARD_ZOOM.0, BOARD_ZOOM.1);
        let ratio = zoom / self.zoom;
        self.offset = (at.0 - (at.0 - self.offset.0) * ratio, at.1 - (at.1 - self.offset.1) * ratio);
        self.zoom = zoom;
    }
}

impl Outliner {
    /// Opens the drawing block `block` for drawing, leaving any block being edited.
    pub(crate) fn start_sketch(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        self.stop_editing();
        let Some(body) = self.drawing_body(block) else { return };
        let (brush, colour) = self.sketch.as_ref().map_or((Brush::Pen, Colour::Ink), |sketch| (sketch.brush, sketch.colour));
        self.sketch = Some(Sketch {
            block,
            brush,
            colour,
            inked: Rc::new(Inked::new(Drawing::parse(&body))),
            stroke: None,
            erased: false,
            resize: None,
            scale: Rc::new(Cell::new(1.)),
            board: None,
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Closes the whiteboard when the open drawing is on one, otherwise the open drawing; false when
    /// none is open.
    pub(crate) fn stop_sketch(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(sketch) = self.sketch.as_mut().filter(|sketch| sketch.board.is_some()) {
            sketch.board = None;
            if sketch.brush == Brush::Hand {
                sketch.brush = Brush::Pen;
            }
            cx.notify();
            return true;
        }
        let open = self.sketch.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    /// Opens the open drawing as a whiteboard over the whole window.
    pub(crate) fn expand_sketch(&mut self, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        sketch.board = Some(Rc::new(Cell::new(View::new())));
        cx.notify();
    }

    /// Zooms the whiteboard by `factor` around its middle, or fits the canvas to it with `None`.
    pub(crate) fn zoom_board(&mut self, factor: Option<f32>, cx: &mut Context<Self>) {
        let Some(sketch) = &self.sketch else { return };
        let Some(board) = &sketch.board else { return };
        let mut view = board.get();
        match factor {
            Some(factor) => view.zoom_at(factor, (view.size.0 / 2., view.size.1 / 2.)),
            None => view.fit(sketch.inked.drawing.width, sketch.inked.drawing.height),
        }
        board.set(view);
        cx.notify();
    }

    /// Reads the open drawing again from its block, after undo or redo changed it.
    pub(crate) fn reload_sketch(&mut self) {
        let Some(block) = self.sketch.as_ref().map(|sketch| sketch.block) else { return };
        match self.drawing_body(block) {
            Some(body) => {
                if let Some(sketch) = &mut self.sketch {
                    sketch.inked = Rc::new(Inked::new(Drawing::parse(&body)));
                    sketch.stroke = None;
                    sketch.erased = false;
                    sketch.resize = None;
                }
            }
            None => self.sketch = None,
        }
    }

    /// The body of `block` when it is a drawing.
    fn drawing_body(&self, block: NodeId) -> Option<String> {
        self.workspace.read(|graph| {
            let node = graph.node(block)?;
            fence(&node.content).filter(|fence| fence.language == LANGUAGE).map(|fence| fence.body.to_owned())
        })
    }

    pub(crate) fn sketch_press(&mut self, at: Sample, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        match sketch.brush {
            Brush::Eraser => erase(sketch, at),
            Brush::Hand => {}
            brush => {
                let (tool, width) = match brush {
                    Brush::Highlighter => (Tool::Highlighter, HIGHLIGHTER_WIDTH),
                    _ => (Tool::Pen, PEN_WIDTH),
                };
                sketch.stroke = Some(Stroke {
                    tool,
                    colour: sketch.colour,
                    width,
                    points: vec![at],
                });
            }
        }
        cx.notify();
    }

    pub(crate) fn sketch_drag(&mut self, at: Sample, y: Pixels, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        if let Some((start, height)) = sketch.resize {
            let mut drawing = sketch.inked.drawing.clone();
            drawing.set_height((height + (y - start).as_f32() / sketch.scale.get().max(0.01)).round());
            sketch.inked = Rc::new(Inked {
                drawing,
                shapes: sketch.inked.shapes.clone(),
            });
            cx.notify();
            return;
        }
        if sketch.brush == Brush::Eraser {
            erase(sketch, at);
            cx.notify();
            return;
        }
        let Some(stroke) = &mut sketch.stroke else { return };
        let Some(last) = stroke.points.last().copied() else { return };
        let step = ((at.x - last.x).powi(2) + (at.y - last.y).powi(2)).sqrt();
        if step < MIN_STEP {
            return;
        }
        // Faster Movement Draws Thinner, Eased So the Width Changes Smoothly.
        let target = 0.75 - step.min(FAST_STEP) / FAST_STEP * 0.45;
        stroke.points.push(Sample {
            pressure: last.pressure * 0.7 + target * 0.3,
            ..at
        });
        cx.notify();
    }

    /// Ends the gesture in progress and stores what it changed as one edit.
    pub(crate) fn sketch_release(&mut self, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        let mut changed = std::mem::take(&mut sketch.erased) || sketch.resize.take().is_some();
        let mut drawing = sketch.inked.drawing.clone();
        if let Some(stroke) = sketch.stroke.take() {
            drawing.strokes.push(stroke);
            changed = true;
        }
        if !changed {
            return;
        }
        if let Some(board) = &sketch.board {
            // On a Whiteboard the Canvas Grows to Hold What Was Drawn, and the View Keeps Still.
            let shift = drawing.grow_to_fit(BOARD_MARGIN);
            let mut view = board.get();
            view.offset = (view.offset.0 - shift.0 * view.zoom, view.offset.1 - shift.1 * view.zoom);
            board.set(view);
        }
        let block = sketch.block;
        sketch.inked = Rc::new(Inked::new(drawing));
        let content = sketch.inked.drawing.fence();
        let result = self.workspace.apply(EditBlock { block, content });
        self.report(result);
        self.layout = None;
        cx.notify();
    }

    pub(crate) fn start_resize(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(sketch) = &mut self.sketch else { return };
        sketch.resize = Some((y, sketch.inked.drawing.height));
        cx.notify();
    }

    /// Puts the drawing written as `body` on the clipboard as an image on the page's background.
    pub(crate) fn copy_drawing(&mut self, body: &str, cx: &mut Context<Self>) {
        let palette = self.palette;
        let drawing = Drawing::parse(body);
        let copied = kastalia_ink::png(&drawing, COPY_SCALE, |colour| rgb(colour_of(colour, &palette)), Some(rgb(palette.ground)))
            .ok_or_else(|| "The drawing could not be drawn.".to_owned())
            .and_then(|png| clipboard::copy(Copy::Image { bytes: png, kind: "image/png".into() }, cx));
        match copied {
            Ok(()) => self.inform("Copied the drawing."),
            Err(error) => self.status = Some(error.into()),
        }
        cx.notify();
    }

    /// A drawing block that is not being edited as text: at rest, or open for drawing. A drawing
    /// open on the whiteboard shows at rest in its block.
    pub(crate) fn render_drawing(&self, id: NodeId, body: String, cx: &mut Context<Self>) -> AnyElement {
        match &self.sketch {
            Some(sketch) if sketch.block == id && sketch.board.is_none() => self.render_sketch(id, sketch, cx),
            _ => self.render_drawing_at_rest(id, body, cx),
        }
    }

    fn render_drawing_at_rest(&self, id: NodeId, body: String, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let inked = self.inks.get(&body);
        let empty = inked.drawing.strokes.is_empty();
        let (copied, menu_body, outliner) = (body.clone(), body, cx.entity().downgrade());
        let content = div()
            .id(("drawing", key(id)))
            .w_full()
            .py_1()
            .cursor_pointer()
            .child(
                frame(&inked.drawing, cx)
                    .rounded_md()
                    .when(empty, |frame| frame.bg(palette.plate))
                    .child(paint(inked, None, Vec::new(), palette, None, None))
                    .when(empty, |frame| {
                        frame.child(
                            div()
                                .absolute()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.))
                                .text_color(palette.faint)
                                .child("Click to Draw"),
                        )
                    }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.start_sketch(id, window, cx);
                }),
            )
            .context_menu(move |popup, _, _| {
                let (image, source, delete) = (outliner.clone(), outliner.clone(), outliner.clone());
                let image_body = menu_body.clone();
                popup
                    .item(PopupMenuItem::new("Copy Image").on_click(move |_, _, cx| {
                        image.update(cx, |this, cx| this.copy_drawing(&image_body, cx)).ok();
                    }))
                    .item(PopupMenuItem::new("Edit Source").on_click(move |_, window, cx| {
                        source.update(cx, |this, cx| this.edit(id, Caret::End, window, cx)).ok();
                    }))
                    .separator()
                    .item(PopupMenuItem::new("Delete").on_click(move |_, window, cx| {
                        delete.update(cx, |this, cx| this.delete_block(id, window, cx)).ok();
                    }))
            });
        HoverTools::new(("drawing-tools", key(id)), content)
            .tool(ToolButton::new("copy", "copy").on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.copy_drawing(&copied, cx);
            })))
            .into_any_element()
    }

    /// The open drawing as a whiteboard over the whole window, when it is on one.
    pub(crate) fn render_whiteboard(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sketch = self.sketch.as_ref()?;
        let board = sketch.board.clone()?;
        let palette = self.palette;
        let current = sketch.stroke.iter().map(shape).collect();
        let hand = sketch.brush == Brush::Hand;
        let surface = div().relative().flex_1().overflow_hidden().child(paint(
            sketch.inked.clone(),
            Some(cx.entity().downgrade()),
            current,
            palette,
            None,
            Some((board, hand)),
        ));
        let toolbar =
            h_stack().w_full().justify_center().p_2().border_b_1().border_color(palette.rule).child(self.sketch_toolbar(sketch, cx));
        Some(
            deferred(v_stack().id("whiteboard").absolute().inset_0().occlude().bg(palette.ground).child(toolbar).child(surface))
                .with_priority(3)
                .into_any_element(),
        )
    }

    /// The tools of the open drawing: brushes, colours, undo and the view, then Done.
    fn sketch_toolbar(&self, sketch: &Sketch, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let on_board = sketch.board.as_ref().map(|board| board.get());
        let brushes: &[Brush] = if on_board.is_some() {
            &[Brush::Pen, Brush::Highlighter, Brush::Eraser, Brush::Hand]
        } else {
            &[Brush::Pen, Brush::Highlighter, Brush::Eraser]
        };
        let brushes = brushes.iter().map(|&brush| {
            ToolButton::new(brush.icon(), brush.icon()).active(sketch.brush == brush).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(sketch) = &mut this.sketch {
                    sketch.brush = brush;
                }
                cx.notify();
            }))
        });
        let colours = Colour::ALL.map(|colour| {
            let chosen = sketch.colour == colour && matches!(sketch.brush, Brush::Pen | Brush::Highlighter);
            div()
                .id(colour.name())
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .when(chosen, |swatch| swatch.border_2().border_color(palette.accent))
                .child(div().size(px(14.)).rounded_full().bg(colour_of(colour, &palette)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(sketch) = &mut this.sketch {
                        sketch.colour = colour;
                        if matches!(sketch.brush, Brush::Eraser | Brush::Hand) {
                            sketch.brush = Brush::Pen;
                        }
                    }
                    cx.notify();
                }))
        });
        let separator = || div().w(px(1.)).h(px(18.)).mx_1().bg(palette.rule);
        let view = match on_board {
            None => h_stack().child(ToolButton::new("expand", "maximize-2").on_click(cx.listener(|this, _, _, cx| this.expand_sketch(cx)))),
            Some(view) => h_stack()
                .gap_0p5()
                .child(
                    ToolButton::new("zoom-out", "zoom-out")
                        .on_click(cx.listener(|this, _, _, cx| this.zoom_board(Some(1. / ZOOM_STEP), cx))),
                )
                .child(
                    div()
                        .min_w(px(44.))
                        .text_center()
                        .text_size(px(12.))
                        .text_color(palette.muted)
                        .child(format!("{:.0}%", view.zoom * 100.)),
                )
                .child(ToolButton::new("zoom-in", "zoom-in").on_click(cx.listener(|this, _, _, cx| this.zoom_board(Some(ZOOM_STEP), cx))))
                .child(ToolButton::new("fit", "scan").on_click(cx.listener(|this, _, _, cx| this.zoom_board(None, cx))))
                .child(ToolButton::new("shrink", "minimize-2").on_click(cx.listener(|this, _, _, cx| {
                    this.stop_sketch(cx);
                }))),
        };
        h_stack()
            .self_start()
            .gap_0p5()
            .p_0p5()
            .rounded_md()
            .bg(palette.ground)
            .border_1()
            .border_color(palette.rule)
            .children(brushes)
            .child(separator())
            .children(colours)
            .child(separator())
            .child(ToolButton::new("undo", "undo-2").on_click(cx.listener(|this, _, window, cx| this.history(true, window, cx))))
            .child(separator())
            .child(view)
            .child(separator())
            .child(
                h_stack()
                    .id("done")
                    .gap_1()
                    .px_2()
                    .h(px(28.))
                    .rounded(px(2.))
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(palette.muted)
                    .hover(move |done| done.bg(palette.plate))
                    .child(icon("check", palette.muted, 16.))
                    .child("Done")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sketch = None;
                        cx.notify();
                    })),
            )
    }

    fn render_sketch(&self, id: NodeId, sketch: &Sketch, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let toolbar = self.sketch_toolbar(sketch, cx);
        let current = sketch.stroke.iter().map(shape).collect();
        let grip = div()
            .id(("drawing-grip", key(id)))
            .w_full()
            .h(px(12.))
            .flex()
            .justify_center()
            .cursor(CursorStyle::ResizeUpDown)
            .child(icon("grip-horizontal", palette.faint, 14.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.start_resize(event.position.y, cx);
                }),
            );
        v_stack()
            .w_full()
            .py_1()
            .gap_1()
            .child(toolbar)
            .child(
                frame(&sketch.inked.drawing, cx)
                    .rounded_md()
                    .border_1()
                    .border_color(palette.rule)
                    .bg(palette.plate.opacity(0.35))
                    .child(paint(sketch.inked.clone(), Some(cx.entity().downgrade()), current, palette, Some(sketch.scale.clone()), None)),
            )
            .child(grip)
            .into_any_element()
    }
}

/* === Public Functions === */

/// The colour a stroke colour paints in `palette`: ink follows the text, the others are lighter
/// on dark themes so they keep their contrast.
pub fn colour_of(colour: Colour, palette: &Palette) -> Hsla {
    let (hue, saturation, light, dark) = match colour {
        Colour::Ink => return palette.ink,
        Colour::Red => (10., 0.70, 0.45, 0.64),
        Colour::Blue => (215., 0.56, 0.42, 0.68),
        Colour::Green => (123., 0.35, 0.36, 0.60),
        Colour::Amber => (40., 0.78, 0.49, 0.60),
    };
    hsla(hue / 360., saturation, if palette.dark { dark } else { light }, 1.)
}

/* === Private Functions === */

fn shape(stroke: &Stroke) -> Shape {
    (outline(stroke), stroke.colour, stroke.tool.alpha())
}

/// Removes the strokes the eraser touches at `at`.
fn erase(sketch: &mut Sketch, at: Sample) {
    let mut drawing = sketch.inked.drawing.clone();
    if drawing.erase(at, ERASER_RADIUS) {
        sketch.inked = Rc::new(Inked::new(drawing));
        sketch.erased = true;
    }
}

/// The box a drawing is shown in: its own size, shrunk to fit the column without changing shape.
fn frame(drawing: &Drawing, cx: &App) -> Div {
    div().relative().w_full().max_w(px(drawing.width * zoom(cx))).aspect_ratio(drawing.width / drawing.height.max(1.))
}

/// Paints the strokes of `inked` and the stroke in progress; with an `outliner`, also takes the
/// pointer: presses, drags and releases on the canvas draw, and a resize follows the pointer
/// anywhere in the window until the button is released.
///
/// On a whiteboard (`board`, with whether the hand is chosen) the canvas follows the board's view
/// and is painted as a page on the board: strokes may leave it and it grows on release. The middle
/// button, or the left one with the hand, pans; the wheel pans, and zooms with the secondary key.
fn paint(
    inked: Rc<Inked>, outliner: Option<WeakEntity<Outliner>>, current: Vec<Shape>, palette: Palette, scale_out: Option<Rc<Cell<f32>>>,
    board: Option<(Rc<Cell<View>>, bool)>,
) -> impl IntoElement {
    let (width, height) = (inked.drawing.width, inked.drawing.height);
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            // A Canvas Point p Is Painted at origin + offset + p * scale.
            let (offset, scale) = match &board {
                Some((view, _)) => {
                    let mut shown = view.get();
                    shown.size = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
                    if !shown.fitted {
                        shown.fit(width, height);
                        // The Toolbar Shows the Zoom the Fit Chose.
                        if let Some(outliner) = outliner.clone() {
                            cx.defer(move |cx| {
                                outliner.update(cx, |_, cx| cx.notify()).ok();
                            });
                        }
                    }
                    view.set(shown);
                    (shown.offset, shown.zoom)
                }
                None => ((0., 0.), bounds.size.width.as_f32() / width.max(1.)),
            };
            if let Some(out) = &scale_out {
                out.set(scale);
            }
            let origin = bounds.origin;
            let to_window = move |x: f32, y: f32| point(origin.x + px(offset.0 + x * scale), origin.y + px(offset.1 + y * scale));
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                if board.is_some() {
                    let page = Bounds::from_corners(to_window(0., 0.), to_window(width, height));
                    window.paint_quad(fill(page, palette.plate.opacity(0.35)));
                    window.paint_quad(gpui_kit::outline(page, palette.rule, BorderStyle::Solid));
                }
                for (points, colour, alpha) in inked.shapes.iter().chain(current.iter()) {
                    let mut path = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions { fill_rule: FillRule::NonZero }));
                    let mut corners = points.iter().map(|&(x, y)| to_window(x, y));
                    let Some(first) = corners.next() else { continue };
                    path.move_to(first);
                    for corner in corners {
                        path.line_to(corner);
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, colour_of(*colour, &palette).opacity(*alpha));
                    }
                }
            });
            let Some(outliner) = outliner else { return };
            let hand = board.as_ref().is_some_and(|(_, hand)| *hand);
            window.set_cursor_style(if hand { CursorStyle::OpenHand } else { CursorStyle::Crosshair }, &hitbox);
            let on_board = board.is_some();
            // Window Positions Become Canvas Pixels, Kept Inside the Canvas Unless on a Whiteboard.
            let at = move |position: Point<Pixels>| {
                let (x, y) = ((position.x - origin.x).as_f32() - offset.0, (position.y - origin.y).as_f32() - offset.1);
                let (x, y) = (x / scale, y / scale);
                Sample {
                    x: if on_board { x } else { x.clamp(0., width) },
                    y: if on_board { y } else { y.clamp(0., height) },
                    pressure: 0.5,
                }
            };
            let view = board.map(|(view, _)| view);
            let press = outliner.clone();
            let press_view = view.clone();
            let pressed = hitbox.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !pressed.is_hovered(window) {
                    return;
                }
                if let Some(view) = &press_view
                    && (event.button == MouseButton::Middle || (event.button == MouseButton::Left && hand))
                {
                    cx.stop_propagation();
                    let mut moved = view.get();
                    moved.pan = Some((event.position, moved.offset));
                    view.set(moved);
                } else if event.button == MouseButton::Left {
                    cx.stop_propagation();
                    press.update(cx, |this, cx| this.sketch_press(at(event.position), cx)).ok();
                }
            });
            let drag = outliner.clone();
            let drag_view = view.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                if let Some(view) = &drag_view
                    && let Some((start, from)) = view.get().pan
                {
                    let mut moved = view.get();
                    moved.offset = (from.0 + (event.position.x - start.x).as_f32(), from.1 + (event.position.y - start.y).as_f32());
                    view.set(moved);
                    window.refresh();
                } else if event.pressed_button == Some(MouseButton::Left) {
                    drag.update(cx, |this, cx| this.sketch_drag(at(event.position), event.position.y, cx)).ok();
                }
            });
            let release = outliner.clone();
            let release_view = view.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                if let Some(view) = &release_view
                    && view.get().pan.is_some()
                {
                    let mut moved = view.get();
                    moved.pan = None;
                    view.set(moved);
                } else if event.button == MouseButton::Left {
                    release.update(cx, |this, cx| this.sketch_release(cx)).ok();
                }
            });
            let Some(view) = view else { return };
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                    return;
                }
                cx.stop_propagation();
                let delta = event.delta.pixel_delta(px(20.));
                let mut moved = view.get();
                if event.modifiers.secondary(cx) {
                    let factor = 1.002_f32.powf(delta.y.as_f32());
                    moved.zoom_at(factor, ((event.position.x - origin.x).as_f32(), (event.position.y - origin.y).as_f32()));
                } else {
                    moved.offset = (moved.offset.0 + delta.x.as_f32(), moved.offset.1 + delta.y.as_f32());
                }
                view.set(moved);
                // The Toolbar Shows the Zoom.
                outliner.update(cx, |_, cx| cx.notify()).ok();
            });
        },
    )
    .absolute()
    .size_full()
}

/// A colour as 8-bit RGB.
fn rgb(colour: Hsla) -> [u8; 3] {
    let rgba = Rgba::from(colour);
    [rgba.r, rgba.g, rgba.b].map(|channel| (channel.clamp(0., 1.) * 255.).round() as u8)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn colours_follow_the_theme() {
        let (light, dark) = (Palette::light(), Palette::dark());
        assert_eq!(colour_of(Colour::Ink, &light), light.ink);
        assert_eq!(colour_of(Colour::Ink, &dark), dark.ink);
        assert!(colour_of(Colour::Blue, &dark).l > colour_of(Colour::Blue, &light).l);
        assert_eq!(rgb(hsla(0., 0., 1., 1.)), [255, 255, 255]);
    }

    #[::core::prelude::v1::test]
    fn drawings_at_rest_are_outlined_once_per_text() {
        let inks = Inks::default();
        let body = "size 300 100\npen ink 2 1,1 50,50";
        let first = inks.get(body);
        assert!(Rc::ptr_eq(&first, &inks.get(body)));
        assert_eq!(first.shapes.len(), 1);
        assert_eq!(first.drawing.width, 300.);
    }

    #[::core::prelude::v1::test]
    fn whiteboards_fit_and_zoom_around_the_pointer() {
        let mut view = View::new();
        view.size = (1000., 600.);
        view.fit(800., 400.);
        assert!(view.fitted);
        assert!((view.zoom - 1.15).abs() < 1e-3, "{}", view.zoom);
        assert!((view.offset.0 - (1000. - 800. * view.zoom) / 2.).abs() < 1e-3);
        // The Canvas Point Under the Pointer Stays Under It.
        let at = (300., 200.);
        let before = ((at.0 - view.offset.0) / view.zoom, (at.1 - view.offset.1) / view.zoom);
        view.zoom_at(2., at);
        let after = ((at.0 - view.offset.0) / view.zoom, (at.1 - view.offset.1) / view.zoom);
        assert!((before.0 - after.0).abs() < 1e-3 && (before.1 - after.1).abs() < 1e-3);
        view.zoom_at(1000., at);
        assert_eq!(view.zoom, BOARD_ZOOM.1);
    }
}

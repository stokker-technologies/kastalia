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
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brush {
    Pen,
    Highlighter,
    Eraser,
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
        }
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
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Closes the open drawing; false when none is open.
    pub(crate) fn stop_sketch(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.sketch.take().is_some();
        if open {
            cx.notify();
        }
        open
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

    /// A drawing block that is not being edited as text: at rest, or open for drawing.
    pub(crate) fn render_drawing(&self, id: NodeId, body: String, cx: &mut Context<Self>) -> AnyElement {
        match &self.sketch {
            Some(sketch) if sketch.block == id => self.render_sketch(id, sketch, cx),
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
                    .child(paint(inked, None, Vec::new(), palette, None))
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

    fn render_sketch(&self, id: NodeId, sketch: &Sketch, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let brushes = [Brush::Pen, Brush::Highlighter, Brush::Eraser].map(|brush| {
            ToolButton::new(brush.icon(), brush.icon()).active(sketch.brush == brush).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(sketch) = &mut this.sketch {
                    sketch.brush = brush;
                }
                cx.notify();
            }))
        });
        let colours = Colour::ALL.map(|colour| {
            let chosen = sketch.colour == colour && sketch.brush != Brush::Eraser;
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
                        if sketch.brush == Brush::Eraser {
                            sketch.brush = Brush::Pen;
                        }
                    }
                    cx.notify();
                }))
        });
        let separator = || div().w(px(1.)).h(px(18.)).mx_1().bg(palette.rule);
        let toolbar = h_stack()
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
                        this.stop_sketch(cx);
                    })),
            );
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
                    .child(paint(sketch.inked.clone(), Some(cx.entity().downgrade()), current, palette, Some(sketch.scale.clone()))),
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
fn paint(
    inked: Rc<Inked>, outliner: Option<WeakEntity<Outliner>>, current: Vec<Shape>, palette: Palette, scale_out: Option<Rc<Cell<f32>>>,
) -> impl IntoElement {
    let width = inked.drawing.width;
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let scale = bounds.size.width.as_f32() / width.max(1.);
            if let Some(out) = &scale_out {
                out.set(scale);
            }
            let origin = bounds.origin;
            for (points, colour, alpha) in inked.shapes.iter().chain(current.iter()) {
                let mut path = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions { fill_rule: FillRule::NonZero }));
                let mut corners = points.iter().map(|(x, y)| point(origin.x + px(x * scale), origin.y + px(y * scale)));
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
            let Some(outliner) = outliner else { return };
            window.set_cursor_style(CursorStyle::Crosshair, &hitbox);
            let height = inked.drawing.height;
            // Window Positions Become Canvas Pixels, Kept Inside the Canvas.
            let at = move |position: Point<Pixels>| Sample {
                x: ((position.x - origin.x).as_f32() / scale).clamp(0., width),
                y: ((position.y - origin.y).as_f32() / scale).clamp(0., height),
                pressure: 0.5,
            };
            let press = outliner.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && event.button == MouseButton::Left && hitbox.is_hovered(window) {
                    cx.stop_propagation();
                    press.update(cx, |this, cx| this.sketch_press(at(event.position), cx)).ok();
                }
            });
            let drag = outliner.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && event.pressed_button == Some(MouseButton::Left) {
                    drag.update(cx, |this, cx| this.sketch_drag(at(event.position), event.position.y, cx)).ok();
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                    outliner.update(cx, |this, cx| this.sketch_release(cx)).ok();
                }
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
}

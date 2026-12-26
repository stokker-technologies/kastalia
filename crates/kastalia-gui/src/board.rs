/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Boards: a block shown over the whole window in full screen, on a dot grid that pans and zooms.
// A drawing's whiteboard (see `drawing`), a diagram's full-screen view (see `fenced`)
// and an image's full-screen view (see `image_board`) share the view, the grid, the pointer's pan
// and zoom, the toolbar's view tools and the window's full screen, so all feel the same: the wheel
// zooms around the pointer, a drag with the middle button pans (Shift or the secondary key with the
// wheel pans too), Fit fills the board with all of it, and Escape or the shrink button closes the board.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::Cell;
use std::rc::Rc;

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::{ToolButton, h_stack, icon, v_stack};
use crate::theme::{Palette, ui};

/* === Constants === */

/// The space around a board's content when it is fitted to the window, in logical pixels.
const BOARD_PADDING: f32 = 24.;

/// The spacing of the dot grid in canvas pixels, and the closest the dots may be on screen before
/// every other one is left out, in logical pixels.
const GRID_STEP: f32 = 32.;
const GRID_MIN_GAP: f32 = 24.;

/// How far a board zooms out and in.
pub const BOARD_ZOOM: (f32, f32) = (0.1, 8.);

/// The zoom of one toolbar step.
pub const ZOOM_STEP: f32 = 1.25;

/* === Macros === */

/* === Type Aliases === */

/// An `Outliner` method that zooms a board by a factor, or fits it with `None`.
pub type ZoomBy = fn(&mut Outliner, Option<f32>, &mut Context<Outliner>);

/* === Structs === */

/// How a board shows its canvas: a canvas point `p` is painted at `offset + p * zoom` from the
/// board's corner. The board's canvas paints it, so panning and zooming with the pointer need no
/// render.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub offset: (f32, f32),
    pub zoom: f32,

    /// False until the first paint fits the content to the board.
    pub fitted: bool,

    /// True once the pointer pans, zooms or draws; until then the content is fitted again when the
    /// board changes size, as when the window goes full screen.
    pub touched: bool,

    /// The board's size, as last painted.
    pub size: (f32, f32),

    /// Where a pan started, in window pixels, and the offset then.
    pub pan: Option<(Point<Pixels>, (f32, f32))>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl View {
    pub fn new() -> Self {
        Self {
            offset: (0., 0.),
            zoom: 1.,
            fitted: false,
            touched: false,
            size: (0., 0.),
            pan: None,
        }
    }

    /// Fills the board with the canvas rectangle `extent` (left, top, right, bottom), in the middle and
    /// at a zoom of `most` at most.
    pub fn fit(&mut self, extent: (f32, f32, f32, f32), most: f32) {
        let (w, h) = self.size;
        let (width, height) = ((extent.2 - extent.0).max(1.), (extent.3 - extent.1).max(1.));
        let zoom = ((w - 2. * BOARD_PADDING) / width).min((h - 2. * BOARD_PADDING) / height);
        self.zoom = zoom.clamp(BOARD_ZOOM.0, most);
        self.offset = ((w - width * self.zoom) / 2. - extent.0 * self.zoom, (h - height * self.zoom) / 2. - extent.1 * self.zoom);
        self.fitted = true;
    }

    /// Zooms by `factor`, keeping the point at `at` (from the board's corner) where it is.
    pub fn zoom_at(&mut self, factor: f32, at: (f32, f32)) {
        let zoom = (self.zoom * factor).clamp(BOARD_ZOOM.0, BOARD_ZOOM.1);
        let ratio = zoom / self.zoom;
        self.offset = (at.0 - (at.0 - self.offset.0) * ratio, at.1 - (at.1 - self.offset.1) * ratio);
        self.zoom = zoom;
    }

    /// Follows the board's painted `size`, fitting `extent` on the first paint and, until the
    /// pointer touches the board, whenever its size changes, no larger than its own size; true when it
    /// fitted.
    pub fn follow(&mut self, size: (f32, f32), extent: (f32, f32, f32, f32)) -> bool {
        self.follow_up_to(size, extent, 1.)
    }

    /// As [`Self::follow`], fitting at a zoom of `most` at most.
    pub fn follow_up_to(&mut self, size: (f32, f32), extent: (f32, f32, f32, f32), most: f32) -> bool {
        let resized = self.size != size;
        self.size = size;
        let fit = !self.fitted || (resized && !self.touched);
        if fit {
            self.fit(extent, most);
        }
        fit
    }

    /// Zooms by the toolbar's `factor` around the middle, or fills the board with `extent` with
    /// `None`.
    pub fn step(&mut self, factor: Option<f32>, extent: (f32, f32, f32, f32)) {
        match factor {
            Some(factor) => self.zoom_at(factor, (self.size.0 / 2., self.size.1 / 2.)),
            None => self.fit(extent, BOARD_ZOOM.1),
        }
        self.touched = true;
    }
}

impl Default for View {
    fn default() -> Self {
        Self::new()
    }
}

impl Outliner {
    /// Whether a board covers the window: a drawing's whiteboard or a diagram in full screen.
    fn board_open(&self) -> bool {
        self.drawing.sketch.as_ref().is_some_and(|sketch| sketch.board.is_some())
            || self.diagram_board.is_some()
            || self.image_board.is_some()
    }

    /// Puts the window in full screen while a board is open, and back when it closes, unless it was
    /// full screen already.
    pub(crate) fn sync_fullscreen(&mut self, window: &mut Window) {
        let board = self.board_open();
        if board && !self.board_fullscreen && !window.is_fullscreen() {
            window.toggle_fullscreen();
            self.board_fullscreen = true;
        } else if !board && self.board_fullscreen {
            if window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            self.board_fullscreen = false;
        }
    }
}

/* === Public Functions === */

/// A board over the whole window: its toolbar centred along the top, then its surface.
pub fn overlay(id: &'static str, palette: Palette, toolbar: impl IntoElement, surface: impl IntoElement) -> AnyElement {
    let toolbar = h_stack().w_full().justify_center().p_2().border_b_1().border_color(palette.rule).child(toolbar);
    deferred(v_stack().id(id).absolute().inset_0().occlude().bg(palette.ground).child(toolbar).child(surface))
        .with_priority(3)
        .into_any_element()
}

/// The strip that holds a board's tools, and an open drawing's.
pub fn toolbar(palette: Palette) -> Div {
    h_stack().self_start().gap_0p5().p_0p5().rounded_md().bg(palette.ground).border_1().border_color(palette.rule)
}

/// A thin line between groups of tools.
pub fn separator(palette: Palette) -> Div {
    div().w(px(1.)).h(px(18.)).mx_1().bg(palette.rule)
}

/// The view tools of an open board: the zoom tools, and the shrink button that closes the board.
pub fn view_tools(
    zoom: f32, palette: Palette, cx: &mut Context<Outliner>, zoom_by: ZoomBy, close: fn(&mut Outliner, &mut Window, &mut Context<Outliner>),
) -> Div {
    zoom_tools(zoom, palette, cx, zoom_by).child(
        ToolButton::new("shrink", "minimize-2")
            .tooltip("Exit Full Screen")
            .on_click(cx.listener(move |this, _, window, cx| close(this, window, cx))),
    )
}

/// Zoom out, the zoom, zoom in and Fit.
pub fn zoom_tools(zoom: f32, palette: Palette, cx: &mut Context<Outliner>, zoom_by: ZoomBy) -> Div {
    h_stack()
        .gap_0p5()
        .child(
            ToolButton::new("zoom-out", "zoom-out")
                .tooltip("Zoom Out")
                .on_click(cx.listener(move |this, _, _, cx| zoom_by(this, Some(1. / ZOOM_STEP), cx))),
        )
        .child(div().min_w(px(44.)).text_center().text_size(ui(12.)).text_color(palette.muted).child(format!("{:.0}%", zoom * 100.)))
        .child(
            ToolButton::new("zoom-in", "zoom-in")
                .tooltip("Zoom In")
                .on_click(cx.listener(move |this, _, _, cx| zoom_by(this, Some(ZOOM_STEP), cx))),
        )
        .child(ToolButton::new("fit", "scan").tooltip("Fit").on_click(cx.listener(move |this, _, _, cx| zoom_by(this, None, cx))))
}

/// The Done button that ends a toolbar: an open drawing's, a whiteboard's and the code box's.
pub fn done(palette: Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    h_stack()
        .id("done")
        .test_support()
        .gap_1()
        .px_2()
        .h(px(28.))
        .rounded(px(2.))
        .cursor_pointer()
        .text_size(ui(13.))
        .text_color(palette.muted)
        .hover(move |done| done.bg(palette.plate))
        .child(icon("check", palette.muted, 16.))
        .child("Done")
        .on_click(on_click)
}

/// Paints the dot grid over `bounds` for the view `offset` and `zoom`, leaving out dots while they
/// would crowd.
pub fn paint_grid(window: &mut Window, bounds: Bounds<Pixels>, offset: (f32, f32), zoom: f32, colour: Hsla) {
    let mut step = GRID_STEP * zoom;
    while step < GRID_MIN_GAP {
        step *= 2.;
    }
    let (width, height) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
    let (first_x, first_y) = (offset.0.rem_euclid(step), offset.1.rem_euclid(step));
    let dot = px(2.);
    let mut y = first_y;
    while y < height {
        let mut x = first_x;
        while x < width {
            let at = point(bounds.origin.x + px(x) - dot / 2., bounds.origin.y + px(y) - dot / 2.);
            window.paint_quad(fill(Bounds::new(at, size(dot, dot)), colour).corner_radii(dot / 2.));
            x += step;
        }
        y += step;
    }
}

/// Starts a pan of `view` at the pointer's `position`.
pub fn start_pan(view: &Cell<View>, position: Point<Pixels>) {
    let mut moved = view.get();
    moved.touched = true;
    moved.pan = Some((position, moved.offset));
    view.set(moved);
}

/// Follows a pan of `view` to the pointer's `position`; false when no pan is in progress.
pub fn follow_pan(view: &Cell<View>, position: Point<Pixels>, window: &mut Window) -> bool {
    let Some((start, from)) = view.get().pan else { return false };
    let mut moved = view.get();
    moved.offset = (from.0 + (position.x - start.x).as_f32(), from.1 + (position.y - start.y).as_f32());
    view.set(moved);
    window.refresh();
    true
}

/// Ends a pan of `view`; false when none was in progress.
pub fn end_pan(view: &Cell<View>) -> bool {
    let mut moved = view.get();
    let panning = moved.pan.take().is_some();
    view.set(moved);
    panning
}

/// Pans `view` while the middle button, or the left one when `left`, is dragged over `hitbox`,
/// with the open or closed hand as the pointer.
pub fn pointer_pans(window: &mut Window, hitbox: &Hitbox, view: &Rc<Cell<View>>, left: bool) {
    let panning = view.get().pan.is_some();
    window.set_cursor_style(if panning { CursorStyle::ClosedHand } else { CursorStyle::OpenHand }, hitbox);
    let (press_view, pressed) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        let button = event.button == MouseButton::Middle || (left && event.button == MouseButton::Left);
        if phase == DispatchPhase::Bubble && button && pressed.is_hovered(window) {
            cx.stop_propagation();
            start_pan(&press_view, event.position);
            window.refresh();
        }
    });
    let drag_view = view.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
        if phase == DispatchPhase::Bubble {
            follow_pan(&drag_view, event.position, window);
        }
    });
    let release_view = view.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, window, _| {
        if phase == DispatchPhase::Bubble && end_pan(&release_view) {
            window.refresh();
        }
    });
}

/// Zooms `view` around the pointer with the wheel over `hitbox`, and pans it with the wheel while
/// Shift or the secondary key is held; the board's corner is at `origin`.
pub fn on_scroll(window: &mut Window, hitbox: Hitbox, view: Rc<Cell<View>>, origin: Point<Pixels>, outliner: WeakEntity<Outliner>) {
    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
            return;
        }
        cx.stop_propagation();
        let delta = event.delta.pixel_delta(px(20.));
        let mut moved = view.get();
        moved.touched = true;
        if event.modifiers.shift || event.modifiers.secondary(cx) {
            moved.offset = (moved.offset.0 + delta.x.as_f32(), moved.offset.1 + delta.y.as_f32());
        } else {
            moved.zoom_at(wheel_zoom(delta.y.as_f32()), ((event.position.x - origin.x).as_f32(), (event.position.y - origin.y).as_f32()));
        }
        view.set(moved);
        // The Toolbar Shows the Zoom.
        outliner.update(cx, |_, cx| cx.notify()).ok();
    });
}

/// The zoom factor of a wheel turn of `delta` pixels: up zooms in, down zooms out.
pub fn wheel_zoom(delta: f32) -> f32 {
    1.002_f32.powf(delta)
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn boards_fit_and_zoom_around_the_pointer() {
        let mut view = View::new();
        view.size = (1000., 600.);
        view.fit((100., 50., 500., 250.), 1.);
        assert!(view.fitted);
        assert_eq!(view.zoom, 1., "no larger than its own size");
        assert_eq!(view.offset, (500. - 200. - 100., 300. - 100. - 50.), "the content sits in the middle");
        view.fit((0., 0., 2000., 400.), 1.);
        assert!((view.zoom - (1000. - 2. * BOARD_PADDING) / 2000.).abs() < 1e-3, "{}", view.zoom);
        // The Canvas Point Under the Pointer Stays Under It.
        let at = (300., 200.);
        let before = ((at.0 - view.offset.0) / view.zoom, (at.1 - view.offset.1) / view.zoom);
        view.zoom_at(2., at);
        let after = ((at.0 - view.offset.0) / view.zoom, (at.1 - view.offset.1) / view.zoom);
        assert!((before.0 - after.0).abs() < 1e-3 && (before.1 - after.1).abs() < 1e-3);
        view.zoom_at(1000., at);
        assert_eq!(view.zoom, BOARD_ZOOM.1);
    }

    #[::core::prelude::v1::test]
    fn boards_fit_again_on_resize_until_touched() {
        let mut view = View::new();
        let extent = (0., 0., 400., 200.);
        assert!(view.follow((800., 600.), extent), "the first paint fits");
        assert!(!view.follow((800., 600.), extent), "the same size keeps the view");
        assert!(view.follow((1600., 1000.), extent), "going full screen fits again");
        view.step(Some(ZOOM_STEP), extent);
        assert!((view.zoom - ZOOM_STEP).abs() < 1e-3);
        assert!(!view.follow((800., 600.), extent), "a touched board keeps its view");
        view.step(None, extent);
        assert_eq!(view.zoom, (800. - 2. * BOARD_PADDING) / 400., "Fit fills the board, larger than its own size too");
        view.step(None, (0., 0., 10., 10.));
        assert_eq!(view.zoom, BOARD_ZOOM.1);
    }

    #[::core::prelude::v1::test]
    fn the_wheel_zooms_in_when_turned_up() {
        assert!(wheel_zoom(120.) > 1.);
        assert!(wheel_zoom(-120.) < 1.);
        assert!((wheel_zoom(120.) * wheel_zoom(-120.) - 1.).abs() < 1e-4, "a turn back undoes the zoom");
    }
}

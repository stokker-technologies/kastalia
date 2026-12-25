/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Formula images for rendered blocks. `kastalia-math` typesets each formula once into a coverage
// mask, off the window's thread; this tints the mask with the theme's ink and keeps the image, so a block drawn again reuses
// both. Images the cache lets go of are handed back to the window, which frees their atlas space.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::{Cell, RefCell};
use std::sync::Arc;

// Third Party Imports
use gpui_kit::*;
use image::{Frame, RgbaImage};

// Local Imports
use crate::app::Outliner;
use crate::later::Later;
use crate::theme::TEXT_SIZE;
use kastalia_math::{Formulas, Request};

/* === Constants === */

/// How much larger than the text a formula is set, so New Computer Modern's lowercase matches the
/// x-height of the Roboto around it.
const MATH_SCALE: f32 = 1.2;

/// Formula images kept, besides those on screen.
const IMAGE_LIMIT: usize = 1024;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The formula images of the open graph, at the window's scale.
pub struct Math {
    formulas: Arc<Formulas>,
    images: Later<Key, Option<Shown>>,
    retired: RefCell<Vec<Arc<RenderImage>>>,
    scale: Cell<f32>,
    zoom: Cell<f32>,
}

/// A typeset formula ready to draw, sized in logical pixels.
#[derive(Clone, Debug)]
pub struct Shown {
    pub image: Arc<RenderImage>,
    pub width: f32,
    pub height: f32,

    /// Distance from the top to the formula's baseline.
    pub baseline: f32,

    /// Whether the formula is set on a line of its own.
    pub display: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    source: String,
    color: [u8; 4],
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Math {
    pub fn new() -> Self {
        Self {
            formulas: Arc::new(Formulas::new()),
            images: Later::default(),
            retired: RefCell::default(),
            scale: Cell::new(1.),
            zoom: Cell::new(1.),
        }
    }

    /// Follows the window's scale and the text zoom; a change typesets every formula again when it
    /// is next shown.
    pub fn set_view(&self, scale: f32, zoom: f32) {
        if scale != self.scale.get() || zoom != self.zoom.get() {
            self.scale.set(scale);
            self.zoom.set(zoom);
            self.retire();
        }
    }

    /// The image for the formula `source` in `color`, or `None` while it is typeset and when it does
    /// not typeset, so the block shows its source instead.
    pub fn shown(&self, source: &str, color: Hsla) -> Option<Shown> {
        let key = Key {
            source: source.to_owned(),
            color: bytes(color),
        };
        self.images.get(&key).flatten()
    }

    /// Typesets the formulas the last frame was missing.
    pub fn start(&self, cx: &mut Context<Outliner>) {
        self.images.start(|this| &this.math.images, self.typesetting(), cx);
    }

    /// How a formula becomes its image at the window's scale and zoom.
    fn typesetting(&self) -> impl Fn(&Key) -> Option<Shown> + Send + use<> {
        let (formulas, scale, zoom) = (self.formulas.clone(), self.scale.get(), self.zoom.get());
        move |key| {
            let formula = formulas.get(&Request {
                source: &key.source,
                size: TEXT_SIZE * MATH_SCALE * zoom,
                scale,
            });
            let formula = formula.as_ref().as_ref().ok()?;
            let [red, green, blue, alpha] = key.color;
            let mut pixels = Vec::with_capacity(formula.mask.len() * 4);
            for &coverage in &formula.mask {
                // GPUI Draws Straight BGRA.
                pixels.extend_from_slice(&[blue, green, red, ((u16::from(coverage) * u16::from(alpha)) / 255) as u8]);
            }
            let buffer = RgbaImage::from_raw(formula.pixel_width, formula.pixel_height, pixels)?;
            Some(Shown {
                image: Arc::new(RenderImage::new([Frame::new(buffer)])),
                width: formula.width,
                height: formula.height,
                baseline: formula.baseline,
                display: formula.display,
            })
        }
    }

    /// Typesets what was asked for at once, for tests without a window.
    #[cfg(test)]
    pub fn settle(&self) {
        self.images.settle(self.typesetting());
    }

    /// Starts a frame, and frees the atlas space of images no longer shown.
    pub fn release(&self, window: &mut Window) {
        self.retired.borrow_mut().extend(self.images.next_frame(IMAGE_LIMIT).into_iter().flatten().map(|shown| shown.image));
        for image in self.retired.borrow_mut().drain(..) {
            window.drop_image(image).ok();
        }
    }

    fn retire(&self) {
        self.retired.borrow_mut().extend(self.images.clear().into_iter().flatten().map(|shown| shown.image));
        self.formulas.clear();
    }
}

impl Default for Math {
    fn default() -> Self {
        Self::new()
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn bytes(color: Hsla) -> [u8; 4] {
    let rgba = Rgba::from(color);
    [rgba.r, rgba.g, rgba.b, rgba.a].map(|channel| (channel.clamp(0., 1.) * 255.).round() as u8)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn formulas_are_tinted_once_and_reused() {
        let math = Math::new();
        let ink = hsla(0., 0., 0.1, 1.);
        let shown = |source: &str, ink: Hsla| {
            math.shown(source, ink);
            math.settle();
            math.shown(source, ink)
        };
        assert!(math.shown("a^2", ink).is_none(), "a frame does not wait for a formula");
        let first = shown("a^2", ink).unwrap();
        assert!(Arc::ptr_eq(&first.image, &shown("a^2", ink).unwrap().image));
        assert!(!Arc::ptr_eq(&first.image, &shown("a^2", hsla(0., 0., 0.9, 1.)).unwrap().image));
        assert!(shown("frac(1", ink).is_none());
        math.set_view(2., 1.);
        assert_eq!(math.retired.borrow().len(), 2);
        assert!(shown("a^2", ink).unwrap().width > 0.);
    }
}

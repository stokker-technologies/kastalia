/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Formula images for rendered blocks. `syllogos-math` typesets each formula once into a coverage
// mask; this tints the mask with the theme's ink and keeps the image, so a block drawn again reuses
// both. Images the cache lets go of are handed back to the window, which frees their atlas space.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::*;
use image::{Frame, RgbaImage};

// Local Imports
use crate::theme::TEXT_SIZE;
use syllogos_math::{Formulas, Request};

/* === Constants === */

/// How much larger than the text a formula is set, so New Computer Modern's lowercase matches the
/// x-height of the Roboto around it.
const MATH_SCALE: f32 = 1.2;

/// Formula images kept before the cache starts over.
const IMAGE_LIMIT: usize = 1024;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The formula images of the open graph, at the window's scale.
pub struct Math {
    formulas: Formulas,
    images: RefCell<HashMap<Key, Option<Shown>>>,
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
            formulas: Formulas::new(),
            images: RefCell::default(),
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

    /// The image for the formula `source` in `color`, or `None` when it does not typeset, so the
    /// block shows its source instead.
    pub fn shown(&self, source: &str, color: Hsla) -> Option<Shown> {
        let key = Key {
            source: source.to_owned(),
            color: bytes(color),
        };
        if let Some(shown) = self.images.borrow().get(&key) {
            return shown.clone();
        }
        let formula = self.formulas.get(&Request {
            source,
            size: TEXT_SIZE * MATH_SCALE * self.zoom.get(),
            scale: self.scale.get(),
        });
        let shown = formula.as_ref().as_ref().ok().and_then(|formula| {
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
        });
        if self.images.borrow().len() >= IMAGE_LIMIT {
            self.retire();
        }
        self.images.borrow_mut().insert(key, shown.clone());
        shown
    }

    /// Frees the atlas space of images the cache let go of.
    pub fn release(&self, window: &mut Window) {
        for image in self.retired.borrow_mut().drain(..) {
            window.drop_image(image).ok();
        }
    }

    fn retire(&self) {
        let mut retired = self.retired.borrow_mut();
        retired.extend(self.images.borrow_mut().drain().filter_map(|(_, shown)| shown.map(|shown| shown.image)));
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
        let first = math.shown("a^2", ink).unwrap();
        assert!(Arc::ptr_eq(&first.image, &math.shown("a^2", ink).unwrap().image));
        assert!(!Arc::ptr_eq(&first.image, &math.shown("a^2", hsla(0., 0., 0.9, 1.)).unwrap().image));
        assert!(math.shown("frac(1", ink).is_none());
        math.set_view(2., 1.);
        assert_eq!(math.retired.borrow().len(), 2);
        assert!(math.shown("a^2", ink).unwrap().width > 0.);
    }
}

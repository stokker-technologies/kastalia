/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Diagram images for ```` ```d2 ```` blocks. `kastalia-diagram` draws each diagram in a worker
// process and caches its SVG; this asks for diagrams off the UI thread, turns the SVG into an
// image at the window's scale and keeps it, so a block drawn again costs a lookup. A block whose
// diagram is not ready yet shows its last image or a placeholder, so typing and scrolling never
// wait for D2.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::*;
use image::{Frame, RgbaImage};

// Local Imports
use crate::app::Outliner;
use crate::figure::widest;
use crate::theme::Palette;
use kastalia_diagram::{Error, Theme};

/* === Constants === */

/// Diagrams drawn at once; more wait for the next frame, so a page of diagrams cannot start a
/// crowd of workers.
const IN_FLIGHT: usize = 4;

/// Diagram images kept before the cache starts over.
const IMAGE_LIMIT: usize = 256;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The diagrams of the open window, in the current theme and at the window's scale.
pub struct Diagrams {
    service: Arc<kastalia_diagram::Diagrams>,
    theme: Theme,
    scale: Cell<f32>,

    /// The text zoom, and the most room a diagram can have, in logical pixels: they say how far a small
    /// one is enlarged, and so how many pixels it needs to stay sharp.
    room: Cell<(f32, (f32, f32))>,

    /// Bumped whenever the theme, scale or room changes, so answers to older requests are dropped.
    generation: Cell<u64>,
    states: RefCell<HashMap<String, State>>,
    in_flight: Cell<usize>,
    retired: RefCell<Vec<Arc<RenderImage>>>,
}

/// A drawn diagram ready to paint.
#[derive(Clone, Debug)]
pub struct Shown {
    pub image: Arc<RenderImage>,

    /// The size in logical pixels.
    pub width: f32,
    pub height: f32,

    pub svg: Arc<str>,
}

/* === Enums === */

/// Where one diagram stands.
#[derive(Clone, Debug)]
pub enum State {
    /// Waiting for a worker, or for room to start one.
    Pending,
    Ready(Shown),

    /// The source has a mistake, or D2 could not draw it; the message says which.
    Failed(String),
}

/* === Traits === */

/* === Implementations === */

impl Diagrams {
    /// Draws through workers started from `program`, keeping SVG in `cache`.
    pub fn new(program: PathBuf, cache: Option<PathBuf>) -> Self {
        Self::with_service(kastalia_diagram::Diagrams::new(program, cache))
    }

    pub fn with_service(service: kastalia_diagram::Diagrams) -> Self {
        Self {
            service: Arc::new(service),
            theme: theme(&Palette::light()),
            scale: Cell::new(1.),
            room: Cell::new((1., (0., 0.))),
            generation: Cell::new(0),
            states: RefCell::default(),
            in_flight: Cell::new(0),
            retired: RefCell::default(),
        }
    }

    /// Follows the app's palette; a new one draws every diagram again when it is next shown.
    pub fn set_palette(&mut self, palette: &Palette) {
        let theme = theme(palette);
        if theme != self.theme {
            self.theme = theme;
            self.retire();
        }
    }

    /// Follows the window's scale, the text zoom and the most room a diagram can have, its width and height
    /// in logical pixels.
    pub fn set_view(&self, scale: f32, zoom: f32, room: (f32, f32)) {
        if scale != self.scale.get() || (zoom, room) != self.room.get() {
            self.scale.set(scale);
            self.room.set((zoom, room));
            self.retire();
        }
    }

    /// The state of the diagram `source`, asking a worker for it when it is not known yet.
    pub fn state(&self, source: &str, cx: &mut Context<Outliner>) -> State {
        if let Some(state) = self.states.borrow().get(source) {
            return state.clone();
        }
        if self.in_flight.get() >= IN_FLIGHT {
            return State::Pending;
        }
        if self.states.borrow().len() >= IMAGE_LIMIT {
            self.retire();
        }
        self.states.borrow_mut().insert(source.to_owned(), State::Pending);
        self.in_flight.set(self.in_flight.get() + 1);
        let (service, theme, generation) = (self.service.clone(), self.theme.clone(), self.generation.get());
        let (scale, (zoom, room)) = (self.scale.get(), self.room.get());
        let source = source.to_owned();
        let drawing = cx.background_spawn({
            let source = source.clone();
            async move { draw(&service, &source, &theme, |size| scale * growth(size, zoom, room)) }
        });
        cx.spawn(async move |this, cx| {
            let state = drawing.await;
            this.update(cx, |this, cx| {
                let diagrams = &this.diagrams;
                diagrams.in_flight.set(diagrams.in_flight.get().saturating_sub(1));
                if diagrams.generation.get() == generation {
                    diagrams.states.borrow_mut().insert(source, state);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        State::Pending
    }

    /// The window's scale the diagrams are drawn at.
    pub fn scale(&self) -> f32 {
        self.scale.get()
    }

    /// Hands back an image drawn outside the cache, such as a sharper one for a diagram in full
    /// screen, so its atlas space is freed with the cache's.
    pub fn retire_image(&self, image: Arc<RenderImage>) {
        self.retired.borrow_mut().push(image);
    }

    /// Shows `svg` as the drawn diagram of `source`, for tests that cannot start a worker.
    #[cfg(test)]
    pub fn show(&self, source: &str, svg: &str) {
        let raster = kastalia_diagram::rasterize(svg, self.scale.get()).unwrap();
        let (width, height) = (raster.width, raster.height);
        let shown = Shown {
            image: image(raster).unwrap(),
            width,
            height,
            svg: svg.into(),
        };
        self.states.borrow_mut().insert(source.to_owned(), State::Ready(shown));
    }

    /// The workers and cache behind these diagrams, for drawing outside the window, such as exports.
    pub fn service(&self) -> Arc<kastalia_diagram::Diagrams> {
        self.service.clone()
    }

    /// The diagram `source` if it is drawn, without asking for it.
    pub fn ready(&self, source: &str) -> Option<Shown> {
        match self.states.borrow().get(source) {
            Some(State::Ready(shown)) => Some(shown.clone()),
            _ => None,
        }
    }

    /// Frees the atlas space of images the cache let go of.
    pub fn release(&self, window: &mut Window) {
        for image in self.retired.borrow_mut().drain(..) {
            window.drop_image(image).ok();
        }
    }

    fn retire(&self) {
        self.generation.set(self.generation.get() + 1);
        let mut retired = self.retired.borrow_mut();
        retired.extend(self.states.borrow_mut().drain().filter_map(|(_, state)| match state {
            State::Ready(shown) => Some(shown.image),
            _ => None,
        }));
    }
}

/* === Public Functions === */

/// The D2 theme for `palette`: neutrals from its ink to its ground, base colours from its link
/// colour fading into the ground, and accents from its bronze and muted text.
pub fn theme(palette: &Palette) -> Theme {
    let ground = palette.ground;
    let fade = |color: Hsla, amount: f32| hex(mix(color, ground, amount));
    Theme::new([
        ("N1", hex(palette.ink)),
        ("N2", hex(palette.muted)),
        ("N3", hex(palette.faint)),
        ("N4", fade(palette.faint, 0.35)),
        ("N5", fade(palette.faint, 0.6)),
        ("N6", hex(palette.plate)),
        ("N7", hex(ground)),
        ("B1", hex(palette.link)),
        ("B2", fade(palette.link, 0.2)),
        ("B3", fade(palette.link, 0.45)),
        ("B4", fade(palette.link, 0.7)),
        ("B5", fade(palette.link, 0.82)),
        ("B6", fade(palette.link, 0.9)),
        ("AA2", hex(palette.bronze)),
        ("AA4", fade(palette.bronze, 0.7)),
        ("AA5", fade(palette.bronze, 0.85)),
        ("AB4", fade(palette.muted, 0.7)),
        ("AB5", fade(palette.muted, 0.85)),
    ])
}

/// `raster` as an image GPUI can paint; `None` when its pixels do not match its size.
pub fn image(raster: kastalia_diagram::Raster) -> Option<Arc<RenderImage>> {
    let mut pixels = raster.pixels;
    // GPUI Draws Straight BGRA.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = RgbaImage::from_raw(raster.pixel_width, raster.pixel_height, pixels)?;
    Some(Arc::new(RenderImage::new([Frame::new(buffer)])))
}

/* === Private Functions === */

/// How much larger than its own size a diagram of `size` can show in `room`; it is never drawn smaller.
fn growth(size: (f32, f32), zoom: f32, room: (f32, f32)) -> f32 {
    (widest(size, zoom, room.1).min(room.0) / size.0.max(1.)).max(1.)
}

/// Draws one diagram into an image at the `scale` its size gets; runs on a background thread.
fn draw(service: &kastalia_diagram::Diagrams, source: &str, theme: &Theme, scale: impl Fn((f32, f32)) -> f32) -> State {
    let drawn = service.svg(source, theme).and_then(|svg| kastalia_diagram::rasterize_at(&svg, scale).map(|raster| (svg, raster)));
    match drawn {
        Ok((svg, raster)) => {
            let (width, height) = (raster.width, raster.height);
            match image(raster) {
                Some(image) => State::Ready(Shown { image, width, height, svg }),
                None => State::Failed(Error::Image("wrong image size".into()).to_string()),
            }
        }
        Err(error) => State::Failed(error.to_string()),
    }
}

fn mix(color: Hsla, toward: Hsla, amount: f32) -> Rgba {
    let (from, to) = (Rgba::from(color), Rgba::from(toward));
    let blend = |from: f32, to: f32| from + (to - from) * amount;
    Rgba {
        r: blend(from.r, to.r),
        g: blend(from.g, to.g),
        b: blend(from.b, to.b),
        a: 1.,
    }
}

fn hex(color: impl Into<Rgba>) -> String {
    let rgba: Rgba = color.into();
    let byte = |channel: f32| (channel.clamp(0., 1.) * 255.).round() as u8;
    // Translucent Colours Such as Hairlines Are Laid Over the Ground by `mix`, So Alpha Is Dropped.
    format!("#{:02X}{:02X}{:02X}", byte(rgba.r), byte(rgba.g), byte(rgba.b))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn small_diagrams_get_the_pixels_they_are_enlarged_to() {
        assert_eq!(growth((400., 100.), 1., (800., 1000.)), 2., "the column is the limit");
        assert_eq!(growth((1600., 400.), 1., (800., 1000.)), 1., "one shrunk to its column keeps its pixels");
        assert_eq!(growth((100., 20.), 1., (4000., 1000.)), kastalia_domain::layout::MAX_GROWTH);
    }

    #[::core::prelude::v1::test]
    fn themes_follow_the_palette_and_fade_into_the_ground() {
        let (light, dark) = (theme(&Palette::light()), theme(&Palette::dark()));
        assert_ne!(light, dark);
        assert_eq!(light.slots["N7"], hex(Palette::light().ground));
        assert_eq!(light.slots["B1"], hex(Palette::light().link));
        assert_eq!(light.slots.len(), 18);
        assert!(light.slots.values().all(|color| color.len() == 7 && color.starts_with('#')));
        let paper = Palette {
            ground: hsla(0., 0., 1., 1.),
            ..Palette::light()
        };
        assert_eq!(theme(&paper), Theme::print(), "exports print in the light theme's colours on white");
        assert_eq!(hex(mix(hsla(0., 0., 0., 1.), hsla(0., 0., 1., 1.), 0.5)), "#808080");
    }
}

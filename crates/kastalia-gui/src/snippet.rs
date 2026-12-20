/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Images for the Typst function calls in rendered blocks that are not drawn as text, such as
// `#box(stroke: red)[x]`, and for formulas that use Typst code. `kastalia-math` typesets each in a
// sandboxed worker process; this asks for them off the UI thread, turns the answer into an image
// at the window's scale and keeps it. Rendering a block only looks snippets up and notes the ones
// it is missing, and `start` asks the workers for those once the frame is built, so typing and
// scrolling never wait for Typst. A snippet not ready yet shows its source.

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
use crate::math::Shown;
use crate::theme::TEXT_SIZE;
use kastalia_math::snippet::{Job, Request};
use kastalia_typst::Project;

/* === Constants === */

/// Snippets typeset at once; more wait for the next frame, so a page of them cannot start a crowd
/// of workers.
const IN_FLIGHT: usize = 4;

/// Snippet images kept before the cache starts over.
const IMAGE_LIMIT: usize = 512;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The snippets of the open window, at its scale and text zoom.
pub struct Snippets {
    service: Arc<kastalia_math::snippet::Snippets>,

    /// The Typst files every snippet is typeset with.
    project: RefCell<Arc<Project>>,
    scale: Cell<f32>,
    zoom: Cell<f32>,

    /// Bumped whenever the scale or zoom changes, so answers to older requests are dropped.
    generation: Cell<u64>,
    states: RefCell<HashMap<Key, State>>,
    wanted: RefCell<Vec<Request>>,
    in_flight: Cell<usize>,
    retired: RefCell<Vec<Arc<RenderImage>>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    source: String,
    ink: [u8; 4],
    size: u32,
}

/* === Enums === */

/// Where one snippet stands.
#[derive(Clone, Debug)]
pub enum State {
    /// Waiting for a worker, or for room to start one.
    Pending,
    Ready(Shown),

    /// Typst's message for a snippet that does not typeset.
    Failed(String),
}

/* === Traits === */

/* === Implementations === */

impl Snippets {
    /// Typesets through workers started from `program`.
    pub fn new(program: PathBuf) -> Self {
        Self::with_service(kastalia_math::snippet::Snippets::new(program))
    }

    pub fn with_service(service: kastalia_math::snippet::Snippets) -> Self {
        Self {
            service: Arc::new(service),
            project: RefCell::default(),
            scale: Cell::new(1.),
            zoom: Cell::new(1.),
            generation: Cell::new(0),
            states: RefCell::default(),
            wanted: RefCell::default(),
            in_flight: Cell::new(0),
            retired: RefCell::default(),
        }
    }

    /// Follows the window's scale and the text zoom; a change typesets every snippet again.
    pub fn set_view(&self, scale: f32, zoom: f32) {
        if scale != self.scale.get() || zoom != self.zoom.get() {
            self.scale.set(scale);
            self.zoom.set(zoom);
            self.retire();
        }
    }

    /// Typesets with the Typst files of `project` from now on, every snippet on screen again.
    pub fn set_project(&self, project: Arc<Project>) {
        if project.fingerprint() != self.project.borrow().fingerprint() {
            self.project.replace(project);
            self.retire();
        }
    }

    /// The workers and cache behind these snippets, for typesetting outside the window, such as exports.
    pub fn service(&self) -> Arc<kastalia_math::snippet::Snippets> {
        self.service.clone()
    }

    /// The state of the snippet `source` set in `ink` at `scale` times the text size. One not asked
    /// for yet is noted for [`Self::start`] and is pending meanwhile.
    pub fn state(&self, source: &str, ink: Hsla, scale: f32) -> State {
        let size = TEXT_SIZE * self.zoom.get() * scale;
        let key = Key {
            source: source.to_owned(),
            ink: bytes(ink),
            size: size.to_bits(),
        };
        if let Some(state) = self.states.borrow().get(&key) {
            return state.clone();
        }
        let request = Request {
            source: key.source.clone(),
            size,
            scale: self.scale.get(),
            ink: key.ink,
        };
        // An Answer the Service Already Holds Needs No Worker.
        if let Some(answer) = self.service.cached(job(&request, &self.project.borrow())) {
            let state = state_of(&answer);
            self.states.borrow_mut().insert(key, state.clone());
            return state;
        }
        let mut wanted = self.wanted.borrow_mut();
        if !wanted.contains(&request) {
            wanted.push(request);
        }
        State::Pending
    }

    /// Asks workers for the snippets the last frame was missing, a few at a time.
    pub fn start(&self, cx: &mut Context<Outliner>) {
        let mut wanted = self.wanted.borrow_mut();
        while self.in_flight.get() < IN_FLIGHT && !wanted.is_empty() {
            let request = wanted.remove(0);
            let key = Key {
                source: request.source.clone(),
                ink: request.ink,
                size: request.size.to_bits(),
            };
            if self.states.borrow().contains_key(&key) {
                continue;
            }
            if self.states.borrow().len() >= IMAGE_LIMIT {
                self.retire();
            }
            self.states.borrow_mut().insert(key.clone(), State::Pending);
            self.in_flight.set(self.in_flight.get() + 1);
            let (service, generation, project) = (self.service.clone(), self.generation.get(), self.project.borrow().clone());
            let typesetting = cx.background_spawn(async move { state_of(&service.get(job(&request, &project))) });
            cx.spawn(async move |this, cx| {
                let state = typesetting.await;
                this.update(cx, |this, cx| {
                    let snippets = &this.snippets;
                    snippets.in_flight.set(snippets.in_flight.get().saturating_sub(1));
                    if snippets.generation.get() == generation {
                        snippets.states.borrow_mut().insert(key, state);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        // Requests Left Over Are Noted Again by the Frame an Answer's Notify Brings.
        wanted.clear();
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

/// `request` with the project's files, or on its own when the project has none.
pub fn job<'a>(request: &'a Request, project: &'a Project) -> Job<'a> {
    if project.files().is_empty() { Job::from(request) } else { request.with_project(project) }
}

/* === Private Functions === */

fn state_of(answer: &kastalia_math::Result<kastalia_math::snippet::Snippet>) -> State {
    match answer {
        Ok(snippet) => {
            let mut pixels = Vec::with_capacity(snippet.rgba.len());
            // GPUI Draws Straight BGRA.
            for [red, green, blue, alpha] in snippet.rgba.as_chunks::<4>().0 {
                pixels.extend_from_slice(&[*blue, *green, *red, *alpha]);
            }
            match RgbaImage::from_raw(snippet.pixel_width, snippet.pixel_height, pixels) {
                Some(buffer) => State::Ready(Shown {
                    image: Arc::new(RenderImage::new([Frame::new(buffer)])),
                    width: snippet.width,
                    height: snippet.height,
                    baseline: snippet.baseline,
                    display: false,
                }),
                None => State::Failed("the image Typst drew is the wrong size".into()),
            }
        }
        Err(error) => State::Failed(error.to_string()),
    }
}

fn bytes(color: Hsla) -> [u8; 4] {
    let rgba = Rgba::from(color);
    [rgba.r, rgba.g, rgba.b, rgba.a].map(|channel| (channel.clamp(0., 1.) * 255.).round() as u8)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn missing_snippets_are_noted_once_and_kept_answers_need_no_worker() {
        let snippets = Snippets::with_service(kastalia_math::snippet::Snippets::with_worker(vec![PathBuf::from("/no/such/worker")]));
        let ink = hsla(0., 0., 0.1, 1.);
        assert!(matches!(snippets.state("#box[x]", ink, 1.), State::Pending));
        assert!(matches!(snippets.state("#box[x]", ink, 1.), State::Pending));
        assert_eq!(snippets.wanted.borrow().len(), 1);
        let request = snippets.wanted.borrow()[0].clone();
        snippets.service.get(&request);
        assert!(matches!(snippets.state("#box[x]", ink, 1.), State::Failed(message) if message.contains("cannot start Typst")));
    }
}

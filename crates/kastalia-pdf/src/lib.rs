/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! A synchronous handle to a PDF. All interpreter state stays on its document thread.

/* === Modules === */

mod collect;
mod info;
mod text;

#[cfg(test)]
mod tests;

/* === Re-Exports === */

pub use info::{Info, OutlineItem, PageSize};
pub use text::{Glyph, Match, PageText, Point, Quad};

/* === Imports === */

use std::collections::VecDeque;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;

use hayro::vello_cpu::{
    Pixmap, RasterizerSettings, RenderContext, Resources, TargetInit, color::palette::css::WHITE, peniko::ImageAlphaType,
};
use hayro::{RenderCache, render_into};
use hayro_interpret::{InterpreterCache, util::TransformExt};
use hayro_syntax::{LoadPdfError, Pdf, page::Page};
use kurbo::Affine;

/* === Types === */

/// An open PDF served by its own worker thread. Dropping the last handle closes the queue.
#[derive(Clone)]
pub struct Document {
    info: Arc<Info>,
    jobs: mpsc::Sender<Job>,
}

/// A pixel window on the displayed page, relative to its top left.
#[derive(Clone, Copy, Debug)]
pub struct Window {
    /// Left edge in pixels.
    pub x: u32,
    /// Top edge in pixels.
    pub y: u32,
    /// Requested width in pixels.
    pub width: u32,
    /// Requested height in pixels.
    pub height: u32,
}

/// Straight BGRA pixels on white, in row-major order.
#[derive(Debug)]
pub struct Raster {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Four bytes per pixel, with no row padding.
    pub pixels: Vec<u8>,
}

/// A document or worker failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Invalid PDF or render dimensions.
    Invalid,
    /// The PDF could not be decrypted.
    Encrypted,
    /// No such zero-based page.
    Page(usize),
    /// A newer render superseded this request.
    Cancelled,
    /// The worker could not start or stopped responding.
    Closed,
    /// The interpreter panicked during a job.
    Panicked,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid PDF or render dimensions",
            Self::Encrypted => "encrypted PDF",
            Self::Page(page) => return write!(f, "no PDF page at index {page}"),
            Self::Cancelled => "PDF render cancelled",
            Self::Closed => "PDF worker closed",
            Self::Panicked => "PDF worker job panicked",
        })
    }
}

impl std::error::Error for Error {}

type Job = Box<dyn FnOnce(&mut Worker<'_>) + Send>;

struct Worker<'a> {
    pdf: &'a Pdf,
    render: RenderCache<'a>,
    interpreter: InterpreterCache<'a>,
    texts: VecDeque<(usize, Arc<PageText>)>,
}

/* === Document === */

impl Document {
    /// Parses the bytes on a new thread and waits for the page list.
    pub fn open(bytes: Vec<u8>) -> Result<Document, Error> {
        let (jobs, queue) = mpsc::channel::<Job>();
        let (ready, result) = mpsc::channel();
        thread::Builder::new()
            .name("pdf".into())
            .spawn(move || {
                let opened = catch_unwind(|| {
                    let pdf = Pdf::new(bytes).map_err(|error| match error {
                        LoadPdfError::Decryption(_) => Error::Encrypted,
                        LoadPdfError::Invalid => Error::Invalid,
                    })?;
                    let info = info::read(&pdf).ok_or(Error::Invalid)?;
                    Ok((pdf, Arc::new(info)))
                })
                .unwrap_or(Err(Error::Invalid));
                match opened {
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                    Ok((pdf, info)) => {
                        let mut worker = Worker::new(&pdf);
                        if ready.send(Ok(info)).is_ok() {
                            for job in queue {
                                job(&mut worker);
                            }
                        }
                    }
                }
            })
            .map_err(|_| Error::Closed)?;
        Ok(Self {
            info: result.recv().map_err(|_| Error::Closed)??,
            jobs,
        })
    }

    /// Page geometry, labels and navigation available without querying the worker.
    pub fn info(&self) -> &Info {
        &self.info
    }

    /// Draws a window of a zero-based page at the given pixels per point, blocking until done.
    /// A generation mismatch at dequeue cancels the request before any drawing.
    pub fn render(&self, page: usize, scale: f32, window: Window, cancel: &Arc<AtomicU64>, generation: u64) -> Result<Raster, Error> {
        let cancel = cancel.clone();
        self.call(move |worker| {
            if cancel.load(Ordering::Acquire) != generation {
                return Err(Error::Cancelled);
            }
            worker.render(page, scale, window)
        })
    }

    /// Positioned text of a zero-based page, shared with the worker's cache.
    pub fn text(&self, page: usize) -> Result<Arc<PageText>, Error> {
        self.call(move |worker| worker.text(page))
    }

    /// Finds up to `limit` matches in reading order, ignoring case, accents and soft hyphens.
    /// Runs of whitespace, including line breaks, match a single space.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Match>, Error> {
        let query = text::normalize(query);
        let mut matches = Vec::new();
        if !query.is_empty() {
            for page in 0..self.info.pages.len() {
                if matches.len() == limit {
                    break;
                }
                self.text(page)?.find(page, &query, limit, &mut matches);
            }
        }
        Ok(matches)
    }

    fn call<T: Send + 'static>(&self, job: impl FnOnce(&mut Worker<'_>) -> Result<T, Error> + Send + 'static) -> Result<T, Error> {
        let (reply, result) = mpsc::channel();
        self.jobs
            .send(Box::new(move |worker| {
                let answer = catch_unwind(AssertUnwindSafe(|| job(worker))).unwrap_or_else(|_| {
                    // A half-updated interpreter cache must not affect later requests.
                    *worker = Worker::new(worker.pdf);
                    Err(Error::Panicked)
                });
                let _ = reply.send(answer);
            }))
            .map_err(|_| Error::Closed)?;
        result.recv().map_err(|_| Error::Closed)?
    }
}

/* === Worker === */

impl<'a> Worker<'a> {
    fn new(pdf: &'a Pdf) -> Self {
        Self {
            pdf,
            render: RenderCache::new(),
            interpreter: InterpreterCache::new(),
            texts: VecDeque::new(),
        }
    }

    fn page(&self, page: usize) -> Result<&'a Page<'a>, Error> {
        self.pdf.pages().get(page).ok_or(Error::Page(page))
    }

    fn text(&mut self, page: usize) -> Result<Arc<PageText>, Error> {
        let text = if let Some(index) = self.texts.iter().position(|(i, _)| *i == page) {
            self.texts.remove(index).unwrap().1
        } else {
            Arc::new(collect::read(self.page(page)?, &self.interpreter))
        };
        self.texts.push_front((page, text.clone()));
        self.texts.truncate(64);
        Ok(text)
    }

    fn render(&self, index: usize, scale: f32, window: Window) -> Result<Raster, Error> {
        let page = self.page(index)?;
        let Window { x, y, width, height } = window;
        if !scale.is_finite() || scale <= 0.0 {
            return Err(Error::Invalid);
        }
        if width == 0 || height == 0 {
            return Ok(Raster { width, height, pixels: vec![] });
        }
        let mut ctx = RenderContext::new(width.try_into().map_err(|_| Error::Invalid)?, height.try_into().map_err(|_| Error::Invalid)?);
        let transform =
            Affine::translate((-(x as f64), -(y as f64))) * Affine::scale(scale.into()) * page.initial_transform(true).to_kurbo();
        render_into(page, &self.render, &Default::default(), &Default::default(), &mut ctx, transform);
        ctx.flush();
        let mut pixmap = Pixmap::new(ctx.width(), ctx.height());
        ctx.render_with(
            &mut pixmap,
            &mut Resources::default(),
            RasterizerSettings {
                target_init: TargetInit::Clear(WHITE),
                ..Default::default()
            },
        );
        let mut pixels = pixmap.take_rgba8(ImageAlphaType::Alpha);
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok(Raster { width, height, pixels })
    }
}

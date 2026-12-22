/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Offline reader for reflowable EPUBs. Layout belongs to the caller.

/* === Modules === */

mod archive;
mod chapter;
mod error;
mod model;
mod package;

/* === Re-Exports === */

pub use error::Error;
pub use model::{Block, BlockKind, Chapter, ChapterInfo, Info, Match, NavItem, Resource, Run, Style};

/* === Imports === */

use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::{Arc, Mutex};

use flate2 as _;
use unicode_normalization::UnicodeNormalization;

use archive::{Archive, Budget, RESOURCE_LIMIT, XML_LIMIT, target};
use error::invalid;
use package::Package;

/* === Constants === */

const CACHE_SIZE: usize = 8;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A thread-safe book. Clones share archive bytes, metadata and a bounded chapter cache.
#[derive(Clone)]
pub struct Book(Arc<Inner>);

struct Inner {
    archive: Archive,
    package: Package,
    cache: Mutex<VecDeque<(String, Arc<Chapter>)>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl std::fmt::Debug for Book {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Book").field("info", self.info()).finish_non_exhaustive()
    }
}

impl Book {
    /// Reads the package and contents. Only navigation links with fragments need chapter text at open time.
    pub fn open(bytes: Vec<u8>) -> Result<Self, Error> {
        let archive = Archive::open(bytes)?;
        let mut budget = Budget::new();
        let package = Package::read(&archive, &mut budget)?;
        let mut book = Inner {
            archive,
            package,
            cache: Mutex::default(),
        };
        let contents = book.package.navigation(&book.archive, &mut budget, |index| book.chapter(index))?;
        let info = &mut book.package.info;
        package::titles(&contents, &mut info.chapters);
        info.contents = contents;
        Ok(Self(Arc::new(book)))
    }

    /// Metadata, reading order and navigation.
    pub fn info(&self) -> &Info {
        &self.0.package.info
    }

    /// Converts a zero-based spine item on demand. Unreadable XHTML becomes a placeholder paragraph.
    pub fn chapter(&self, index: usize) -> Result<Arc<Chapter>, Error> {
        self.0.chapter(index)
    }

    /// Reads a chapter-relative archive resource up to 32 MiB. External or missing targets return None.
    pub fn resource(&self, chapter: usize, href: &str) -> Option<Resource> {
        let base = &self.info().chapters.get(chapter)?.href;
        let (path, _) = target(base, href)?;
        let bytes = self.0.archive.read(&path, RESOURCE_LIMIT).ok()?;
        let media_type = self.0.package.media.get(&path).map_or("application/octet-stream", String::as_str).to_owned();
        Some(Resource { bytes, media_type })
    }

    /// Up to `limit` non-overlapping, case-insensitive matches in spine order.
    /// Stops after 512 MiB of source documents, counting repeated spine items.
    pub fn search(&self, query: &str, limit: usize) -> Vec<Match> {
        let mut hits: Vec<Match> = Vec::new();
        if query.is_empty() || limit == 0 {
            return hits;
        }
        let needle: String = query.nfc().flat_map(fold).collect();
        let mut budget = Budget::new();
        // Reuse each path's slice of the output even if the chapter has since left the cache.
        let mut searched: HashMap<&str, Range<usize>> = HashMap::new();
        for (chapter, info) in self.info().chapters.iter().enumerate() {
            if budget.charge(&self.0.archive, &info.href).is_err() {
                break;
            }
            let remaining = limit - hits.len();
            if let Some(indices) = searched.get(info.href.as_str()) {
                for i in indices.clone().take(remaining) {
                    hits.push(Match { chapter, range: hits[i].range.clone() });
                }
            } else {
                let first = hits.len();
                if let Ok(item) = self.chapter(chapter) {
                    hits.extend(ranges(&item.text, &needle).take(remaining).map(|range| Match { chapter, range }));
                }
                searched.insert(&info.href, first..hits.len());
            }
            if hits.len() == limit {
                break;
            }
        }
        hits
    }

    /// Resolves a raw link to a spine index and Unicode scalar offset, or None for an unknown target.
    pub fn resolve(&self, from: usize, href: &str) -> Option<(usize, usize)> {
        let base = &self.info().chapters.get(from)?.href;
        let (path, fragment) = target(base, href)?;
        let index = if path == *base { from } else { *self.0.package.spine.get(&path)? };
        if fragment.is_empty() {
            return Some((index, 0));
        }
        self.chapter(index).ok()?.anchors.get(&fragment).map(|&offset| (index, offset))
    }
}

impl Inner {
    fn chapter(&self, index: usize) -> Result<Arc<Chapter>, Error> {
        let item = self.package.info.chapters.get(index).ok_or_else(|| invalid("unknown chapter index"))?;
        let cache = || self.cache.lock().unwrap_or_else(|poison| poison.into_inner());
        if let Some((_, hit)) = cache().iter().find(|(path, _)| *path == item.href) {
            return Ok(hit.clone());
        }
        let bytes = self.archive.read(&item.href, XML_LIMIT)?;
        let chapter = Arc::new(chapter::convert(&bytes)?);
        let mut cache = cache();
        if let Some((_, hit)) = cache.iter().find(|(path, _)| *path == item.href) {
            return Ok(hit.clone());
        }
        if cache.len() == CACHE_SIZE {
            cache.pop_front();
        }
        cache.push_back((item.href.clone(), chapter.clone()));
        Ok(chapter)
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn fold(c: char) -> impl Iterator<Item = char> {
    c.to_lowercase().flat_map(char::to_uppercase)
}

/// Rejected candidates may overlap. Keep independent cursors for their starts and ends.
fn ranges(text: &str, needle: &str) -> impl Iterator<Item = Range<usize>> {
    let folded: String = text.chars().flat_map(fold).collect();
    let mut starts = boundaries(text);
    let mut ends = boundaries(text);
    let mut from = 0;
    std::iter::from_fn(move || {
        loop {
            let at = from + folded[from..].find(needle)?;
            let (start_byte, start) = starts(at);
            let (end_byte, end) = ends(at + needle.len());
            if start_byte == at && end_byte == at + needle.len() {
                from = end_byte;
                return Some(start..end);
            }
            from = starts(at + 1).0;
        }
    })
}

/// For increasing folded byte offsets, return the next whole source boundary and its scalar index.
fn boundaries(text: &str) -> impl FnMut(usize) -> (usize, usize) {
    let mut source = text.chars();
    let (mut byte, mut scalar) = (0, 0);
    move |target| {
        while byte < target {
            let c = source.next().expect("target is within the folded text");
            byte += fold(c).map(char::len_utf8).sum::<usize>();
            scalar += 1;
        }
        (byte, scalar)
    }
}

/* === Tests === */

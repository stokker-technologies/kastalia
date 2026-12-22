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

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use flate2 as _;
use unicode_normalization::UnicodeNormalization;

use archive::{Archive, RESOURCE_LIMIT, XML_LIMIT, target};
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
    cache: Mutex<VecDeque<(usize, Arc<Chapter>)>>,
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
        let package = Package::read(&archive)?;
        let mut book = Inner {
            archive,
            package,
            cache: Mutex::default(),
        };
        let contents = book.package.navigation(&book.archive, |base, href| book.resolve(base, href, None))?;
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
    pub fn search(&self, query: &str, limit: usize) -> Vec<Match> {
        let mut hits = Vec::new();
        if query.is_empty() || limit == 0 {
            return hits;
        }
        let needle: String = query.nfc().flat_map(fold).collect();
        for chapter in 0..self.info().chapters.len() {
            let Ok(item) = self.chapter(chapter) else { continue };
            let folded: String = item.text.chars().flat_map(fold).collect();
            // Walk the source once, tracking byte positions in the folded text.
            // Only whole source characters may match, even for expansions like ß -> SS.
            let mut source = item.text.chars();
            let (mut byte, mut scalar) = (0, 0);
            let mut position = |target| {
                while byte < target {
                    byte += fold(source.next()?).map(char::len_utf8).sum::<usize>();
                    scalar += 1;
                }
                (byte == target).then_some(scalar)
            };
            for (at, _) in folded.match_indices(&needle) {
                let Some(start) = position(at) else { continue };
                let Some(end) = position(at + needle.len()) else { continue };
                hits.push(Match { chapter, range: start..end });
                if hits.len() == limit {
                    return hits;
                }
            }
        }
        hits
    }

    /// Resolves a raw link to a spine index and Unicode scalar offset, or None for an unknown target.
    pub fn resolve(&self, from: usize, href: &str) -> Option<(usize, usize)> {
        let base = &self.info().chapters.get(from)?.href;
        self.0.resolve(base, href, Some(from)).ok()?
    }
}

impl Inner {
    fn resolve(&self, base: &str, href: &str, from: Option<usize>) -> Result<Option<(usize, usize)>, Error> {
        let Some((path, fragment)) = target(base, href) else { return Ok(None) };
        let Some(index) = from.filter(|_| path == base).or_else(|| self.package.spine.get(&path).copied()) else { return Ok(None) };
        if fragment.is_empty() {
            return Ok(Some((index, 0)));
        }
        Ok(self.chapter(index)?.anchors.get(&fragment).map(|&offset| (index, offset)))
    }

    fn chapter(&self, index: usize) -> Result<Arc<Chapter>, Error> {
        let item = self.package.info.chapters.get(index).ok_or_else(|| invalid("unknown chapter index"))?;
        let cache = || self.cache.lock().unwrap_or_else(|poison| poison.into_inner());
        if let Some((_, hit)) = cache().iter().find(|(id, _)| *id == index) {
            return Ok(hit.clone());
        }
        let bytes = self.archive.read(&item.href, XML_LIMIT)?;
        let chapter = Arc::new(chapter::convert(&bytes)?);
        let mut cache = cache();
        if let Some((_, hit)) = cache.iter().find(|(id, _)| *id == index) {
            return Ok(hit.clone());
        }
        if cache.len() == CACHE_SIZE {
            cache.pop_front();
        }
        cache.push_back((index, chapter.clone()));
        Ok(chapter)
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn fold(c: char) -> impl Iterator<Item = char> {
    c.to_lowercase().flat_map(char::to_uppercase)
}

/* === Tests === */

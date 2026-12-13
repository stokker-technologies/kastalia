/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Exports a page to PDF or PDF/A-2b through Typst. The page is written as a Typst document (see
// `document`), compiled in a world that holds only that document, the bundled fonts and the page's
// attached images, and written out by `typst-pdf`. Nothing is read from the system or the network,
// so an export looks the same on every platform and works offline.
//
// A formula or image that does not compile is swapped for its fallback and the document compiled
// again, so one broken formula never blocks the export.

/* === Modules === */

pub mod document;
pub mod error;

/* === Re-Exports === */

pub use document::Document;
pub use error::{Error, Result};

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;

// Third Party Imports
use kastalia_blobs::BlobStore;
use kastalia_domain::{Graph, NodeId};
use typst::diag::{FileError, FileResult, SourceDiagnostic};
use typst::foundations::{Bytes, Datetime, Duration, Smart};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World, WorldExt};
use typst_layout::PagedDocument;
use typst_pdf::{PdfOptions, PdfStandard, PdfStandards, Timestamp};

// Local Imports

/* === Constants === */

/// The fonts a page is set in: Roboto with its italic, Roboto Slab and Roboto Mono, as in the app,
/// and New Computer Modern Math for formulas. Typst does not slant upright fonts, so emphasis needs
/// the italic.
const FONTS: [&[u8]; 5] = [
    include_bytes!("../../../assets/fonts/roboto.ttf"),
    include_bytes!("../../../assets/fonts/roboto-italic.ttf"),
    include_bytes!("../../../assets/fonts/roboto-slab.ttf"),
    include_bytes!("../../../assets/fonts/roboto-mono.ttf"),
    include_bytes!("../../../assets/fonts/newcm-math.otf"),
];

/// Compiles before the export gives up on swapping in fallbacks.
const ATTEMPTS: usize = 4;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The fonts and standard library every export compiles with. Build one and keep it: loading the
/// fonts is the slow part.
pub struct Exporter {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
}

/// The world one export compiles in: its document and its images, nothing else.
struct Sheet<'a> {
    exporter: &'a Exporter,
    source: Source,
    files: &'a HashMap<FileId, Bytes>,
}

/* === Enums === */

/// The kind of PDF to write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Standard {
    /// A plain PDF.
    #[default]
    Pdf,

    /// PDF/A-2b, for archiving: fonts embedded, colours device-independent, XMP metadata.
    PdfA,
}

/* === Traits === */

/* === Implementations === */

impl Exporter {
    pub fn new() -> Self {
        let fonts: Vec<Font> = FONTS.iter().flat_map(|data| Font::iter(Bytes::new(*data))).collect();
        Self {
            library: LazyHash::new(Library::builder().build()),
            book: LazyHash::new(FontBook::from_fonts(&fonts)),
            fonts,
        }
    }

    /// The PDF of `page`, with its attached images read from `blobs`.
    pub fn export(&self, graph: &Graph, page: NodeId, blobs: &dyn BlobStore, standard: Standard) -> Result<Vec<u8>> {
        let document = document::write(graph, page).ok_or(Error::NoPage)?;
        let files = document.images.iter().filter_map(|hash| Some((image_id(hash), Bytes::new(blobs.get(hash).ok()?)))).collect();
        self.pdf(&document, &files, standard)
    }

    /// Compiles `document`, swapping in fallbacks for the parts that fail, and writes the PDF.
    fn pdf(&self, document: &Document, files: &HashMap<FileId, Bytes>, standard: Standard) -> Result<Vec<u8>> {
        let mut current = document.clone();
        for _ in 0..ATTEMPTS {
            let sheet = Sheet {
                exporter: self,
                source: Source::new(main_id(), current.source.clone()),
                files,
            };
            let errors = match typst::compile::<PagedDocument>(&sheet).output {
                Ok(compiled) => return typst_pdf::pdf(&compiled, &options(standard)?).map_err(|errors| Error::Pdf(messages(&errors))),
                Err(errors) => errors,
            };
            let ranges: Vec<_> = errors.iter().filter_map(|error| sheet.range(error.span)).collect();
            let failed: Vec<usize> = current
                .fallbacks
                .iter()
                .enumerate()
                .filter(|(_, fallback)| ranges.iter().any(|range| range.start < fallback.range.end && fallback.range.start < range.end))
                .map(|(index, _)| index)
                .collect();
            if failed.is_empty() {
                return Err(Error::Typst(messages(&errors)));
            }
            current = current.with_fallbacks(&failed);
        }
        Err(Error::Typst("too many parts of the page failed to typeset".into()))
    }
}

impl Default for Exporter {
    fn default() -> Self {
        Self::new()
    }
}

impl World for Sheet<'_> {
    fn library(&self) -> &LazyHash<Library> {
        &self.exporter.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        &self.exporter.book
    }

    fn main(&self) -> FileId {
        self.source.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.source.id() {
            return Ok(self.source.clone());
        }
        Err(FileError::AccessDenied)
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        self.files.get(&id).cloned().ok_or(FileError::AccessDenied)
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.exporter.fonts.get(index).cloned()
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        None
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn main_id() -> FileId {
    path_id("/main.typ")
}

fn image_id(hash: &str) -> FileId {
    path_id(&format!("/files/{hash}"))
}

fn path_id(path: &str) -> FileId {
    // The Paths Are Fixed and Valid, So Parsing Them Cannot Fail.
    let path = VirtualPath::new(path).unwrap_or_else(|_| unreachable!("fixed virtual paths are valid"));
    RootedPath::new(VirtualRoot::Project, path).intern()
}

fn options(standard: Standard) -> Result<PdfOptions> {
    let standards = match standard {
        Standard::Pdf => PdfStandards::default(),
        Standard::PdfA => PdfStandards::new(&[PdfStandard::A_2b]).map_err(|error| Error::Pdf(error.message().to_string()))?,
    };
    let now = time::OffsetDateTime::now_utc();
    let timestamp =
        Datetime::from_ymd_hms(now.year(), now.month().into(), now.day(), now.hour(), now.minute(), now.second()).map(Timestamp::new_utc);
    Ok(PdfOptions {
        ident: Smart::Auto,
        creator: Smart::Custom(Some("Kastalia".into())),
        timestamp,
        standards,
        ..PdfOptions::default()
    })
}

fn messages(errors: &[SourceDiagnostic]) -> String {
    errors.iter().map(|error| error.message.to_string()).collect::<Vec<_>>().join("; ")
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_blobs::Memory;
    use kastalia_domain::{File, Node, Property, PropertyKind};

    /// A page with every kind of block content, including a broken formula and a missing image.
    fn graph(blobs: &Memory) -> (Graph, NodeId) {
        let mut graph = Graph::default();
        let page = NodeId::generate();
        let mut node = Node::page("Typst \"Export\" #1", None);
        node.properties.insert(
            "status".into(),
            Property {
                kind: PropertyKind::Text,
                value: "draft".into(),
            },
        );
        let contents = [
            "Read *ownership* and _borrowing_ in [[The Rust Book]] with `cargo test` and #rust.",
            "Pythagoras: $a^2 + b^2 = c^2$, and display math $ sum_(i=1)^n i = (n(n+1))/2 $ ends here.",
            "Broken $frac(1$ and unknown $foo(x)$ and code $#panic()$ fall back to source.",
            "Typst syntax stays literal: = heading, - item, <label> @ref // comment ~ \\ \"quote\".",
            "",
            "Lines\nbreak here.",
            DRAWING,
        ];
        for content in contents {
            let id = NodeId::generate();
            graph.nodes.insert(id, Node::block(page, content));
            node.children.push(id);
        }
        let parent = node.children[0];
        let child = NodeId::generate();
        let mut nested = Node::block(parent, "Nested *child* with files");
        let png = blobs.put(PNG).unwrap();
        for (hash, name, mime, size) in [
            (png.as_str(), "dot.png", "image/png", PNG.len() as u64),
            ("0".repeat(64).as_str(), "gone.png", "image/png", 10),
            ("1".repeat(64).as_str(), "notes.txt", "text/plain", 2048),
        ] {
            nested.put_file(File {
                id: kastalia_domain::FileId::generate(),
                hash: hash.to_owned(),
                name: name.into(),
                mime: mime.into(),
                size,
            });
        }
        graph.nodes.insert(child, nested);
        graph.nodes.get_mut(&parent).unwrap().children.push(child);
        graph.nodes.insert(page, node);
        (graph, page)
    }

    /// A drawing of a pen stroke and a highlighter stroke.
    const DRAWING: &str = "```drawing\nsize 400 120\npen blue 3 10,10,0.5 200,100,0.7 390,20,0.4\nhighlighter amber 14 20,60 380,60\n```";

    #[::core::prelude::v1::test]
    fn drawings_export_as_vector_images_over_their_pictures_without_falling_back() {
        let blobs = Memory::default();
        let png = blobs.put(PNG).unwrap();
        let mut graph = Graph::default();
        let page = NodeId::generate();
        let mut node = Node::page("Sketches", None);
        let block = NodeId::generate();
        let content = DRAWING.replace("size 400 120\n", &format!("size 400 120\nimage blob:{png} 20 10 80 40\n"));
        graph.nodes.insert(block, Node::block(page, &content));
        node.children.push(block);
        graph.nodes.insert(page, node);
        let mut document = document::write(&graph, page).unwrap();
        assert!(document.source.contains("let s = calc.min(1, size.width / 300.0pt)"));
        assert!(document.source.contains(&format!("place(dx: 15.0pt * s, dy: 7.5pt * s, image(\"/files/{png}\"")));
        assert!(document.source.contains("format: \"svg\", width: 100%"));
        assert_eq!(document.images, vec![png.clone()]);
        // Without Fallbacks, a Drawing That Failed to Typeset Would Fail the Export.
        document.fallbacks.clear();
        let files = HashMap::from([(image_id(&png), Bytes::new(PNG.to_vec()))]);
        let pdf = Exporter::new().pdf(&document, &files, Standard::Pdf).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
    }

    /// A 1×1 PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00,
        0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63,
        0x60, 0x60, 0x60, 0xF8, 0x0F, 0x00, 0x01, 0x04, 0x01, 0x00, 0x5F, 0xE5, 0xC3, 0x4B, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
        0xAE, 0x42, 0x60, 0x82,
    ];

    #[::core::prelude::v1::test]
    fn pages_export_to_pdf() {
        let blobs = Memory::default();
        let (graph, page) = graph(&blobs);
        let pdf = Exporter::new().export(&graph, page, &blobs, Standard::Pdf).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(!contains(&pdf, b"pdfaid:part"));
    }

    #[::core::prelude::v1::test]
    fn pdf_a_exports_declare_part_two_level_b() {
        let blobs = Memory::default();
        let (graph, page) = graph(&blobs);
        let pdf = Exporter::new().export(&graph, page, &blobs, Standard::PdfA).unwrap();
        assert!(contains(&pdf, b"<pdfaid:part>2</pdfaid:part>"));
        assert!(contains(&pdf, b"<pdfaid:conformance>B</pdfaid:conformance>"));
        assert!(contains(&pdf, b"/OutputIntents"));
    }

    #[::core::prelude::v1::test]
    fn a_missing_page_is_an_error() {
        let blobs = Memory::default();
        let result = Exporter::new().export(&Graph::default(), NodeId::generate(), &blobs, Standard::Pdf);
        assert!(matches!(result, Err(Error::NoPage)));
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|window| window == needle)
    }
}

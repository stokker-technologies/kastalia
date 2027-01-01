/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Exports a page to PDF or PDF/A-2b through Typst. The page is written as a Typst document (see
// `document`), compiled by a worker with the built-in helpers, the supplied project,
// the bundled fonts and the page's attached images, and written out by
// `typst-pdf`. Nothing is read from the system or the network, so an export looks the same on every
// platform and works offline.
//
// A formula or image that does not compile is swapped for its fallback and the document compiled
// again, so one broken formula never blocks the export.

/* === Modules === */

pub mod document;
pub mod error;
pub mod markdown;
pub mod template;
pub mod website;
pub mod worker;

/* === Re-Exports === */

pub use document::{Diagram, Diagrams, Document, Snippets};
pub use error::{Error, Result};
pub use template::Template;

/* === Imports === */

// Standard Library Imports
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

// Third Party Imports
use kastalia_bibliography::Bibliography;
use kastalia_blobs::BlobStore;
use kastalia_domain::reading::Answers;
use kastalia_domain::{Graph, NodeId};
use kastalia_typst::{BIBLIOGRAPHY, HELPERS, HELPERS_PATH};
use typst::diag::{FileError, FileResult, SourceDiagnostic};
use typst::foundations::{Bytes, Datetime, Duration, NativeElement, Smart};
use typst::introspection::Introspector;
use typst::model::CiteGroup;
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

/// The document of a figure: one page the size of the picture, with no margin.
const FIGURE: &str = "#set page(width: auto, height: auto, margin: 0pt)\n#image(\"/figure.svg\")\n";

/// Compiles before the export gives up on swapping in fallbacks; Typst reports some errors only once
/// earlier ones are gone, so a page with several kinds of failure takes a few rounds.
const ATTEMPTS: usize = 8;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Starts the application as a PDF worker for each export.
#[derive(Default)]
pub struct Exporter;

/// A successful export, including diagnostics for content printed literally.
#[derive(serde::Serialize, serde::Deserialize, Debug)]
pub struct Pdf {
    pub bytes: Vec<u8>,
    pub problems: Vec<String>,
}

struct Compiler {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
}

/// The virtual world for one PDF.
struct Sheet<'a> {
    exporter: &'a Compiler,
    source: Source,
    assets: &'a Assets,
}

/// What a PDF is made from, taken from the graph and its files: the document and its images.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct Prepared {
    document: Document,
    images: Vec<(String, Vec<u8>)>,
}

/// What an export reads besides its document: the helpers' and template's sources, the images and
/// template files, and, when the template brings fonts, the bundled fonts with them.
#[derive(Default)]
struct Assets {
    sources: HashMap<FileId, Source>,
    files: HashMap<FileId, Bytes>,
    fonts: Option<(LazyHash<FontBook>, Vec<Font>)>,
}

/* === Enums === */

/// The kind of PDF to write.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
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
        Self
    }

    /// Use the page's export-template value, or None for the project's default.
    pub fn export_project(
        &self, prepared: &Prepared, project: &kastalia_typst::Project, choice: Option<&str>, standard: Standard,
    ) -> Result<Vec<u8>> {
        let pdf = self.export_project_with_report(prepared, project, choice, standard)?;
        for problem in pdf.problems {
            tracing::warn!(%problem, "PDF export");
        }
        Ok(pdf.bytes)
    }

    /// Return recoverable problems for the export notification alongside the PDF.
    pub fn export_project_with_report(
        &self, prepared: &Prepared, project: &kastalia_typst::Project, choice: Option<&str>, standard: Standard,
    ) -> Result<Pdf> {
        worker::export(prepared, project.files(), template::resolve(project, choice)?, standard)
    }

    /// Compatibility for callers migrating the old template setting.
    pub fn export(&self, prepared: &Prepared, template: &Template, standard: Standard) -> Result<Vec<u8>> {
        worker::export(prepared, &template.files, template.files.contains_key(template::ENTRY).then_some(template::ENTRY), standard)
            .map(|pdf| pdf.bytes)
    }

    /// A standalone figure goes through the same worker.
    pub fn figure(&self, svg: &str, standard: Standard) -> Result<Vec<u8>> {
        worker::figure(svg, standard)
    }
}

impl Compiler {
    pub fn new() -> Self {
        let fonts: Vec<Font> = FONTS.iter().flat_map(|data| Font::iter(Bytes::new(*data))).collect();
        Self {
            library: LazyHash::new(Library::builder().build()),
            book: LazyHash::new(FontBook::from_fonts(&fonts)),
            fonts,
        }
    }

    /// The PDF of `prepared` in `template`. Fonts in the template (`.ttf`, `.otf`, `.ttc`) join the
    /// bundled ones for this export. Needs no graph, so it runs off the thread that holds one.
    pub fn export(&self, prepared: &Prepared, template: &Template, entry: Option<&str>, standard: Standard) -> Result<Pdf> {
        let mut assets = Assets::new(template)?;
        for (hash, bytes) in &prepared.images {
            assets.files.insert(image_id(hash), Bytes::new(bytes.clone()));
        }
        let added: Vec<Font> = template
            .files
            .iter()
            .filter(|(path, _)| [".ttf", ".otf", ".ttc"].iter().any(|extension| path.to_ascii_lowercase().ends_with(extension)))
            .flat_map(|(_, bytes)| Font::iter(Bytes::new(bytes.clone())))
            .collect();
        if !added.is_empty() {
            let fonts: Vec<Font> = self.fonts.iter().cloned().chain(added).collect();
            assets.fonts = Some((LazyHash::new(FontBook::from_fonts(&fonts)), fonts));
        }
        let mut problems = Vec::new();
        let compiled = self.compile(&prepared.document, &mut assets, template, entry, &mut problems)?;
        let bytes = typst_pdf::pdf(&compiled, &options(standard)?).map_err(|errors| Error::Pdf(messages(&errors)))?;
        Ok(Pdf { bytes, problems })
    }

    /// A PDF of one page holding `svg` at its own size and nothing else, for saving one diagram or
    /// drawing. Text in `svg` must already be outlines: the page brings no fonts for it.
    pub fn figure(&self, svg: &str, standard: Standard) -> Result<Vec<u8>> {
        let figure = path_id("/figure.svg");
        let mut assets = Assets::new(&Template::default())?;
        assets.files.insert(figure, Bytes::new(svg.as_bytes().to_vec()));
        let sheet = Sheet {
            exporter: self,
            source: Source::new(main_id(), FIGURE.to_owned()),
            assets: &assets,
        };
        match typst::compile::<PagedDocument>(&sheet).output {
            Ok(compiled) => typst_pdf::pdf(&compiled, &options(standard)?).map_err(|errors| Error::Pdf(messages(&errors))),
            Err(errors) => Err(Error::Typst(sheet.messages(&errors))),
        }
    }

    /// Let Typst group citations and decide which works were actually cited, even
    /// for calls inside a quote, template or imported module.
    fn compile(
        &self, document: &Document, assets: &mut Assets, template: &Template, entry: Option<&str>, problems: &mut Vec<String>,
    ) -> Result<PagedDocument> {
        let mut current = document.clone();
        let sources = assets.bibliography(problems);
        current.resolve_labels(&sources, problems);
        let mut listing = sources.keys().next().is_some();
        if listing {
            current.scope_labels(&sources);
        }
        current.import_project(&template.files, entry);
        let mut isolated = false;
        for _ in 0..ATTEMPTS {
            let mut text = current.source.clone();
            if listing {
                text.push_str("\n\n#bibliography(\"/bibliography.yml\")\n");
            }
            let sheet = Sheet {
                exporter: self,
                source: Source::new(main_id(), text),
                assets,
            };
            let errors = match typst::compile::<PagedDocument>(&sheet).output {
                Ok(compiled) => {
                    if listing && compiled.introspector().query(&CiteGroup::ELEM.select()).is_empty() {
                        // Typst prints a heading even for an empty reference list.
                        listing = false;
                        continue;
                    }
                    return Ok(compiled);
                }
                Err(errors) => errors,
            };
            let main = sheet.source.id();
            let ranges: Vec<_> =
                errors.iter().filter(|error| error.span.id() == Some(main)).filter_map(|error| sheet.range(error.span)).collect();
            if listing && ranges.iter().any(|range| range.start >= current.source.len()) {
                if !isolated {
                    isolated = true;
                    let failed = self.failed_sources(&current, assets, &sources, problems);
                    if !failed.is_empty() {
                        current.literal_citations(&failed);
                        let yaml =
                            sources.subset(sources.keys().filter(|key| !failed.contains(key))).map_err(|e| Error::Typst(e.to_string()))?;
                        listing = yaml.is_some();
                        assets.files.insert(path_id(BIBLIOGRAPHY), Bytes::new(yaml.unwrap_or_else(|| "{}".into()).into_bytes()));
                        continue;
                    }
                }
                problems.push(format!("{BIBLIOGRAPHY}: {}", sheet.messages(&errors)));
                listing = false;
                continue;
            }
            let failed: Vec<usize> = current
                .fallbacks
                .iter()
                .enumerate()
                .filter(|(_, fallback)| ranges.iter().any(|range| range.start < fallback.range.end && fallback.range.start < range.end))
                .map(|(index, _)| index)
                .collect();
            if failed.is_empty() {
                return Err(Error::Typst(sheet.messages(&errors)));
            }
            problems.push(sheet.messages(&errors));
            current = current.with_fallbacks(&failed);
        }
        Err(Error::Typst("too many parts of the page failed to typeset".into()))
    }

    /// Typst reports a rendering error at the bibliography, without the entry key.
    /// Split only failing lists in half, keeping all keys available to the same
    /// document and template. Each round identifies failures by their call span.
    fn failed_sources<'a>(
        &self, document: &Document, assets: &Assets, sources: &'a Bibliography, problems: &mut Vec<String>,
    ) -> HashSet<&'a str> {
        let keys: Vec<_> = sources.keys().collect();
        let mut groups = vec![keys.as_slice()];
        loop {
            let mut text = document.source.clone();
            let mut ranges = Vec::new();
            for group in &groups {
                let Ok(Some(yaml)) = sources.subset(group.iter().copied()) else { return HashSet::new() };
                let start = text.len();
                let _ = writeln!(text, "\n\n#bibliography(bytes({}))", document::string(&yaml));
                ranges.push(start..text.len());
            }
            let sheet = Sheet {
                exporter: self,
                source: Source::new(main_id(), text),
                assets,
            };
            let Err(errors) = typst::compile::<PagedDocument>(&sheet).output else { return HashSet::new() };
            let mut next = Vec::new();
            let mut failed = Vec::new();
            for (range, group) in ranges.into_iter().zip(&groups) {
                let error =
                    errors.iter().find(|e| e.span.id() == Some(main_id()) && sheet.range(e.span).is_some_and(|r| range.contains(&r.start)));
                if let Some(error) = error {
                    if let [key] = *group {
                        failed.push((*key, &error.message));
                    } else {
                        let (left, right) = group.split_at(group.len() / 2);
                        next.extend([left, right]);
                        continue;
                    }
                }
                next.push(*group);
            }
            if next.len() == groups.len() {
                for (key, message) in &failed {
                    problems.push(format!("{BIBLIOGRAPHY} ({key}): {message}"));
                }
                return failed.into_iter().map(|(key, _)| key).collect();
            }
            groups = next;
        }
    }
}

impl Prepared {
    /// The Typst document of `pages`, each with its depth in the exported tree, in the order given
    /// (see [`document::write_pages`]), with its attached images read from `blobs`, its queries
    /// answered by `answers` and its D2 diagrams taken from `diagrams` (see
    /// [`document::diagram_sources`]); what is missing there is printed as its source. Typst code
    /// runs only in the `snippets` given (see [`document::snippet_sources`]).
    pub fn new(
        graph: &Graph, pages: &[(NodeId, usize)], blobs: &dyn BlobStore, answers: &Answers, diagrams: &Diagrams, snippets: &Snippets,
    ) -> Result<Self> {
        Ok(Self::without_images(graph, pages, answers, diagrams, snippets)?.read_images(blobs))
    }

    /// The document alone, as `new` makes it, for `read_images` to finish where reading files may
    /// take a while, off the thread that holds the graph.
    pub fn without_images(
        graph: &Graph, pages: &[(NodeId, usize)], answers: &Answers, diagrams: &Diagrams, snippets: &Snippets,
    ) -> Result<Self> {
        let document = document::write_pages(graph, pages, answers, diagrams, snippets).ok_or(Error::NoPage)?;
        Ok(Self { document, images: Vec::new() })
    }

    /// Reads the document's attached images from `blobs`.
    pub fn read_images(mut self, blobs: &dyn BlobStore) -> Self {
        self.images = self.document.images.iter().filter_map(|hash| Some((hash.clone(), blobs.get(hash).ok()?))).collect();
        self
    }
}

impl Assets {
    /// Isolate malformed entries. Keep the original document for Typst whenever
    /// it loads, and supply just the surviving mappings otherwise.
    fn bibliography(&mut self, problems: &mut Vec<String>) -> Bibliography {
        let id = path_id(BIBLIOGRAPHY);
        let Some(bytes) = self.files.get(&id) else { return Bibliography::default() };
        let text = match std::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => {
                problems.push(format!("{BIBLIOGRAPHY}: {error}"));
                return Bibliography::default();
            }
        };
        let sources = Bibliography::read(text);
        if !sources.problems.is_empty() {
            problems.extend(source_problems(&sources));
            if let Ok(yaml) = sources.yaml() {
                self.files.insert(id, Bytes::new(yaml.into_bytes()));
            }
        }
        sources
    }

    /// The helpers and `template`'s files, served where the document imports them.
    fn new(template: &Template) -> Result<Self> {
        let helpers = path_id(HELPERS_PATH);
        let mut assets = Self {
            sources: HashMap::from([(helpers, Source::new(helpers, HELPERS.to_owned()))]),
            files: HashMap::from([(helpers, Bytes::new(HELPERS.as_bytes()))]),
            ..Self::default()
        };
        for (path, bytes) in &template.files {
            let Some(id) = template_id(path) else { continue };
            if id == helpers || id == main_id() {
                continue;
            }
            assets.files.insert(id, Bytes::new(bytes.clone()));
        }
        Ok(assets)
    }
}

impl Sheet<'_> {
    /// The errors as one message, each one in a template or the helpers named by its file and line.
    fn messages(&self, errors: &[SourceDiagnostic]) -> String {
        let main = self.source.id();
        errors
            .iter()
            .map(|error| match error.span.id().filter(|&id| id != main) {
                Some(id) => {
                    let line = self.range(error.span).and_then(|range| self.source(id).ok()?.lines().byte_to_line(range.start));
                    let path = id.vpath().get_without_slash().to_owned();
                    match line {
                        Some(line) => format!("{path}:{}: {}", line + 1, error.message),
                        None => format!("{path}: {}", error.message),
                    }
                }
                None => error.message.to_string(),
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
}

impl World for Sheet<'_> {
    fn library(&self) -> &LazyHash<Library> {
        &self.exporter.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        self.assets.fonts.as_ref().map_or(&self.exporter.book, |(book, _)| book)
    }

    fn main(&self) -> FileId {
        self.source.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.source.id() {
            return Ok(self.source.clone());
        }
        if let Some(source) = self.assets.sources.get(&id) {
            return Ok(source.clone());
        }
        let bytes = self.file(id)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| FileError::InvalidUtf8)?;
        Ok(Source::new(id, text.to_owned()))
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        self.assets.files.get(&id).cloned().ok_or(FileError::AccessDenied)
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.assets.fonts.as_ref().map_or(&self.exporter.fonts, |(_, fonts)| fonts).get(index).cloned()
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        None
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn main_id() -> FileId {
    path_id("/.kastalia-main.typ")
}

/// The id a template file is served under, or `None` for a path Typst cannot hold.
fn template_id(path: &str) -> Option<FileId> {
    let path = VirtualPath::new(format!("/{path}")).ok()?;
    Some(RootedPath::new(VirtualRoot::Project, path).intern())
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

/// What could not be read of a bibliography, as sentences for the person who exports.
pub(crate) fn source_problems(sources: &Bibliography) -> impl Iterator<Item = String> + '_ {
    sources.problems.iter().map(|problem| {
        let line = problem.line.map(|n| format!(":{n}")).unwrap_or_default();
        let key = problem.key.as_ref().map(|key| format!(" ({key})")).unwrap_or_default();
        format!("{BIBLIOGRAPHY}{line}{key}: {}", problem.message)
    })
}

/// What an export says about a name two things have.
pub(crate) fn clash(name: &str) -> String {
    format!("@{name} names both a block and a bibliography entry")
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

    const WORKS: &str = "k: {type: Book, title: Sunrise, author: Adams, date: 2020}\nunused: {type: Book, title: Unused}\n";

    /// The blocks `page` shows.
    fn blocks(graph: &Graph, page: NodeId) -> Vec<NodeId> {
        kastalia_domain::reading::reached(graph, &[page], &Answers::new(), &|_| true)
    }

    fn references(body: &str) -> Prepared {
        let mut graph = Graph::default();
        let page = NodeId::generate();
        let mut node = Node::page("Notes", None);
        for (label, content) in [("decision", "Target"), ("both", "Clash"), ("", body)] {
            let id = NodeId::generate();
            let mut block = Node::block(page, content);
            if !label.is_empty() {
                block.properties.insert("label".into(), kastalia_domain::label::set(id, label).value.unwrap());
            }
            graph.nodes.insert(id, block);
            node.children.push(id);
        }
        graph.nodes.insert(page, node);
        let snippets = document::snippet_sources(&graph, &blocks(&graph, page)).into_iter().collect();
        Prepared::without_images(&graph, &[(page, 0)], &Answers::new(), &Diagrams::new(), &snippets).unwrap()
    }

    /// Read the shaped text, including frames nested inside a quotation or a list.
    fn rendered(body: &str, yaml: &str, template: Option<&str>) -> (String, Vec<String>) {
        fn collect(frame: &typst::layout::Frame, text: &mut String) {
            use typst::layout::FrameItem;
            for (_, item) in frame.items() {
                match item {
                    FrameItem::Text(run) => text.push_str(&run.text),
                    FrameItem::Group(group) => collect(&group.frame, text),
                    _ => {}
                }
            }
        }
        let mut files = template.map(Template::from_source).unwrap_or_default();
        files.files.insert(BIBLIOGRAPHY.into(), yaml.as_bytes().to_vec());
        let mut assets = Assets::new(&files).unwrap();
        let mut problems = Vec::new();
        let compiled = Compiler::new()
            .compile(&references(body).document, &mut assets, &files, template.map(|_| template::ENTRY), &mut problems)
            .unwrap();
        let mut text = String::new();
        for page in compiled.pages() {
            collect(&page.frame, &mut text);
        }
        (text.replace(char::is_whitespace, ""), problems)
    }

    #[test]
    fn citations_render_with_supplements_and_only_cited_sources() {
        for (body, expected) in [
            ("See @k[p. 7]", "(Adams2020,p.7)"),
            ("#cite(<k>)", "(Adams2020)"),
            ("#box[@k]", "(Adams2020)"),
            ("#quote(block: true, attribution: [@k])[Words]", "Words—(Adams2020)"),
            ("#quote(block: true, attribution: [#cite(<k>)])[Words]", "Words—(Adams2020)"),
            ("#quote(block: true, attribution: <k>)[Words]", "Words—Adams(2020)"),
        ] {
            let (text, problems) = rendered(body, WORKS, None);
            assert!(problems.is_empty(), "{body}: {problems:?}");
            assert!(text.contains(expected), "{body}: {text}");
            assert_eq!(text.matches("Sunrise").count(), 1, "{text}");
            assert!(!text.contains("Unused"));
        }
        let (text, problems) = rendered("@k and #nope() then @k[p. 7]", WORKS, None);
        assert!(text.contains("(Adams2020)and#nope()then(Adams2020,p.7)"), "{text}");
        assert!(problems.iter().any(|problem| problem.contains("nope")));
        let (text, problems) = rendered("@decision and @missing[here]", WORKS, None);
        assert!(problems.is_empty());
        assert!(text.contains("Targetand@missing[here]") && !text.contains("Bibliography"), "{text}");
    }

    #[test]
    fn unrenderable_sources_leave_other_citations_and_references_intact() {
        let url = "x".repeat(8100);
        let yaml = format!(
            "{WORKS}broken: {{type: Web, url: 'https://example.org/{url}'}}\nalso: {{type: Web, url: 'https://example.net/{url}'}}\n"
        );
        let (text, problems) = rendered("@broken[p. 2] and @k then #cite(<also>)", &yaml, None);
        assert!(text.contains("@broken[p.2]and(Adams2020)then#cite(<also>)"), "{text} {problems:?}");
        assert!(text.contains("Sunrise") && !text.contains("Unused"), "{text}");
        for key in ["broken", "also"] {
            assert!(problems.iter().any(|problem| problem.contains(key) && problem.contains("URL")), "{problems:?}");
        }
        let (text, problems) = rendered("#block[@broken and @k then #cite(<also>)]", &yaml, None);
        assert!(text.contains("@brokenand(Adams2020)then#cite(<also>)") && text.contains("Sunrise"), "{text} {problems:?}");
    }

    #[test]
    fn a_local_figure_and_a_source_can_share_a_name_on_the_same_page() {
        let (text, problems) = rendered("#block[#figure([a], caption: [X]) <k> @k] then @k", WORKS, None);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(text.contains("Figure1then(Adams2020)") && text.contains("Sunrise"), "{text}");
    }

    #[test]
    fn templates_control_citation_and_reference_styles() {
        let template = r#"#let template(title: none, properties: (), body) = {
            set bibliography(title: [Sources], style: "ieee")
            set cite(style: "ieee")
            show bibliography: it => [List #it]
            body
        }"#;
        let (text, problems) = rendered("@k", WORKS, Some(template));
        assert!(problems.is_empty(), "{problems:?}");
        assert!(text.contains("[1]ListSources[1]") && text.contains("Sunrise"), "{text}");
        let inherited = template.replace("set cite(style: \"ieee\")", "");
        let (text, problems) = rendered("@k", WORKS, Some(&inherited));
        assert!(problems.is_empty() && text.contains("[1]ListSources[1]"), "{text} {problems:?}");
    }

    #[test]
    fn collisions_and_bad_entries_print_literally_and_reach_the_parent() {
        let yaml = format!("{WORKS}both: {{type: Web}}\nbad: {{type: nonsense}}\n");
        let body = "@both[as written] and @bad then @k";
        let (text, problems) = rendered(body, &yaml, None);
        assert!(text.contains("@both[aswritten]and@badthen(Adams2020)"), "{text}");
        assert!(problems.iter().any(|p| p.contains("@both")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("bad") && p.contains(":4")), "{problems:?}");
        let project = kastalia_typst::Project::overlay(
            kastalia_typst::Folder::default(),
            kastalia_typst::Folder {
                files: [(BIBLIOGRAPHY.into(), yaml.into_bytes())].into(),
                ..Default::default()
            },
        )
        .unwrap();
        let pdf = Exporter::new().export_project_with_report(&references(body), &project, None, Standard::Pdf).unwrap();
        assert!(pdf.bytes.starts_with(b"%PDF-"));
        assert_eq!(pdf.problems, problems);
        let (text, problems) = rendered("@bad and #cite(<bad>)", "bad: [", None);
        assert!(!problems.is_empty() && text.contains("@badand#cite(<bad>)"), "{text} {problems:?}");
    }

    #[test]
    fn modules_are_decoded_only_when_requested() {
        let mut template = Template::default();
        template.files.insert("unused.typ".into(), vec![255]);
        template.files.insert("module.TYP".into(), b"#let value = 42".to_vec());
        let assets = Assets::new(&template).unwrap();
        let compiler = Compiler::new();
        let sheet = Sheet {
            exporter: &compiler,
            source: Source::new(main_id(), String::new()),
            assets: &assets,
        };
        assert_eq!(sheet.source(path_id("/module.TYP")).unwrap().text(), "#let value = 42");
        assert!(matches!(sheet.source(path_id("/unused.typ")), Err(FileError::InvalidUtf8)));
    }

    #[test]
    fn template_cannot_replace_the_built_in_helpers() {
        let mut template = Template::default();
        template.files.insert("kastalia.typ".into(), b"#panic()".to_vec());
        let assets = Assets::new(&template).unwrap();
        let id = path_id("/kastalia.typ");
        assert_eq!(assets.sources[&id].text(), HELPERS);
        assert_eq!(assets.files[&id].as_slice(), HELPERS.as_bytes());
    }

    #[test]
    fn carrier_is_never_an_export_page() {
        let mut graph = Graph::default();
        let scope = NodeId::generate();
        let id = NodeId::project(scope);
        graph.project = Some(id);
        graph.nodes.insert(id, Node::page(NodeId::project_title(scope), None));
        assert!(document::write(&graph, id).is_none());
        assert!(matches!(markdown::page(&graph, id, "carrier"), Err(Error::NoPage)));
        assert!(markdown::folder(&graph, &[id]).unwrap().files.is_empty());
    }

    /// The PDF of `page` alone.
    fn export_page(
        graph: &Graph, page: NodeId, blobs: &dyn BlobStore, standard: Standard, template: &Template, diagrams: &Diagrams,
    ) -> Result<Vec<u8>> {
        Exporter::new().export(&Prepared::new(graph, &[(page, 0)], blobs, &Answers::new(), diagrams, &Snippets::new())?, template, standard)
    }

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
            "= Formatting",
            "+ #strike[old] #highlight[*new*] #underline[u] #link(\"https://example.com\")[site] #quote[said] H#sub[2]O #text(fill: blue)[blue]",
            "+ #box(stroke: red)[boxed] and #nope(x)[y] and $#calc.pow(2, 3)$ and #not-run[z]",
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

    #[::core::prelude::v1::test]
    fn figures_export_as_one_page_the_size_of_the_picture() {
        let blobs = Memory::default();
        let hash = blobs.put(PNG).unwrap();
        let drawing = kastalia_ink::Drawing::overlay("size 200 100\npen red 12 10,10 80,80").unwrap().over(&hash);
        let picture = kastalia_ink::svg_document(&drawing, kastalia_ink::Colour::light, None, |hash| blobs.get(hash).ok());
        assert!(picture.find("<image").unwrap() < picture.find("<path").unwrap());
        let exporter = Exporter::new();
        for standard in [Standard::Pdf, Standard::PdfA] {
            let pdf = exporter.figure(&picture, standard).unwrap();
            assert!(pdf.starts_with(b"%PDF-"));
            assert!(contains(&pdf, b"/Type/Pages/Count 1/"), "one page");
            // Typst Sets an SVG Pixel as Three Quarters of a Point.
            assert!(contains(&pdf, b"/MediaBox[0 0 150 75]"));
        }
        assert!(exporter.figure("not svg", Standard::Pdf).is_err());
    }

    /// A rectangle around a pen stroke and a highlighter stroke.
    const DRAWING: &str = "```drawing\nsize 400 120\npen blue 3 10,10,0.5 200,100,0.7 390,20,0.4\n\
        highlighter amber 14 20,60 380,60\nrectangle red 2 5,5 395,115\n```";

    /// A picture in the shape of a phone's screen, taller than a page as wide as the column.
    const SVG_TALL: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1080\" height=\"2400\"><rect width=\"1080\" height=\"2400\" fill=\"#2f5fa8\"/></svg>";

    #[::core::prelude::v1::test]
    fn annotations_keep_the_image_and_the_next_attachment_in_place() {
        use kastalia_domain::file_block;
        use typst::layout::{Frame, FrameItem, Point, Size};

        fn images(frame: &Frame, origin: Point, boxes: &mut Vec<(Point, Size)>) {
            for (at, item) in frame.items() {
                match item {
                    FrameItem::Image(_, size, _) => boxes.push((origin + *at, *size)),
                    FrameItem::Group(group) => images(&group.frame, origin + *at, boxes),
                    _ => {}
                }
            }
        }

        let blobs = Memory::default();
        let photo = blobs.put(SVG.as_bytes()).unwrap();
        let dot = blobs.put(PNG).unwrap();
        let mut graph = Graph::default();
        let (page, block) = (NodeId::generate(), NodeId::generate());
        let mut node = Node::page("Maps", None);
        node.children.push(block);
        graph.nodes.insert(page, node);
        let mut map = Node::block(page, "");
        let held = |hash: &String, name: &str| File {
            hash: hash.clone(),
            name: name.into(),
            mime: kastalia_domain::mime(name).into(),
            size: blobs.get(hash).unwrap().len() as u64,
            ..File::default()
        };
        map.content = file_block::append("", vec![held(&photo, "map.svg"), held(&dot, "dot.png")]).unwrap();
        let original = map.clone();
        graph.nodes.insert(block, map);
        let plain = document::write(&graph, page).unwrap();
        graph.nodes.get_mut(&block).unwrap().content = file_block::annotate(&original, &photo, "size bad\npen red 12 100,100").unwrap();
        assert_eq!(document::write(&graph, page).unwrap().source, plain.source);

        // A Different Aspect Ratio Makes Both Axes of the Overlay Count.
        let body = format!("size 4000 3000\npen red 12 100,100 200,200\nimage blob:{dot} 400 300 2000 1500\narrow blue 8 200,200 400,300");
        graph.nodes.get_mut(&block).unwrap().content = file_block::annotate(&original, &photo, &body).unwrap();
        let annotated = document::write(&graph, page).unwrap();
        let path = format!("\"/files/{photo}\"");
        let image = format!("{{ let natural = measure(image({path})); image({path}, width: calc.min(natural.width * 3, size.width, ");
        assert!(plain.source.contains(&format!("block(above: 0.6em, below: 0.6em, align(center, {image}")));
        assert!(annotated.source.contains(&format!("block(above: 0.6em, below: 0.6em, align(center, {{ let photo = {image}")));
        assert_eq!(annotated.source.matches("format: \"svg\", width: 100%, height: 100%, fit: \"stretch\"").count(), 2);
        assert!(annotated.source.contains("L400.00 300.00"));
        assert!(annotated.fallbacks[0].text.starts_with("#attachment(\"map.svg\""));
        assert_eq!(annotated.images, [photo.clone(), dot.clone()]);

        let compile = |mut document: Document| {
            let mut assets = Assets::new(&Template::default()).unwrap();
            for hash in &document.images {
                assets.files.insert(image_id(hash), Bytes::new(blobs.get(hash).unwrap()));
            }
            document.fallbacks.clear();
            let compiled = Compiler::new().compile(&document, &mut assets, &Template::default(), None, &mut Vec::new()).unwrap();
            let mut boxes = Vec::new();
            for page in compiled.pages() {
                images(&page.frame, Point::zero(), &mut boxes);
            }
            let pdf = typst_pdf::pdf(&compiled, &options(Standard::Pdf).unwrap()).unwrap();
            assert!(pdf.starts_with(b"%PDF-"));
            boxes
        };
        let plain = compile(plain);
        let marked = compile(annotated);
        assert_eq!(plain.len(), 2);
        assert_eq!(marked.len(), 5);
        assert_eq!(marked[0], plain[0]);
        assert_eq!(marked[1], plain[0]);
        assert!(marked[2].1.x.approx_eq(plain[0].1.x / 2.));
        assert!(marked[2].1.y.approx_eq(plain[0].1.y / 2.));
        assert!(marked[2].0.x.approx_eq(plain[0].0.x + plain[0].1.x / 10.));
        assert!(marked[2].0.y.approx_eq(plain[0].0.y + plain[0].1.y / 10.));
        assert_eq!(marked[3], plain[0]);
        assert_eq!(marked[4], plain[1]);

        // Notes Beside the Image Make Room Around It, and the Image Still Has Its Place and Shape.
        let noted = format!("{body}\npen red 12 -936,100 100,100");
        graph.nodes.get_mut(&block).unwrap().content = file_block::annotate(&original, &photo, &noted).unwrap();
        let noted = compile(document::write(&graph, page).unwrap());
        assert_eq!(noted.len(), 5);
        let (photo_at, photo_size) = noted[0];
        let (ink_at, ink_size) = noted[1];
        assert!((photo_size.x / photo_size.y - plain[0].1.x / plain[0].1.y).abs() < 1e-3);
        assert!((ink_size.x / photo_size.x - 5000. / 4000.).abs() < 0.01, "{ink_size:?} around {photo_size:?}");
        assert!(ink_size.y.approx_eq(photo_size.y) && ink_at.y.approx_eq(photo_at.y));
        assert!((photo_at.x + photo_size.x).approx_eq(ink_at.x + ink_size.x), "the room is on the left");

        // An Image Taller Than the Page Is Shown Whole, and Its Annotations Still Cover It Exactly.
        let tall = SVG_TALL.as_bytes();
        let hash = blobs.put(tall).unwrap();
        let node = graph.nodes.get_mut(&block).unwrap();
        node.content = file_block::append("", vec![held(&hash, "tall.svg")]).unwrap();
        node.content = file_block::annotate(node, &hash, "size 1080 2400\npen red 12 100,600 900,600").unwrap();
        let boxes = compile(document::write(&graph, page).unwrap());
        assert_eq!(boxes.len(), 2);
        assert_eq!(boxes[0], boxes[1]);
        assert!((boxes[0].1.y / boxes[0].1.x - 2400. / 1080.).abs() < 1e-3);
    }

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
        assert!(document.source.contains("let s = calc.min(size.width / 300.0pt, size.height / 90.0pt)"));
        assert!(document.source.contains(&format!("place(dx: 15.0pt * s, dy: 7.5pt * s, image(\"/files/{png}\"")));
        assert!(document.source.contains("format: \"svg\", width: 100%"));
        assert!(document.source.contains("M4.00 4.00"));
        assert_eq!(document.images, vec![png.clone()]);
        // Without Fallbacks, a Drawing That Failed to Typeset Would Fail the Export.
        document.fallbacks.clear();
        let files = HashMap::from([(image_id(&png), Bytes::new(PNG.to_vec()))]);
        let mut assets = Assets::new(&Template::default()).unwrap();
        assets.files.extend(files);
        let compiled = Compiler::new().compile(&document, &mut assets, &Template::default(), None, &mut Vec::new()).unwrap();
        let pdf = typst_pdf::pdf(&compiled, &options(Standard::Pdf).unwrap()).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        let svg_then_picture = |source: &str| source.find("format: \"svg\"").unwrap() < source.find("/files/").unwrap();
        assert!(!svg_then_picture(&document.source), "an old drawing keeps its picture under the strokes");

        // A Picture Brought to the Front Is Placed After the Strokes, So It Covers Them.
        let front = DRAWING.replace("\n```", &format!("\nimage blob:{png} 20 10 80 40\n```"));
        graph.nodes.insert(block, Node::block(page, &front));
        let document = document::write(&graph, page).unwrap();
        assert!(svg_then_picture(&document.source));
    }

    /// A page with a D2 diagram, a broken diagram and a Rust code block.
    fn fenced() -> (Graph, NodeId) {
        let mut graph = Graph::default();
        let page = NodeId::generate();
        let mut node = Node::page("Fences", None);
        for content in ["```d2\na -> b\n```", "```d2\nbroken\n```", "```rust\nfn main() {}\n```", "```\nplain\n```"] {
            let id = NodeId::generate();
            graph.nodes.insert(id, Node::block(page, content));
            node.children.push(id);
        }
        graph.nodes.insert(page, node);
        (graph, page)
    }

    /// A small outlined diagram, as the app passes one in.
    const SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"120\" height=\"60\" viewBox=\"0 0 120 60\"><rect x=\"4\" y=\"4\" width=\"50\" height=\"30\" fill=\"#0055AA\"/><path d=\"M54 19 L110 19\" stroke=\"#112233\"/></svg>";

    #[::core::prelude::v1::test]
    fn a_written_drawing_reads_back_as_a_drawing_block() {
        let fence = kastalia_ink::Drawing::new().fence();
        assert!(matches!(kastalia_domain::markup::BlockType::of(&fence), kastalia_domain::markup::BlockType::Drawing(_)));
    }

    #[::core::prelude::v1::test]
    fn diagrams_export_as_vector_images_and_code_as_code_blocks() {
        let (graph, page) = fenced();
        assert_eq!(document::diagram_sources(&graph, &blocks(&graph, page)), vec!["a -> b".to_owned(), "broken".to_owned()]);
        let diagrams = Diagrams::from([("a -> b".to_owned(), Diagram { svg: SVG.to_owned(), width: 120. })]);
        let document = document::write_with(&graph, page, &diagrams).unwrap();
        assert!(document.source.contains("picture(width: calc.min(270.0pt, size.width, "));
        assert!(document.source.contains("#raw(\"broken\", block: true, lang: \"d2\")"), "an undrawn diagram is printed as code");
        assert!(document.source.contains("#raw(\"fn main() {}\", block: true, lang: \"rust\")"));
        assert!(document.source.contains("#raw(\"plain\", block: true)"));
        let pdf = export_page(&graph, page, &Memory::default(), Standard::PdfA, &Template::default(), &diagrams).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
    }

    #[::core::prelude::v1::test]
    fn a_diagram_that_fails_to_typeset_falls_back_to_its_source() {
        let (graph, page) = fenced();
        let diagrams = Diagrams::from([("a -> b".to_owned(), Diagram { svg: "not svg".to_owned(), width: 10. })]);
        let pdf = export_page(&graph, page, &Memory::default(), Standard::Pdf, &Template::default(), &diagrams).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
    }

    #[::core::prelude::v1::test]
    fn several_pages_export_as_one_document_with_sections_by_depth() {
        let mut graph = Graph::default();
        let mut ids = Vec::new();
        for (title, text) in [("Projects", "Overview"), ("Acme", "Kickoff"), ("Q1", "Plan")] {
            let page = NodeId::generate();
            let mut node = Node::page(title, None);
            if let Some(&parent) = ids.last() {
                node.properties.insert(kastalia_domain::namespace::PARENT.into(), kastalia_domain::namespace::parent_property(parent));
            }
            let block = NodeId::generate();
            graph.nodes.insert(block, Node::block(page, text));
            node.children.push(block);
            graph.nodes.insert(page, node);
            ids.push(page);
        }
        let pages = [(ids[0], 0), (ids[1], 1), (ids[2], 2)];
        let document = document::write_pages(&graph, &pages, &Answers::new(), &Diagrams::new(), &Snippets::new()).unwrap();
        assert!(document.source.contains("#show: template.with(title: \"Projects\", properties: ())"));
        assert!(document.source.contains("#section(title: \"Projects / Acme\", properties: (), depth: 1)"));
        assert!(document.source.contains("#section(title: \"Projects / Acme / Q1\", properties: (), depth: 2)"));
        assert!(!document.source.contains("\"parent\""), "the parent link is bookkeeping, not a property to print");
        let kickoff = document.source.find("Kickoff").unwrap();
        assert!(document.source.find("Overview").unwrap() < kickoff && kickoff < document.source.find("Plan").unwrap());
        let prepared = Prepared::new(&graph, &pages, &Memory::default(), &Answers::new(), &Diagrams::new(), &Snippets::new()).unwrap();
        let pdf = Exporter::new().export(&prepared, &Template::default(), Standard::Pdf).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
    }

    /// The text of each sheet of `document` in the built-in layout.
    fn sheets(document: &Document) -> Vec<String> {
        fn collect(frame: &typst::layout::Frame, text: &mut String) {
            for (_, item) in frame.items() {
                match item {
                    typst::layout::FrameItem::Text(run) => text.push_str(&run.text),
                    typst::layout::FrameItem::Group(group) => collect(&group.frame, text),
                    _ => {}
                }
            }
        }
        let mut assets = Assets::new(&Template::default()).unwrap();
        let compiled = Compiler::new().compile(document, &mut assets, &Template::default(), None, &mut Vec::new()).unwrap();
        compiled
            .pages()
            .iter()
            .map(|page| {
                let mut text = String::new();
                collect(&page.frame, &mut text);
                text
            })
            .collect()
    }

    /// Wherever the sheet ends, a further page's title and a heading, nested or not, share a sheet
    /// with the text after them.
    #[test]
    fn titles_and_headings_stay_with_the_text_after_them() {
        let text = |value: &str| Property {
            kind: PropertyKind::Text,
            value: value.into(),
        };
        let mut seen = [false; 3];
        for lines in 18..34 {
            let mut graph = Graph::default();
            let (first, second) = (NodeId::generate(), NodeId::generate());
            graph.nodes.insert(first, Node::page("First", None));
            let mut guide = Node::page("Guide", None);
            guide.properties.insert("description".into(), text("Describes"));
            guide.properties.insert("tags/project".into(), text("project"));
            graph.nodes.insert(second, guide);
            let mut add = |parent: NodeId, content: &str| {
                let id = NodeId::generate();
                graph.nodes.insert(id, Node::block(parent, content));
                graph.nodes.get_mut(&parent).unwrap().children.push(id);
                id
            };
            for _ in 0..lines {
                add(first, "Filler");
            }
            add(second, "Opening");
            let top = add(second, "= Outer");
            let nested = add(top, "== Inner");
            add(nested, "Deepest");
            let document =
                document::write_pages(&graph, &[(first, 0), (second, 1)], &Answers::new(), &Diagrams::new(), &Snippets::new()).unwrap();
            let sheets = sheets(&document);
            for (index, chain) in [&["Guide", "Describes", "#project", "Opening"][..], &["Outer", "Inner", "Deepest"]].iter().enumerate() {
                let sheet = sheets.iter().position(|sheet| sheet.contains(chain[0])).unwrap();
                assert!(chain.iter().all(|part| sheets[sheet].contains(part)), "{lines} lines: {chain:?} is split in {sheets:?}");
                seen[index] |= sheet == 1;
            }
            seen[2] |= sheets.len() == 1;
        }
        assert_eq!(seen, [true; 3], "the sheet ended before, inside and after each of them");
    }

    /// Tasks in every state, with everything a task can say.
    fn tasks() -> (Graph, NodeId) {
        let mut graph = Graph::default();
        let page = NodeId::generate();
        graph.nodes.insert(page, Node::page("Tasks", None));
        let mut statuses = Node::page(kastalia_domain::task::STATUSES_TITLE, None);
        let workflow = Property {
            kind: PropertyKind::Text,
            value: "To-Do, Doing, Waiting, Done, Canceled".into(),
        };
        statuses.properties.insert(kastalia_domain::task::STATUSES.into(), workflow);
        graph.nodes.insert(kastalia_domain::task::STATUSES_PAGE, statuses);
        let long = "A task whose text is long enough to wrap onto a second line, which starts under the first word and not under the mark";
        for (content, properties) in [
            ("Open", &[("status", "todo"), ("priority", "high"), ("deadline", "2026-12-20")][..]),
            ("Doing", &[("status", "doing"), ("scheduled", "2026-12-18")]),
            ("Done", &[("status", "done"), ("completed", "2026-12-14")]),
            ("Canceled", &[("status", "canceled")]),
            ("Own", &[("status", "Waiting"), ("priority", "low")]),
            (long, &[("status", "todo"), ("priority", "medium"), ("scheduled", "2026-12-18"), ("repeat", ".+1w")]),
            ("= Heading", &[("status", "todo"), ("deadline", "2026-12-20")]),
            ("Display $ x^2 $", &[("status", "todo")]),
            ("#warning[Mind it]", &[("status", "todo")]),
        ] {
            let id = NodeId::generate();
            let mut node = Node::block(page, content);
            for (key, value) in properties {
                node.properties.insert(
                    (*key).into(),
                    Property {
                        kind: PropertyKind::Text,
                        value: (*value).into(),
                    },
                );
            }
            graph.nodes.insert(id, node);
            graph.nodes.get_mut(&page).unwrap().children.push(id);
        }
        (graph, page)
    }

    #[test]
    fn task_lines_show_what_a_task_says_and_archive() {
        let (graph, page) = tasks();
        let document = document::write(&graph, page).unwrap();
        let text = sheets(&document).concat().replace(char::is_whitespace, "");
        for expected in
            ["OpenHigh·Due2026-12-20", "DoingScheduled2026-12-18", "DoneDone2026-12-14", "OwnWaiting·Low", "EveryWeek", "Mindit"]
        {
            assert!(text.contains(expected), "{expected}: {text}");
        }
        let pdf = export_page(&graph, page, &Memory::default(), Standard::PdfA, &Template::default(), &Diagrams::new()).unwrap();
        assert!(contains(&pdf, b"<pdfaid:part>2</pdfaid:part>"));
        // A Template Puts Its Own Line in the Built-In One's Place, and Keeps Its Own Sections and Nesting.
        let own = Template::from_source(
            "#let task-line(status: none, ..details, body) = [*#status* #body]\n\
             #let section(title: none, properties: (), depth: 0) = heading(title)\n\
             #let nested(depth, body) = pad(left: 1em, body)\n\
             #let template(title: none, properties: (), body) = body\n",
        );
        assert!(export_page(&graph, page, &Memory::default(), Standard::Pdf, &own, &Diagrams::new()).is_ok());
    }

    /// A 1×1 PNG.
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00,
        0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63,
        0x60, 0x60, 0x60, 0xF8, 0x0F, 0x00, 0x01, 0x04, 0x01, 0x00, 0x5F, 0xE5, 0xC3, 0x4B, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44,
        0xAE, 0x42, 0x60, 0x82,
    ];

    #[::core::prelude::v1::test]
    fn formatting_exports_and_only_sandboxed_snippets_run() {
        let blobs = Memory::default();
        let (graph, page) = graph(&blobs);
        let sources = document::snippet_sources(&graph, &blocks(&graph, page));
        assert_eq!(sources, ["$#panic()$", "#box(stroke: red)[boxed]", "#nope(x)[y]", "$#calc.pow(2, 3)$", "#not-run[z]"]);
        let snippets = Snippets::from(["#box(stroke: red)[boxed]".to_owned(), "#nope(x)[y]".to_owned(), "$#calc.pow(2, 3)$".to_owned()]);
        let prepared = Prepared::new(&graph, &[(page, 0)], &blobs, &Answers::new(), &Diagrams::new(), &snippets).unwrap();
        let source = &prepared.document.source;
        assert!(source.contains("#heading(level: 1, outlined: false)[#\"Formatting\"]"));
        assert!(source.contains("#\"1. \"#strike(\"old\")"));
        assert!(source.contains("#\"2. \"#box(stroke: red)[boxed]"));
        assert!(source.contains("#strong(highlight(fill: rgb(\"#fffd11a1\"), \"new\"))"));
        assert!(source.contains("#link(\"https://example.com\", \"site\")"));
        assert!(source.contains("#sub(\"2\")"));
        assert!(source.contains("#raw(\"#not-run[z]\")"), "a snippet not typeset in the sandbox prints as its source");
        assert!(source.contains("#raw(\"$#panic()$\")"));
        let pdf = Exporter::new().export(&prepared, &Template::default(), Standard::Pdf).unwrap();
        assert!(pdf.starts_with(b"%PDF-"), "the failing call falls back to its source");
    }

    #[::core::prelude::v1::test]
    fn queries_print_what_they_found() {
        use kastalia_domain::reading::{Answer, Results, Row};
        let mut graph = Graph::default();
        let mut page = |title: &str, texts: &[&str]| {
            let id = NodeId::generate();
            let mut node = Node::page(title, None);
            for text in texts {
                let block = NodeId::generate();
                graph.nodes.insert(block, Node::block(id, *text));
                node.children.push(block);
            }
            let blocks = node.children.clone();
            graph.nodes.insert(id, node);
            (id, blocks)
        };
        let (_, plan) = page("Plans", &["Pack the tent", "```d2\na -> b\n```"]);
        let (home, query) = page("Home", &["```query\nlist\n```", "```query\ntable title, due\n```", "```query\nlost\n```"]);
        let child = NodeId::generate();
        graph.nodes.insert(child, Node::block(plan[0], "With the stove"));
        graph.nodes.get_mut(&plan[0]).unwrap().children.push(child);
        let found = |text: &str, rows: Vec<NodeId>| {
            let statement = kastalia_domain::query::parse(text).statement;
            let columns = if text.starts_with("table") { statement.table_columns() } else { Vec::new() };
            let row = |id| Row {
                id,
                kind: kastalia_domain::Kind::Block,
                page: graph.page_of(id),
                group: None,
                values: columns.iter().map(|_| None).collect(),
            };
            let results = Results {
                rows: rows.into_iter().map(row).collect(),
                columns: columns.clone(),
                more: false,
            };
            Answer { statement, results }
        };
        // A Query Another One Finds Prints as Its Source, So Two That Find Each Other End.
        let list = found("list", vec![plan[0], plan[1], query[1]]);
        let table = found("table title, due", vec![plan[0]]);
        let answers = Answers::from([(query[0], list), (query[1], table)]);
        let reached = kastalia_domain::reading::reached(&graph, &[home], &answers, &|_| true);
        assert_eq!(document::diagram_sources(&graph, &reached), ["a -> b"], "a diagram a query finds is drawn too");
        let document = document::write_pages(&graph, &[(home, 0)], &answers, &Diagrams::new(), &Snippets::new()).unwrap();
        let source = &document.source;
        assert!(source.contains("#query-heading(\"Plans\")\n\n#\"Pack the tent\"\n\n#nested(1)[\n#\"With the stove\""), "{source}");
        assert!(source.contains("#query-table((2fr, 1fr,), (\"Title\", \"Due\",), (\"Pack the tent\", \"—\",))"), "{source}");
        assert!(source.contains("#raw(\"lost\", block: true, lang: \"query\")"), "one without an answer prints as its source");
        assert!(!source.contains("#raw(\"list\"") && source.contains("#raw(\"table title, due\""), "{source}");
        let prepared = Prepared::new(&graph, &[(home, 0)], &Memory::default(), &answers, &Diagrams::new(), &Snippets::new()).unwrap();
        let pdf = Exporter::new().export(&prepared, &Template::default(), Standard::PdfA).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
    }

    #[::core::prelude::v1::test]
    fn layout_blocks_export_their_children_as_the_typst_call_body() {
        let mut graph = Graph::default();
        let page = NodeId::generate();
        let mut node = Node::page("Layouts", None);
        let add = |graph: &mut Graph, parent: NodeId, content: &str| {
            let id = NodeId::generate();
            graph.nodes.insert(id, Node::block(parent, content));
            id
        };
        let columns = add(&mut graph, page, "#columns(2)");
        let grid = add(&mut graph, page, "#grid(columns: 3, gutter: 1em)");
        node.children = vec![columns, grid];
        let cells: Vec<NodeId> = ["Left", "Right"].iter().map(|text| add(&mut graph, columns, text)).collect();
        graph.nodes.get_mut(&columns).unwrap().children = cells;
        let cells: Vec<NodeId> = ["A", "B", "C", "D"].iter().map(|text| add(&mut graph, grid, text)).collect();
        let under = add(&mut graph, cells[0], "Under A");
        graph.nodes.get_mut(&cells[0]).unwrap().children.push(under);
        graph.nodes.get_mut(&grid).unwrap().children = cells;
        graph.nodes.insert(page, node);
        assert!(document::snippet_sources(&graph, &blocks(&graph, page)).is_empty(), "layouts are not sandbox snippets");
        let prepared = Prepared::without_images(&graph, &[(page, 0)], &Answers::new(), &Diagrams::new(), &Snippets::new()).unwrap();
        let source = &prepared.document.source;
        assert!(source.contains("#columns(2)[\n#\"Left\"\n\n#colbreak()\n\n#\"Right\"\n\n]"), "{source}");
        assert!(source.contains("#grid(columns: 3, gutter: 1em, [\n#\"A\"\n\n#nested(1)["), "{source}");
        assert!(source.contains("[\n#\"D\"\n\n])"), "{source}");
        let pdf = Exporter::new().export(&prepared, &Template::default(), Standard::Pdf).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
    }

    #[::core::prelude::v1::test]
    fn pages_export_to_pdf() {
        let blobs = Memory::default();
        let (graph, page) = graph(&blobs);
        let pdf = export_page(&graph, page, &blobs, Standard::Pdf, &Template::default(), &Diagrams::new()).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(!contains(&pdf, b"pdfaid:part"));
    }

    #[::core::prelude::v1::test]
    fn pdf_a_exports_declare_part_two_level_b() {
        let blobs = Memory::default();
        let (graph, page) = graph(&blobs);
        let pdf = export_page(&graph, page, &blobs, Standard::PdfA, &Template::default(), &Diagrams::new()).unwrap();
        assert!(contains(&pdf, b"<pdfaid:part>2</pdfaid:part>"));
        assert!(contains(&pdf, b"<pdfaid:conformance>B</pdfaid:conformance>"));
        assert!(contains(&pdf, b"/OutputIntents"));
    }

    #[::core::prelude::v1::test]
    fn blocks_are_paragraphs_with_nested_ones_indented() {
        let blobs = Memory::default();
        let (graph, page) = graph(&blobs);
        let document = document::write(&graph, page).unwrap();
        assert!(!document.source.lines().any(|line| line.trim_start().starts_with("- ")));
        assert!(document.source.contains("#nested(1)[\n#\"Nested \"#strong(\"child\")"));
        assert!(
            document.source.contains("#show: template.with(title: \"Typst \\\"Export\\\" #1\", properties: ((\"status\", \"draft\"), ))")
        );
    }

    #[::core::prelude::v1::test]
    fn brackets_in_nested_formulas_stay_inside_them() {
        let mut graph = Graph::default();
        let page = NodeId::generate();
        let mut node = Node::page("Brackets", None);
        let parent = NodeId::generate();
        let child = NodeId::generate();
        graph.nodes.insert(parent, Node::block(page, "Intervals"));
        graph.nodes.insert(child, Node::block(parent, "Half-open $[a, b)$ and $]a, b]$ and $x]$ end."));
        graph.nodes.get_mut(&parent).unwrap().children.push(child);
        node.children.push(parent);
        graph.nodes.insert(page, node);
        let pdf = export_page(&graph, page, &Memory::default(), Standard::Pdf, &Template::default(), &Diagrams::new()).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
    }

    #[::core::prelude::v1::test]
    fn templates_style_the_page_and_replace_helpers() {
        let blobs = Memory::default();
        let (graph, page) = graph(&blobs);
        let template = Template::from_source(
            "#let tag(body) = text(fill: red, body)\n#let template(title: none, properties: (), body) = { set page(paper: \"us-letter\"); heading(title); body }\n",
        );
        let pdf = export_page(&graph, page, &blobs, Standard::Pdf, &template, &Diagrams::new()).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        // US Letter Is 612 by 792 Points, A4 595 by 842.
        assert!(contains(&pdf, b"612 792"));
    }

    #[::core::prelude::v1::test]
    fn the_example_template_exports() {
        let blobs = Memory::default();
        let (graph, page) = graph(&blobs);
        let template = Template::from_source(include_str!("../../../docs/templates/example.typ"));
        let pdf = export_page(&graph, page, &blobs, Standard::PdfA, &template, &Diagrams::new()).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
    }

    #[::core::prelude::v1::test]
    fn template_errors_name_the_template_file_and_line() {
        let blobs = Memory::default();
        let (graph, page) = graph(&blobs);
        let template = Template::from_source("#let template(title: none, properties: (), body) = body\n#let broken = (\n");
        let error = export_page(&graph, page, &blobs, Standard::Pdf, &template, &Diagrams::new()).unwrap_err();
        let Error::Typst(message) = error else { panic!("{error}") };
        assert!(message.contains("template.typ:"), "{message}");
    }

    #[::core::prelude::v1::test]
    fn a_missing_page_is_an_error() {
        let blobs = Memory::default();
        let result = export_page(&Graph::default(), NodeId::generate(), &blobs, Standard::Pdf, &Template::default(), &Diagrams::new());
        assert!(matches!(result, Err(Error::NoPage)));
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|window| window == needle)
    }
}

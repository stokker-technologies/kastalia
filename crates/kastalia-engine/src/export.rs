/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Exporting pages to PDF, PDF/A-2b, Markdown or a website, the one way the app's window, the command
//! line, the SDKs and agents all do it. An [`Exporter`] belongs to a [`Host`]; it reads the graph through the
//! host's queue in short jobs and does the slow work, drawing diagrams, checking snippets and
//! typesetting, on the caller's thread, so the graph's owner never waits for it.
//!
//! D2 and Typst code never run in the calling process: this program's own executable is started again
//! as their worker, so its `main` calls [`worker`] before anything else. Only formulas without code are
//! set in process, as the app does.
//!
//! A website holds the pages the graph makes public (see [`kastalia_domain::website`]), whoever asks
//! for whichever pages.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

// Third Party Imports
use kastalia_blobs::BlobStore;
use kastalia_diagram::Theme;
use kastalia_domain::layout::EXPORT_TEMPLATE;
use kastalia_domain::markup::BlockType;
use kastalia_domain::namespace::Hierarchy;
use kastalia_domain::reading::{self, Answers};
use kastalia_export::website::{self, Figures, Picture};
use kastalia_export::{Diagram, Diagrams, Prepared, Snippets, Standard, document, markdown};
use kastalia_math::snippet::{Job, Request as Snippet};
use kastalia_math::{Outline, Typesetter};
use kastalia_protocol::export::{WEBSITE_FILES, Writer};
use kastalia_typst::Project;

// Local Imports
use crate::error::{Error, Result};
use crate::graph::Graph;
use crate::host::{Access, Host, Outcome};
use crate::model::NodeId;

/* === Constants === */

/// The text size snippets are checked at, the app's own.
const TEXT_SIZE: f32 = 15.;

/// How often the Typst files are read again when they change while they are being read.
const ATTEMPTS: usize = 5;

/// How many queries are answered in one turn on the graph's queue.
const QUERIES: usize = 8;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What exports are made with: the person's own Typst files and the workers' caches. Cloning
/// shares the caches.
#[derive(Clone)]
pub struct Exporter {
    user: Option<PathBuf>,
    diagrams: Arc<kastalia_diagram::Diagrams>,
    snippets: Arc<kastalia_math::snippet::Snippets>,
}

/// What to export.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// The pages; none exports every page, journals included.
    pub pages: Vec<NodeId>,

    /// Also export the pages filed under each of them.
    pub child_pages: bool,

    pub format: Format,

    /// What a website is called; the name of the graph's folder when empty.
    pub title: String,
}

/// Exported pages, ready to write to disk or send to a caller.
pub struct Export {
    /// Whether the result is a folder of files; otherwise it is one document, first in the list,
    /// with any attached files it links to in a folder beside it.
    pub folder: bool,

    /// The exported page's title, or how many pages there are.
    pub title: String,

    pub pages: usize,

    /// What does not show as it does in the app, as sentences.
    pub problems: Vec<String>,

    files: Vec<(PathBuf, Content)>,
    blobs: Arc<dyn BlobStore>,
}

/// Every block an export shows, and what its queries found.
struct Shown {
    blocks: Vec<NodeId>,
    answers: Answers,

    /// The queries that have no answer, which show as their source.
    unanswered: HashSet<NodeId>,
}

/* === Enums === */

/// The kind of files an export writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Pdf,

    /// PDF/A-2b, for archiving.
    PdfA,

    /// Markdown that Logseq and Obsidian open, with attached files.
    Markdown,

    /// A folder of HTML files with the public pages, for any web host.
    Website,
}

/// One file's bytes, or the attached file to copy.
enum Content {
    Bytes(Vec<u8>),
    Blob(String),
}

/// What a graph's Typst files are read from.
enum Source {
    /// A graph in memory, which has none.
    None,

    /// The folders as they are, for a graph open read-only.
    Folders(PathBuf),

    /// The folder reconciled with the graph, which may hold files the folder does not have yet.
    Pass(Box<kastalia_runtime::project::Task>),
}

/* === Traits === */

/* === Implementations === */

impl Exporter {
    /// Exports with the Typst files beside the settings in `config` and starts workers from
    /// `program`, which must call [`worker`] first in its `main`. Drawn diagrams stay in `cache`.
    pub fn new(program: &Path, config: Option<&Path>, cache: Option<PathBuf>) -> Self {
        Self::sharing(
            config,
            Arc::new(kastalia_diagram::Diagrams::new(program, cache)),
            Arc::new(kastalia_math::snippet::Snippets::new(program)),
        )
    }

    /// Like [`Exporter::new`], with workers and caches the app already has.
    pub fn sharing(
        config: Option<&Path>, diagrams: Arc<kastalia_diagram::Diagrams>, snippets: Arc<kastalia_math::snippet::Snippets>,
    ) -> Self {
        Self {
            user: config.map(|config| kastalia_typst::user_folder(&config.join("settings.toml"))),
            diagrams,
            snippets,
        }
    }

    /// Exports pages of the graph behind `host`, read as `principal`. Blocks its thread while the
    /// workers run, so call it off the UI thread and off the async threads.
    pub async fn export(&self, host: &Host, principal: &str, request: Request) -> Result<Export> {
        let Request { pages, child_pages, format, title: name } = request;
        let public = format == Format::Website;
        let (pages, private) = read(host, principal, move |graph| chosen(graph, &pages, child_pages, public)).await??;
        match format {
            Format::Pdf => self.pdf(host, principal, pages, Standard::Pdf).await,
            Format::PdfA => self.pdf(host, principal, pages, Standard::PdfA).await,
            Format::Markdown => {
                read(host, principal, move |graph| {
                    let ids: Vec<NodeId> = pages.iter().map(|(page, _)| *page).collect();
                    let bundle = graph.model(|model| match ids.as_slice() {
                        [page] => markdown::page(model, *page, "page.md"),
                        ids => markdown::folder(model, ids),
                    });
                    let bundle = bundle.map_err(failed)?;
                    let texts = bundle.files.into_iter().map(|(path, text)| (path, Content::Bytes(text.into_bytes())));
                    let assets = bundle.assets.into_iter().map(|(path, hash)| (path, Content::Blob(hash)));
                    Ok(Export {
                        folder: ids.len() != 1,
                        title: title(graph, &ids),
                        pages: ids.len(),
                        problems: Vec::new(),
                        files: texts.chain(assets).collect(),
                        blobs: graph.blob_store(),
                    })
                })
                .await?
            }
            Format::Website => self.website(host, principal, pages, private, name).await,
        }
    }

    /// Draws the figures, then writes the site from the graph. `private` of the pages asked for by
    /// name are not public.
    async fn website(&self, host: &Host, principal: &str, pages: Vec<(NodeId, usize)>, private: usize, name: String) -> Result<Export> {
        let project = self.project(host, principal).await?;
        let ids: Vec<NodeId> = pages.iter().map(|(page, _)| *page).collect();
        let Shown { blocks, answers, unanswered } = shown(host, principal, &ids, Some(ids.iter().copied().collect())).await?;
        let (diagrams, snippets, formulas) = read(host, principal, move |graph| {
            graph.model(|model| {
                let snippets = document::snippet_sources(model, &blocks);
                (document::diagram_sources(model, &blocks), snippets, website::formula_sources(model, &blocks))
            })
        })
        .await?;
        let (diagrams, undrawn) = self.draw(&diagrams);
        // The Sources Are Distinct, So Each One Missing Did Not Typeset.
        let asked = snippets.len() + formulas.len();
        let snippets = self.pictures(&project, snippets);
        let formulas = outlines(formulas);
        let unset = asked - snippets.len() - formulas.len();
        let figures = Figures {
            answers,
            bibliography: project.bibliography().clone(),
            diagrams,
            formulas,
            snippets,
        };
        let mut export = read(host, principal, move |graph| {
            let folder = graph.path().and_then(|path| path.parent()?.file_name()).map(|name| name.to_string_lossy().into_owned());
            let name = if name.trim().is_empty() { folder.unwrap_or_else(|| "Notes".to_owned()) } else { name };
            let site = graph.model(|model| website::folder(model, &pages, &name, &figures)).map_err(failed)?;
            let written = site.files.into_iter().map(|(path, bytes)| (path, Content::Bytes(bytes)));
            let assets = site.assets.into_iter().map(|(path, hash)| (path, Content::Blob(hash)));
            Ok::<_, Error>(Export {
                folder: true,
                title: title(graph, &ids),
                pages: ids.len(),
                problems: site.problems,
                files: written.chain(assets).collect(),
                blobs: graph.blob_store(),
            })
        })
        .await??;
        // Written Last, So It Only Names Files That Are There.
        let list: String = export.files.iter().map(|(path, _)| slashed(path) + "\n").collect();
        export.files.push((PathBuf::from(WEBSITE_FILES), Content::Bytes(list.into_bytes())));
        let private = match private {
            0 => None,
            1 => Some("One page is not public and was left out.".to_owned()),
            count => Some(format!("{count} pages are not public and were left out.")),
        };
        let undrawn = match undrawn {
            0 => None,
            1 => Some("One diagram could not be drawn and shows as its source.".to_owned()),
            count => Some(format!("{count} diagrams could not be drawn and show as their source.")),
        };
        let unset = match unset {
            0 => None,
            1 => Some("One formula or Typst snippet does not typeset and shows as its source.".to_owned()),
            count => Some(format!("{count} formulas or Typst snippets do not typeset and show as their source.")),
        };
        let unanswered = match unanswered.len() {
            0 => None,
            1 => Some("One query could not be answered and shows as its source.".to_owned()),
            count => Some(format!("{count} queries could not be answered and show as their source.")),
        };
        export.problems.splice(0..0, private.into_iter().chain(unanswered).chain(undrawn).chain(unset));
        Ok(export)
    }

    /// Draws the diagrams and checks the snippets in the workers, then writes the document from the
    /// graph and typesets it in a worker of its own.
    async fn pdf(&self, host: &Host, principal: &str, pages: Vec<(NodeId, usize)>, standard: Standard) -> Result<Export> {
        // The Files as They Are Now, So Snippets Are Checked With What the PDF Is Set With.
        let project = self.project(host, principal).await?;
        let ids: Vec<NodeId> = pages.iter().map(|(page, _)| *page).collect();
        let Shown { blocks, answers, unanswered } = shown(host, principal, &ids, None).await?;
        let (diagrams, snippets, template) = read(host, principal, {
            let ids = ids.clone();
            move |graph| {
                graph.model(|model| {
                    // The First Page's Own Choice Sets the Whole Document.
                    let template = ids.first().and_then(|page| model.node(*page)?.properties.get(EXPORT_TEMPLATE));
                    let template = template.map(|property| property.value.trim().to_owned()).filter(|name| !name.is_empty());
                    (document::diagram_sources(model, &blocks), document::snippet_sources(model, &blocks), template)
                })
            }
        })
        .await?;
        let (diagrams, undrawn) = self.draw(&diagrams);
        let asked = snippets.len();
        let snippets = self.check(&project, snippets);
        // The Sources Are Distinct, So Each One Missing Did Not Typeset.
        let unset = asked - snippets.len();
        // Only the Document Is Written From the Graph; Its Images Are Read Here.
        let count = pages.len();
        let (prepared, title, blobs) = read(host, principal, move |graph| {
            let prepared = graph.model(|model| Prepared::without_images(model, &pages, &answers, &diagrams, &snippets));
            prepared.map(|prepared| (prepared, title(graph, &ids), graph.blob_store())).map_err(failed)
        })
        .await??;
        let prepared = prepared.read_images(blobs.as_ref());
        let pdf = kastalia_export::Exporter::new()
            .export_project_with_report(&prepared, &project, template.as_deref(), standard)
            .map_err(failed)?;
        let undrawn = match undrawn {
            0 => None,
            1 => Some("One diagram could not be drawn and is printed as its source.".to_owned()),
            count => Some(format!("{count} diagrams could not be drawn and are printed as their source.")),
        };
        let unset = match unset {
            0 => None,
            1 => Some("One Typst snippet does not typeset and is printed as its source.".to_owned()),
            count => Some(format!("{count} Typst snippets do not typeset and are printed as their source.")),
        };
        let unanswered = match unanswered.len() {
            0 => None,
            1 => Some("One query could not be answered and is printed as its source.".to_owned()),
            count => Some(format!("{count} queries could not be answered and are printed as their source.")),
        };
        Ok(Export {
            folder: false,
            title,
            pages: count,
            problems: unanswered.into_iter().chain(undrawn).chain(unset).chain(pdf.problems).collect(),
            files: vec![(PathBuf::from("page.pdf"), Content::Bytes(pdf.bytes))],
            blobs,
        })
    }

    /// The Typst files to typeset with: the person's own under the graph's. A file still on its way
    /// may be the template, and a PDF must not quietly lose it, so that is an error.
    async fn project(&self, host: &Host, principal: &str) -> Result<Project> {
        let Some(user) = &self.user else { return Ok(Project::default()) };
        for _ in 0..ATTEMPTS {
            let source = read(host, principal, {
                let user = user.clone();
                move |graph| graph.typst_source(&user)
            })
            .await??;
            let task = match source {
                Source::None => return Ok(Project::default()),
                Source::Folders(folder) => return Project::load(user, &folder).map_err(failed),
                Source::Pass(task) => task,
            };
            let prepared = task.run()?;
            let done = read(host, principal, move |graph| graph.workspace_mut()?.commit_project(prepared).map_err(Error::from)).await??;
            match done {
                Some((report, _)) if !report.pending.is_empty() => {
                    let names = report.pending.into_keys().collect::<Vec<_>>().join(", ");
                    return Err(Error::Export(format!("these Typst files have not arrived yet: {names}. Try again in a moment.")));
                }
                Some((_, project)) => return Ok(project),
                // The Graph or the Files Moved During the Pass, So It Starts Over.
                None => {}
            }
        }
        Err(Error::Export("the graph's Typst files keep changing. Try again in a moment.".into()))
    }

    /// Draws each D2 source through the workers for print, with labels outlined, one worker per
    /// core; a source that does not draw is left out, to be printed as code, and counted.
    fn draw(&self, sources: &[String]) -> (Diagrams, usize) {
        let theme = Theme::print();
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let drawn: Vec<_> = std::thread::scope(|scope| {
            let lanes: Vec<_> = (0..cores.min(sources.len()))
                .map(|lane| {
                    let theme = &theme;
                    scope.spawn(move || {
                        let lane = sources.iter().skip(lane).step_by(cores);
                        let draw = |source: &String| self.diagrams.svg(source, theme).and_then(|svg| kastalia_diagram::outlined(&svg));
                        lane.map(|source| (source, draw(source))).collect::<Vec<_>>()
                    })
                })
                .collect();
            lanes.into_iter().flat_map(|lane| lane.join().unwrap_or_default()).collect()
        });
        let mut diagrams = Diagrams::new();
        for (source, result) in drawn {
            match result {
                Ok((svg, width)) => {
                    diagrams.insert(source.clone(), Diagram { svg, width });
                }
                Err(error) => tracing::warn!(%error, "cannot draw a diagram for export"),
            }
        }
        // The Sources Are Distinct, So Any Not Drawn Failed, Including Those of a Lane That Panicked.
        let undrawn = sources.len() - diagrams.len();
        (diagrams, undrawn)
    }

    /// The Typst snippets among `sources` that typeset in the sandbox within its limits, so the
    /// export may run them; the rest print as their source.
    fn check(&self, project: &Project, sources: Vec<String>) -> Snippets {
        sources
            .into_iter()
            .filter(|source| {
                let request = Snippet {
                    source: source.clone(),
                    size: TEXT_SIZE,
                    scale: 1.,
                    ink: [0, 0, 0, 255],
                };
                self.snippet(project, &request).is_ok()
            })
            .collect()
    }

    /// The Typst snippets among `sources` that typeset, as images for a website's two themes.
    fn pictures(&self, project: &Project, sources: Vec<String>) -> HashMap<String, Picture> {
        let picture = |source: &str| {
            let [light, dark] = website::INKS.map(|ink| {
                let request = Snippet {
                    source: source.to_owned(),
                    size: website::TEXT_SIZE,
                    scale: website::SCALE,
                    ink,
                };
                self.snippet(project, &request)
            });
            Picture::new(light.as_ref().as_ref().ok()?, dark.as_ref().as_ref().ok()?)
        };
        sources.into_iter().filter_map(|source| picture(&source).map(|picture| (source, picture))).collect()
    }

    /// Typesets a snippet with the graph's files in the sandbox.
    fn snippet(&self, project: &Project, request: &Snippet) -> Arc<kastalia_math::Result<kastalia_math::snippet::Snippet>> {
        self.snippets.get(if project.files().is_empty() { Job::from(request) } else { request.with_project(project) })
    }
}

impl Export {
    /// Each file's path, with `/` between folders, and its bytes, read as it is asked for.
    pub fn into_files(self) -> impl Iterator<Item = Result<(String, Vec<u8>)>> {
        let blobs = self.blobs;
        self.files.into_iter().map(move |(path, content)| {
            let bytes = match content {
                Content::Bytes(bytes) => bytes,
                Content::Blob(hash) => blobs.get(&hash)?,
            };
            Ok((slashed(&path), bytes))
        })
    }

    /// Writes the export to `target`: the document itself, its attached files beside it, or a folder.
    pub fn write(self, target: &Path) -> Result<()> {
        let mut writer = Writer::new(target, self.folder);
        for file in self.into_files() {
            let (path, bytes) = file?;
            writer.write(&path, &bytes).map_err(failed)?;
        }
        writer.finish().map_err(failed)
    }
}

impl Host {
    /// Exports pages of the graph; see [`Exporter::export`].
    pub async fn export(&self, principal: &str, request: Request) -> Result<Export> {
        let Some(exporter) = self.exporter() else {
            return Err(Error::Export("this server cannot export pages".into()));
        };
        exporter.export(self, principal, request).await
    }
}

impl Graph<'_> {
    /// Where this graph's Typst files come from. A pass over a workspace only brings the folder up
    /// to date with the graph; it never puts a file from the folder into the graph.
    fn typst_source(&mut self, user: &Path) -> Result<Source> {
        let Some(database) = self.path().map(Path::to_path_buf) else { return Ok(Source::None) };
        if self.is_read_only() {
            return Ok(Source::Folders(kastalia_typst::folder_for(&database)));
        }
        Ok(Source::Pass(Box::new(self.workspace_mut()?.prepare_project(user, true)?)))
    }
}

/* === Public Functions === */

/// Runs this process as a D2 or Typst worker when it was started as one, and returns its exit code.
/// Call it first in `main`, with `kastalia_worker::Limited` as the global allocator, which is
/// what bounds the memory a Typst worker may take.
pub fn worker() -> Option<ExitCode> {
    let flag = std::env::args_os().nth(1);
    if flag.as_ref().is_some_and(|flag| flag == kastalia_diagram::WORKER_FLAG) {
        return Some(kastalia_diagram::serve());
    }
    if flag.is_some_and(|flag| flag == kastalia_math::snippet::WORKER_FLAG) {
        return Some(kastalia_math::snippet::serve());
    }
    kastalia_export::worker::dispatch()
}

/* === Private Functions === */

/// Runs `call` on the graph behind `host`, or says why it did not run.
async fn read<R, F>(host: &Host, principal: &str, call: F) -> Result<R>
where
    R: Send + 'static,
    F: for<'w> FnOnce(&mut Graph<'w>) -> R + Send + 'static,
{
    // The App's Own Export Reads as the Person, Every Other as Its Caller; Neither Is an Edit.
    match host.run(principal.to_owned(), Access::Read, call).await {
        Some(Outcome::Ran(result)) => Ok(result),
        Some(Outcome::Declined) => Err(Error::Export("the graph refused to be read".into())),
        None => Err(Error::Export("the graph was closed meanwhile".into())),
    }
}

/// Everything `pages` show, with their queries answered: of other pages only the `public` ones, when
/// given. What a query finds may hold queries of its own, so this asks until there is no new one.
async fn shown(host: &Host, principal: &str, pages: &[NodeId], public: Option<HashSet<NodeId>>) -> Result<Shown> {
    let mut answers = Answers::new();
    let mut unanswered = HashSet::new();
    loop {
        let (pages, public) = (pages.to_vec(), public.clone());
        let blocks;
        let asked: Vec<NodeId>;
        (answers, blocks, asked) = read(host, principal, move |graph| {
            graph.model(|model| {
                let seen = |page| public.as_ref().is_none_or(|public| public.contains(&page));
                let blocks = reading::reached(model, &pages, &answers, &seen);
                let query =
                    |block: &&NodeId| model.node(**block).is_some_and(|node| matches!(BlockType::of(&node.content), BlockType::Query(_)));
                let asked = blocks.iter().filter(query).copied().collect();
                (answers, blocks, asked)
            })
        })
        .await?;
        let asked: Vec<NodeId> = asked.into_iter().filter(|block| !answers.contains_key(block) && !unanswered.contains(block)).collect();
        if asked.is_empty() {
            return Ok(Shown { blocks, answers, unanswered });
        }
        for some in asked.chunks(QUERIES) {
            let some = some.to_vec();
            let found =
                read(host, principal, move |graph| some.into_iter().map(|block| (block, graph.answer(block).ok())).collect::<Vec<_>>());
            for (block, answer) in found.await? {
                match answer {
                    Some(answer) => _ = answers.insert(block, answer),
                    None => _ = unanswered.insert(block),
                }
            }
        }
    }
}

/// The formulas among `sources` that typeset, as SVG in the text's own colour.
fn outlines(sources: Vec<String>) -> HashMap<String, Outline> {
    if sources.is_empty() {
        return HashMap::new();
    }
    let typesetter = Typesetter::new();
    let outline = |source: String| typesetter.outline(&source, website::TEXT_SIZE).ok().map(|outline| (source, outline));
    sources.into_iter().filter_map(outline).collect()
}

/// The pages to export with their depths: the ones asked for, or all. With `public`, only those the
/// graph makes public, and how many of `pages` are not.
fn chosen(graph: &mut Graph<'_>, pages: &[NodeId], child_pages: bool, public: bool) -> Result<(Vec<(NodeId, usize)>, usize)> {
    graph.refresh()?;
    graph.model(|model| {
        let hierarchy = model.hierarchy();
        let mut journals: Vec<(u32, NodeId)> =
            model.pages().into_iter().filter_map(|page| Some((model.node(page)?.journal?, page))).collect();
        journals.sort_unstable();
        let journals: Vec<NodeId> = journals.into_iter().map(|(_, page)| page).collect();
        let picked: HashSet<NodeId> = if pages.is_empty() {
            hierarchy.rows(|_| true).into_iter().map(|(page, _)| page).chain(journals.iter().copied()).collect()
        } else {
            for page in pages {
                if model.node(*page).is_none_or(|node| node.kind != kastalia_domain::Kind::Page) || model.is_project(*page) {
                    return Err(Error::Missing { kind: "page", id: *page });
                }
            }
            match child_pages {
                true => pages.iter().flat_map(|page| branch(&hierarchy, *page)).collect(),
                false => pages.iter().copied().collect(),
            }
        };
        if picked.is_empty() {
            return Err(Error::Export("the graph has no pages to export".into()));
        }
        let shown: HashSet<NodeId> = picked.into_iter().filter(|page| !public || model.is_public(*page)).collect();
        if shown.is_empty() {
            return Err(Error::Export(
                "none of these pages is public. Make pages public in the app, from a page's menu or for the whole graph in \
                 Settings > Graphs."
                    .into(),
            ));
        }
        let private = pages.iter().collect::<HashSet<_>>().into_iter().filter(|page| !shown.contains(page)).count();
        Ok((ordered(&hierarchy, &journals, &shown), private))
    })
}

/// `page` and every page filed under it, `page` first.
pub fn branch(hierarchy: &Hierarchy, page: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![page];
    while let Some(next) = stack.pop() {
        if seen.insert(next) {
            out.push(next);
            stack.extend(hierarchy.children_of(next).iter().rev());
        }
    }
    out
}

/// The `picked` pages in tree order, then the picked `journals`, each with the number of picked
/// pages above it in the tree: 0 for a page whose parent is not exported.
fn ordered(hierarchy: &Hierarchy, journals: &[NodeId], picked: &HashSet<NodeId>) -> Vec<(NodeId, usize)> {
    let mut out = Vec::new();
    // Each Entry Carries How Many Picked Pages Sit Above It.
    let mut stack: Vec<(NodeId, usize)> = hierarchy.roots.iter().rev().map(|root| (*root, 0)).collect();
    let mut seen = HashSet::new();
    while let Some((page, above)) = stack.pop() {
        if !seen.insert(page) {
            continue;
        }
        let chosen = picked.contains(&page);
        if chosen {
            out.push((page, above));
        }
        let below = above + usize::from(chosen);
        stack.extend(hierarchy.children_of(page).iter().rev().map(|child| (*child, below)));
    }
    out.extend(journals.iter().filter(|journal| picked.contains(journal)).map(|journal| (*journal, 0)));
    out
}

/// What an export of `pages` is called: the page's title, or how many there are.
fn title(graph: &Graph<'_>, pages: &[NodeId]) -> String {
    match pages {
        [page] => graph.model(|model| model.display_title(*page)),
        pages => format!("{} pages", pages.len()),
    }
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::Export(error.to_string())
}

/// `path` with `/` between folders on every platform.
fn slashed(path: &Path) -> String {
    let parts = path.components().filter_map(|part| match part {
        Component::Normal(part) => Some(part.to_string_lossy()),
        _ => None,
    });
    parts.collect::<Vec<_>>().join("/")
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_domain::{Graph as Model, Node, namespace};

    #[test]
    fn exports_follow_the_tree_with_journals_last() {
        let mut model = Model::default();
        let ids = [(); 6].map(|_| NodeId::generate());
        let [projects, acme, q1, beta, rust, journal] = ids;
        for (id, title, parent) in [
            (projects, "Projects", None),
            (acme, "Acme", Some(projects)),
            (q1, "Q1", Some(acme)),
            (beta, "Beta", Some(projects)),
            (rust, "Rust", None),
        ] {
            let mut node = Node::page(title, None);
            if let Some(parent) = parent {
                node.properties.insert(namespace::PARENT.into(), namespace::parent_property(parent));
            }
            model.nodes.insert(id, node);
        }
        model.nodes.insert(journal, Node::page("Dec 13th, 2026", Some(20_261_213)));
        let hierarchy = model.hierarchy();
        assert_eq!(branch(&hierarchy, acme), [acme, q1]);
        let export = |picked: &[NodeId]| ordered(&hierarchy, &[journal], &picked.iter().copied().collect());
        assert_eq!(export(&[q1, acme]), [(acme, 0), (q1, 1)]);
        assert_eq!(export(&ids), [(projects, 0), (acme, 1), (q1, 2), (beta, 1), (rust, 0), (journal, 0)]);
        assert_eq!(export(&[projects, q1]), [(projects, 0), (q1, 1)], "a page left out leaves no gap in the depths");
    }
}

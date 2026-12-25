/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The neutral outline an importer reads into, and how it becomes edits: one checked `ImportPage`
// per page, with ids derived from the source so importing the same graph again adds only what is new.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};

// Third Party Imports

// Local Imports
use crate::error::Result;
use kastalia_domain::{Entry, File, Graph, ImportPage, ImportedBlock, NewPage, NodeId, order};
use kastalia_runtime::Workspace;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// A graph read from another tool.
#[derive(Clone, Debug, Default)]
pub struct Outline {
    pub pages: Vec<Page>,

    /// What the reader could not carry over, by kind, with how often it occurred.
    pub skipped: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    /// The page's id in its source, stable across reads.
    pub source: String,
    pub title: String,
    pub journal: Option<u32>,
    pub properties: Vec<Entry>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, Default)]
pub struct Block {
    /// The block's id in its source, stable across reads.
    pub source: String,
    pub content: String,
    pub collapsed: bool,
    pub properties: Vec<Entry>,
    pub children: Vec<Block>,

    /// Files on disk to attach to the block, such as the images it embedded.
    pub files: Vec<PathBuf>,
}

/// What an import did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Pages the import created.
    pub created: usize,

    /// Existing pages the import added blocks to, such as a journal day that was already open.
    pub merged: usize,

    /// Blocks the import added.
    pub blocks: usize,

    /// Blocks an earlier import already brought in, or that were deleted here since.
    pub unchanged: usize,

    /// Files the import attached to blocks.
    pub files: usize,

    pub skipped: BTreeMap<String, usize>,
}

/// An outline on its way into a workspace: page by page, then file by file, so whoever runs it can
/// do other things in between. Reading the outline and storing the files need no workspace.
///
/// Each page is one edit. Ids derive from the graph, the origin and each source id, and a journal day
/// uses the id the workspace gives that day, so importing again adds only new blocks and a journal day
/// that is already open gains the imported blocks.
///
/// A page whose title is taken receives the blocks; a block deleted here after an earlier import is not
/// brought back. A page the workspace refuses is counted in the report's skipped kinds.
pub struct Import {
    graph_id: NodeId,
    origin: String,
    pages: std::vec::IntoIter<Page>,
    total: usize,
    sources: HashMap<u128, NodeId>,

    /// The files still to attach, each with its block.
    files: VecDeque<(NodeId, PathBuf)>,
    report: Report,
}

/// Builds one page's edit.
struct Plan<'a> {
    graph: &'a Graph,
    graph_id: NodeId,
    origin: &'a str,
    blocks: Vec<ImportedBlock>,
    last: HashMap<NodeId, Option<String>>,
    unchanged: usize,

    /// The ids imported blocks get, by the UUID their source gave them, for `((uuid))` references.
    sources: &'a HashMap<u128, NodeId>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Report {
    /// One plain sentence for people.
    pub fn summary(&self) -> String {
        let mut text = format!("Imported {} blocks into {} new and {} existing pages.", self.blocks, self.created, self.merged);
        if self.files > 0 {
            text.push_str(&format!(" Attached {} files.", self.files));
        }
        if self.unchanged > 0 {
            text.push_str(&format!(" {} blocks were already here.", self.unchanged));
        }
        if !self.skipped.is_empty() {
            let skipped: Vec<String> = self.skipped.iter().map(|(kind, count)| format!("{kind} ({count})")).collect();
            text.push_str(&format!(" Not imported: {}.", skipped.join(", ")));
        }
        text
    }
}

impl Import {
    pub fn new(graph_id: NodeId, origin: &str, outline: Outline) -> Self {
        let mut import = Self {
            graph_id,
            origin: origin.to_owned(),
            total: outline.pages.len(),
            pages: Vec::new().into_iter(),
            sources: HashMap::new(),
            files: VecDeque::new(),
            report: Report {
                skipped: outline.skipped,
                ..Report::default()
            },
        };
        for block in outline.pages.iter().flat_map(|page| &page.blocks) {
            import.note(block);
        }
        import.pages = outline.pages.into_iter();
        import
    }

    /// Notes the files of `block` and its descendants, and the id each one whose source names a UUID
    /// will have, as Logseq gives referenced blocks an `id::` and its database a UUID per block, so
    /// references to it can be rewritten.
    fn note(&mut self, block: &Block) {
        let id = id_of(self.graph_id, &self.origin, &block.source);
        let named = block.source.strip_prefix("id/").unwrap_or(&block.source);
        if let Some(uuid) = NodeId::parse(named.trim()) {
            self.sources.insert(uuid.0, id);
        }
        self.files.extend(block.files.iter().map(|path| (id, path.clone())));
        for child in &block.children {
            self.note(child);
        }
    }

    /// How many pages were added, and how many there are.
    pub fn progress(&self) -> (usize, usize) {
        (self.total - self.pages.len(), self.total)
    }

    /// Adds the next page as one edit; false when there is none left.
    pub fn add_page(&mut self, workspace: &mut Workspace) -> Result<bool> {
        let Some(page) = self.pages.next() else { return Ok(false) };
        let (edit, unchanged) = workspace.read(|graph| plan(graph, self.graph_id, &self.origin, &page, &self.sources));
        self.report.unchanged += unchanged;
        let Some(edit) = edit else { return Ok(true) };
        let (created, blocks) = (edit.create.is_some(), edit.blocks.len());
        match workspace.apply(edit) {
            Ok(()) => {
                self.report.blocks += blocks;
                if created { self.report.created += 1 } else { self.report.merged += 1 }
            }
            Err(kastalia_runtime::Error::Refused(error)) => {
                tracing::warn!(title = %page.title, %error, "import refused a page");
                self.skip("pages Kastalia refused");
            }
            Err(error) => return Err(error.into()),
        }
        Ok(true)
    }

    /// The next file to store and hand to [`Self::attach`], with the block that names it. One whose
    /// block did not come over, or has a file of that name from an earlier import, is passed over.
    pub fn next_file(&mut self, workspace: &Workspace) -> Option<(NodeId, PathBuf)> {
        while let Some((block, path)) = self.files.pop_front() {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let held = workspace.read(|graph| {
                let mut children = graph.node(block)?.children.iter().filter_map(|child| graph.node(*child));
                Some(children.any(|child| kastalia_domain::file_block::files(child).iter().any(|file| file.name == name)))
            });
            if held == Some(false) {
                return Some((block, path));
            }
        }
        None
    }

    /// Adds the file at `path`, `stored` in the workspace's file store, as a file block under `block`.
    pub fn attach(&mut self, workspace: &mut Workspace, block: NodeId, path: &Path, stored: kastalia_runtime::Result<File>) -> Result<()> {
        match stored.and_then(|file| workspace.add_stored(block, vec![file])) {
            Ok(_) => self.report.files += 1,
            Err(kastalia_runtime::Error::Refused(error)) => {
                tracing::warn!(path = %path.display(), %error, "import could not attach a file");
                self.skip("files Kastalia refused");
            }
            Err(kastalia_runtime::Error::Blob(error)) => {
                tracing::warn!(path = %path.display(), %error, "import could not read a file");
                self.skip("files that could not be read");
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    /// Files the pages under their parents and labels what the imported blocks reference.
    pub fn finish(self, workspace: &mut Workspace) -> Result<Report> {
        // Namespaced Titles Come Over Flat; Filing Them Under Their Parents Is One More Undoable Step.
        workspace.arrange_namespaces()?;
        // Blocks Come Over Referencing Each Other by Id; Giving Them Labels Is One More Undoable Step.
        workspace.label_references()?;
        Ok(self.report)
    }

    fn skip(&mut self, kind: &str) {
        *self.report.skipped.entry(kind.into()).or_default() += 1;
    }
}

impl Plan<'_> {
    fn id(&self, source: &str) -> NodeId {
        id_of(self.graph_id, self.origin, source)
    }

    /// The next order key after the children `parent` already has, or was given in this plan.
    fn next(&mut self, parent: NodeId) -> String {
        let graph = self.graph;
        let last = self.last.entry(parent).or_insert_with(|| {
            let children = graph.node(parent).map(|node| node.children.as_slice()).unwrap_or_default();
            children.last().and_then(|child| graph.node(*child)).map(|child| child.order.clone())
        });
        let key = order::between(last.as_deref(), None);
        *last = Some(key.clone());
        key
    }

    /// Adds `block` and its children under `parent`, skipping blocks an earlier import brought in.
    fn add(&mut self, parent: NodeId, block: &Block) {
        let id = self.id(&block.source);
        if self.graph.tombstone(id).is_some() {
            // Deleted Here After an Earlier Import; Bringing It Back Would Undo That.
            self.unchanged += count(block);
            return;
        }
        if self.graph.node(id).is_some() {
            self.unchanged += 1;
        } else {
            let order = self.next(parent);
            self.blocks.push(ImportedBlock {
                id,
                parent,
                order,
                content: relink(&block.content, self.sources),
                collapsed: block.collapsed,
                properties: block.properties.clone(),
            });
        }
        for child in &block.children {
            self.add(id, child);
        }
    }
}

/* === Public Functions === */

/// Adds `outline` to the workspace at once; see [`Import`].
pub fn apply(workspace: &mut Workspace, origin: &str, outline: Outline) -> Result<Report> {
    let blobs = workspace.blob_store();
    let mut import = Import::new(workspace.store().graph_id(), origin, outline);
    while import.add_page(workspace)? {}
    while let Some((block, path)) = import.next_file(workspace) {
        let stored = kastalia_runtime::store_path(blobs.as_ref(), &path, |_| true);
        import.attach(workspace, block, &path, stored)?;
    }
    import.finish(workspace)
}

/* === Private Functions === */

/// The edit that imports `page`, if anything of it is new, and how many of its blocks are already here.
fn plan(graph: &Graph, graph_id: NodeId, origin: &str, page: &Page, sources: &HashMap<u128, NodeId>) -> (Option<ImportPage>, usize) {
    let derived = match page.journal {
        Some(day) => NodeId::derive(graph_id, &format!("journal/{day}")),
        None => id_of(graph_id, origin, &page.source),
    };
    let (target, create) = if graph.node(derived).is_some() {
        (derived, None)
    } else if let Some(existing) = graph.find_titled(&page.title) {
        (existing, None)
    } else if graph.tombstone(derived).is_some() {
        return (None, page.blocks.iter().map(count).sum());
    } else {
        let new = NewPage {
            title: page.title.clone(),
            journal: page.journal,
        };
        (derived, Some(new))
    };
    let mut plan = Plan {
        graph,
        graph_id,
        origin,
        blocks: Vec::new(),
        last: HashMap::new(),
        unchanged: 0,
        sources,
    };
    for block in &page.blocks {
        plan.add(target, block);
    }
    if create.is_none() && plan.blocks.is_empty() {
        return (None, plan.unchanged);
    }
    let properties = if create.is_some() { page.properties.clone() } else { Vec::new() };
    (
        Some(ImportPage {
            page: target,
            create,
            properties,
            blocks: plan.blocks,
        }),
        plan.unchanged,
    )
}

/// The id the block `source` gets in the graph.
fn id_of(graph_id: NodeId, origin: &str, source: &str) -> NodeId {
    NodeId::derive(graph_id, &format!("{origin}/{source}"))
}

/// `content` with each `((uuid))` that names an imported block rewritten to that block's id here;
/// references to blocks the import does not hold stay as written.
pub(crate) fn relink(content: &str, sources: &HashMap<u128, NodeId>) -> String {
    let mut out = content.to_owned();
    for reference in kastalia_domain::markup::block_refs(content).into_iter().rev() {
        if let Some(id) = sources.get(&reference.id.0) {
            out.replace_range(reference.span, &kastalia_domain::markup::id_ref(*id));
        }
    }
    out
}

/// A block and its descendants.
fn count(block: &Block) -> usize {
    1 + block.children.iter().map(count).sum::<usize>()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relinking_a_timestamp_changes_only_the_reference() {
        let (old, new) = (NodeId(17), NodeId(18));
        let source = format!("é #time( 00:42.5 , (({old})) )");
        assert_eq!(relink(&source, &HashMap::from([(old.0, new)])), format!("é #time( 00:42.5 , (({new})) )"));
    }
}

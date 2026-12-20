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
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

// Third Party Imports

// Local Imports
use crate::error::Result;
use kastalia_domain::{Entry, Graph, ImportPage, ImportedBlock, NewPage, NodeId, order};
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

impl Plan<'_> {
    fn id(&self, source: &str) -> NodeId {
        NodeId::derive(self.graph_id, &format!("{}/{source}", self.origin))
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

/// Adds `outline` to the workspace, one edit per page. Ids derive from the graph, `origin` and each
/// source id, and a journal day uses the id the workspace gives that day, so importing again adds only
/// new blocks and a journal day that is already open gains the imported blocks.
///
/// A page whose title is taken receives the blocks; a block deleted here after an earlier import is not
/// brought back. A page the workspace refuses is counted in the report's skipped kinds.
pub fn apply(workspace: &mut Workspace, origin: &str, outline: &Outline) -> Result<Report> {
    let mut report = Report {
        skipped: outline.skipped.clone(),
        ..Report::default()
    };
    let graph_id = workspace.store().graph_id();
    let mut sources = HashMap::new();
    for page in &outline.pages {
        for block in &page.blocks {
            collect_sources(graph_id, origin, block, &mut sources);
        }
    }
    for page in &outline.pages {
        let (edit, unchanged) = workspace.read(|graph| plan(graph, graph_id, origin, page, &sources));
        report.unchanged += unchanged;
        let Some(edit) = edit else { continue };
        let (created, blocks) = (edit.create.is_some(), edit.blocks.len());
        match workspace.apply(edit) {
            Ok(()) => {
                report.blocks += blocks;
                if created { report.created += 1 } else { report.merged += 1 }
            }
            Err(kastalia_runtime::Error::Refused(error)) => {
                tracing::warn!(title = %page.title, %error, "import refused a page");
                *report.skipped.entry("pages Kastalia refused".into()).or_default() += 1;
            }
            Err(error) => return Err(error.into()),
        }
    }
    for page in &outline.pages {
        for block in &page.blocks {
            attach(workspace, graph_id, origin, block, &mut report)?;
        }
    }
    // Namespaced Titles Come Over Flat; Filing Them Under Their Parents Is One More Undoable Step.
    workspace.arrange_namespaces()?;
    // Blocks Come Over Referencing Each Other by Id; Giving Them Labels Is One More Undoable Step.
    workspace.label_references()?;
    Ok(report)
}

/* === Private Functions === */

/// The edit that imports `page`, if anything of it is new, and how many of its blocks are already here.
fn plan(graph: &Graph, graph_id: NodeId, origin: &str, page: &Page, sources: &HashMap<u128, NodeId>) -> (Option<ImportPage>, usize) {
    let derived = match page.journal {
        Some(day) => NodeId::derive(graph_id, &format!("journal/{day}")),
        None => NodeId::derive(graph_id, &format!("{origin}/{}", page.source)),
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

/// Adds the files `block` and its descendants name as file blocks under them, each once: a block
/// that already has a file block of that name, from an earlier import, is left as it is.
fn attach(workspace: &mut Workspace, graph_id: NodeId, origin: &str, block: &Block, report: &mut Report) -> Result<()> {
    let id = NodeId::derive(graph_id, &format!("{origin}/{}", block.source));
    for path in &block.files {
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let held = workspace.read(|graph| {
            graph.node(id).map(|node| {
                node.children
                    .iter()
                    .filter_map(|child| graph.node(*child))
                    .any(|child| kastalia_domain::file_block::file_of(child).is_some_and(|file| file.name == name))
            })
        });
        if held != Some(false) {
            continue;
        }
        match workspace.add_file_paths(id, &[path]) {
            Ok(_) => report.files += 1,
            Err(kastalia_runtime::Error::Refused(error)) => {
                tracing::warn!(path = %path.display(), %error, "import could not attach a file");
                *report.skipped.entry("files Kastalia refused".into()).or_default() += 1;
            }
            Err(kastalia_runtime::Error::Blob(error)) => {
                tracing::warn!(path = %path.display(), %error, "import could not read a file");
                *report.skipped.entry("files that could not be read".into()).or_default() += 1;
            }
            Err(error) => return Err(error.into()),
        }
    }
    for child in &block.children {
        attach(workspace, graph_id, origin, child, report)?;
    }
    Ok(())
}

/// Notes the id each block whose source names a UUID will have, as Logseq gives referenced blocks
/// an `id::` and its database a UUID per block, so references to it can be rewritten.
fn collect_sources(graph_id: NodeId, origin: &str, block: &Block, out: &mut HashMap<u128, NodeId>) {
    let named = block.source.strip_prefix("id/").unwrap_or(&block.source);
    if let Some(uuid) = NodeId::parse(named.trim()) {
        out.insert(uuid.0, NodeId::derive(graph_id, &format!("{origin}/{}", block.source)));
    }
    for child in &block.children {
        collect_sources(graph_id, origin, child, out);
    }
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

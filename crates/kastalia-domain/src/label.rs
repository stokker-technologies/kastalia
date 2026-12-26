/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Block labels. A block that something references carries a short, readable label in its `label`
// property, `acme-kickoff`, and is referenced as Typst references a labelled element: `@acme-kickoff`,
// or embedded with `#embed(<acme-kickoff>)`. The block keeps its stable id underneath; the label is
// made from its first words the first time it is referenced and can be renamed, which rewrites the
// references to it.
//
// `to_labels` converts a graph whose blocks reference each other by id, `((id))` and
// `{{embed ((id))}}`, as Kastalia wrote it before labels: each referenced block gets a label and the
// references are rewritten, in one edit.

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

// Local Imports
use crate::edits::{EditBlock, Relabel, SetProperty};
use crate::graph::{Graph, Kind, Node, NodeId, Property, PropertyKind};
use crate::index::Index;
use crate::markup::{self, InlineKind};

/* === Constants === */

/// The property that holds a block's label.
pub const LABEL: &str = "label";

/// How long a label made from a block's words grows, in characters, before it stops taking words.
const SUGGESTED_LEN: usize = 24;

/* === Public Functions === */

/// The label `node` carries.
pub fn label_of(node: &Node) -> Option<&str> {
    let value = node.properties.get(LABEL)?.value.trim();
    markup::label_name(value).then_some(value)
}

/// The edit that gives `block` the label `name`.
pub fn set(block: NodeId, name: &str) -> SetProperty {
    SetProperty {
        node: block,
        key: LABEL.to_owned(),
        value: Some(Property {
            kind: PropertyKind::Text,
            value: name.to_owned(),
        }),
    }
}

/// A label for a block whose text is `text`, made from its first words, that `taken` does not hold:
/// `ship-the-v2-plan`, then `ship-the-v2-plan-2` and so on.
pub fn suggest(text: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut base = String::new();
    for word in markup::plain(text).split_whitespace() {
        let word: String = word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
        if word.is_empty() {
            continue;
        }
        if !base.is_empty() {
            base.push('-');
        }
        base.push_str(&word);
        if base.chars().count() >= SUGGESTED_LEN {
            break;
        }
    }
    if !markup::label_name(&base) {
        base = "block".to_owned();
    }
    if !taken(&base) {
        return base;
    }
    (2..).map(|number| format!("{base}-{number}")).find(|name| !taken(name)).unwrap_or(base)
}

/// The label `block` goes by, and the edit that gives it one first when it has none: a label made
/// from its words that no block carries and the bibliography does not reserve.
pub fn ensure(graph: &Graph, index: &Index, block: NodeId, reserved: impl Fn(&str) -> bool) -> Option<(String, Option<SetProperty>)> {
    let node = graph.node(block).filter(|node| node.kind == Kind::Block)?;
    if let Some(name) = label_of(node) {
        return Some((name.to_owned(), None));
    }
    let name = suggest(&node.content, |name| index.label_taken(name) || reserved(name));
    Some((name.clone(), Some(set(block, &name))))
}

/// The edit that converts every block that references another by id, as `((id))`,
/// `{{embed ((id))}}` or `#time(…, ((id)))`, to reference it by label, giving each referenced block
/// a label first; page embeds `{{embed [[Page]]}}` become `#embed("Page")`, and an `@name` written
/// before labels were references is escaped so it stays text, when `escape` says the text is from
/// before (an import's is not). `None` when nothing changes. A reference to a block no longer there
/// stays as it is.
pub fn to_labels(graph: &Graph, index: &Index, escape: bool, reserved: impl Fn(&str) -> bool) -> Option<Relabel> {
    let blocks: Vec<NodeId> = graph.pages().into_iter().flat_map(|page| graph.subtree(page).into_iter().skip(1)).collect();
    let mut assigned: BTreeMap<NodeId, String> = BTreeMap::new();
    let mut fresh: HashSet<String> = HashSet::new();
    let mut edit = Relabel { labels: Vec::new(), blocks: Vec::new() };
    let mut label = |target: NodeId, edit: &mut Relabel| -> Option<String> {
        if let Some(name) = assigned.get(&target) {
            return Some(name.clone());
        }
        let node = graph.node(target).filter(|node| node.kind == Kind::Block)?;
        let name = match label_of(node) {
            Some(name) => name.to_owned(),
            None => {
                let name = suggest(&node.content, |name| index.label_taken(name) || reserved(name) || fresh.contains(name));
                fresh.insert(name.clone());
                edit.labels.push(set(target, &name));
                name
            }
        };
        assigned.insert(target, name.clone());
        Some(name)
    };
    // Every Referenced Block Gets Its Label First, So an `@name` Naming One Is Known Not to Be Old Text.
    for &block in &blocks {
        let Some(content) = graph.node(block).map(|node| node.content.as_str()) else { continue };
        for reference in markup::block_refs(content) {
            label(reference.id, &mut edit);
        }
    }
    let known = |name: &str| index.label_taken(name) || reserved(name) || assigned.values().any(|assigned| assigned == name);
    for block in blocks {
        let Some(content) = graph.node(block).map(|node| node.content.as_str()) else { continue };
        if markup::fence(content).is_some() || !content.contains(['(', '{', '@']) {
            continue;
        }
        let mut replacements: Vec<(Range<usize>, String)> = Vec::new();
        for inline in markup::parse(content) {
            if let InlineKind::Label { name, .. } = &inline.kind
                && escape
                && content[inline.source.clone()].starts_with('@')
                && !known(name)
            {
                replacements.push((inline.source.start..inline.source.start, "\\".to_owned()));
            }
        }
        for reference in markup::block_refs(content) {
            let Some(name) = assigned.get(&reference.id).cloned() else { continue };
            let whole = reference.embed.then(|| embed_span(content, reference.span.clone())).flatten();
            match whole {
                Some(span) => replacements.push((span, markup::block_embed(&name))),
                None if content[..reference.span.start].trim_end().ends_with(',') => {
                    replacements.push((reference.span, format!("<{name}>")))
                }
                None => replacements.push((reference.span, markup::block_ref(&name))),
            }
        }
        let mut from = 0;
        while let Some(at) = content[from..].find("{{embed ").map(|at| from + at) {
            if let Some(markup::Embed::Page(title)) = whole_embed(&content[at..]).and_then(|width| markup::embed(&content[at..at + width]))
            {
                let width = whole_embed(&content[at..]).unwrap_or_default();
                replacements.push((at..at + width, markup::page_embed(&title)));
            }
            from = at + 1;
        }
        if replacements.is_empty() {
            continue;
        }
        replacements.sort_by_key(|(range, _)| (range.start, range.end));
        let mut out = String::with_capacity(content.len() + 16);
        let mut last = 0;
        for (range, text) in replacements {
            if range.start < last {
                continue;
            }
            out.push_str(&content[last..range.start]);
            out.push_str(&text);
            last = range.end;
        }
        out.push_str(&content[last..]);
        edit.blocks.push(EditBlock { block, content: out });
    }
    (!edit.labels.is_empty() || !edit.blocks.is_empty()).then_some(edit)
}

/// The edit that renames `block`'s label to `name` and rewrites every reference to it, or `None`
/// when `name` is not a label, another block carries it, or nothing changes.
pub fn rename(graph: &Graph, index: &Index, block: NodeId, name: &str) -> Option<Relabel> {
    let name = name.trim();
    let old = index.label_of(block)?.to_owned();
    if old == name || !markup::label_name(name) || index.label_taken(name) {
        return None;
    }
    let mut edit = Relabel {
        labels: vec![set(block, name)],
        blocks: Vec::new(),
    };
    if index.labelled(&old) == Some(block) {
        let referrers: Vec<NodeId> = index.block_referrers(graph, block).into_iter().flat_map(|(_, blocks)| blocks).collect();
        for referrer in referrers {
            let Some(content) = graph.node(referrer).map(|node| node.content.as_str()) else { continue };
            let mut out = content.to_owned();
            for (_, span) in markup::label_refs(content).into_iter().filter(|(label, _)| *label == old).rev() {
                out.replace_range(span, name);
            }
            if out != content {
                edit.blocks.push(EditBlock { block: referrer, content: out });
            }
        }
    }
    Some(edit)
}

/// Every label of `graph` with the block it names: the lower id where two blocks carry one, as
/// [`Index::labelled`] has it. For one-off work over a graph without an index, such as an export.
pub fn labels(graph: &Graph) -> HashMap<String, NodeId> {
    let mut out: HashMap<String, NodeId> = HashMap::new();
    for (id, node) in &graph.nodes {
        if node.kind != Kind::Block {
            continue;
        }
        if let Some(name) = label_of(node)
            && !graph.is_project(*id)
        {
            let entry = out.entry(name.to_owned()).or_insert(*id);
            *entry = (*entry).min(*id);
        }
    }
    out
}

/// `text` with its references by label written by id, as Logseq writes them: `@name` as `((id))`,
/// `@name[text]` as `[text](((id)))`,
/// `#embed(<name>)` as `{{embed ((id))}}`, `#embed("Page")` as `{{embed [[Page]]}}` and a
/// timestamp's `<name>` as `((id))`. A label `resolve` does not know stays as written.
pub fn to_ids(text: &str, resolve: impl Fn(&str) -> Option<NodeId>) -> String {
    if markup::fence(text).is_some() {
        return text.to_owned();
    }
    let mut replacements: Vec<(Range<usize>, String)> = Vec::new();
    for inline in markup::parse(text) {
        let source = &text[inline.source.clone()];
        match &inline.kind {
            InlineKind::Label { name, custom } => {
                let Some(id) = resolve(name) else { continue };
                let written = match source.starts_with('@') {
                    true if *custom => format!("[{}]({})", inline.text, markup::id_ref(id)),
                    true => markup::id_ref(id),
                    false => format!("{{{{embed {}}}}}", markup::id_ref(id)),
                };
                replacements.push((inline.source.clone(), written));
            }
            InlineKind::Reference { title, .. } if source.starts_with("#embed(") => {
                replacements.push((inline.source.clone(), format!("{{{{embed [[{title}]]}}}}")));
            }
            InlineKind::Timestamp {
                target: Some(markup::Target::Label(name)),
                ..
            } => {
                let (Some(id), Some(open)) = (resolve(name), source.rfind('<')) else { continue };
                let start = inline.source.start + open;
                replacements.push((start..start + name.len() + 2, markup::id_ref(id)));
            }
            _ => {}
        }
    }
    let mut out = text.to_owned();
    for (range, written) in replacements.into_iter().rev() {
        out.replace_range(range, &written);
    }
    out
}

/* === Private Functions === */

/// The bytes of the whole `{{embed …}}` around the reference at `span`.
fn embed_span(text: &str, span: Range<usize>) -> Option<Range<usize>> {
    let start = text[..span.start].rfind("{{embed ")?;
    let end = span.end + text[span.end..].find("}}")? + 2;
    Some(start..end)
}

/// How many bytes the `{{embed …}}` at the start of `text` takes.
fn whole_embed(text: &str) -> Option<usize> {
    Some(text.find("}}")? + 2)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_come_from_the_first_words_and_stay_unique() {
        assert_eq!(suggest("Ship the *v2* plan, then celebrate it all", |_| false), "ship-the-v2-plan-then-celebrate");
        assert_eq!(suggest("", |_| false), "block");
        assert_eq!(suggest("42", |_| false), "block");
        assert_eq!(suggest("Kickoff", |name| name == "kickoff"), "kickoff-2");
        assert_eq!(suggest("Café Été", |_| false), "café-été");
    }

    #[test]
    fn timestamps_after_a_reference_stay_interactive_and_follow_renames() {
        let text = "@decision[Replay #time(01:23, <talk>)]";
        assert!(markup::parse(text).iter().any(|run| matches!(&run.kind,
            markup::InlineKind::Timestamp { millis: 83000, target: Some(markup::Target::Label(name)) } if name == "talk")));
        let mut graph = Graph::default();
        let (page, talk, replay) = (NodeId(1), NodeId(2), NodeId(3));
        let mut root = Node::page("Notes", None);
        root.children = vec![talk, replay];
        graph.nodes.insert(page, root);
        let mut block = Node::block(page, "Recording");
        block.properties.insert("label".into(), set(talk, "talk").value.unwrap());
        graph.nodes.insert(talk, block);
        graph.nodes.insert(replay, Node::block(page, text));
        let edit = rename(&graph, &Index::build(&graph), talk, "meeting").unwrap();
        assert_eq!(edit.blocks[0].content, "@decision[Replay #time(01:23, <meeting>)]");
    }

    #[test]
    fn references_by_id_become_references_by_label() {
        let mut graph = Graph::default();
        let page = NodeId::generate();
        let (target, other, refs, stale) = (NodeId(10), NodeId(11), NodeId(12), NodeId(13));
        graph.nodes.insert(
            page,
            Node {
                children: vec![target, other, refs, stale],
                ..Node::page("Notes", None)
            },
        );
        graph.nodes.insert(target, Node::block(page, "Use SQLite"));
        graph.nodes.insert(other, Node::block(page, format!("{{{{embed {}}}}}", markup::id_ref(target))));
        graph.nodes.insert(
            refs,
            Node::block(
                page,
                format!("see {} at #time(1:02, {}), {{{{embed [[Notes]]}}}} and @margaret", markup::id_ref(target), markup::id_ref(target)),
            ),
        );
        graph.nodes.insert(stale, Node::block(page, format!("gone {}", markup::id_ref(NodeId(99)))));
        let index = Index::build(&graph);
        let reserved = |name: &str| matches!(name, "use-sqlite" | "margaret");
        assert_eq!(ensure(&graph, &index, target, reserved).unwrap().0, "use-sqlite-2");
        for escape in [true, false] {
            let edit = to_labels(&graph, &index, escape, reserved).unwrap();
            assert_eq!(edit.labels, [set(target, "use-sqlite-2")]);
            assert!(edit.blocks.iter().any(|edit| edit.content.ends_with("and @margaret")));
        }
        let edit = to_labels(&graph, &index, true, |_| false).unwrap();
        assert_eq!(edit.labels, [set(target, "use-sqlite")]);
        let contents: Vec<(NodeId, &str)> = edit.blocks.iter().map(|edit| (edit.block, edit.content.as_str())).collect();
        assert_eq!(
            contents,
            [(other, "#embed(<use-sqlite>)"), (refs, "see @use-sqlite at #time(1:02, <use-sqlite>), #embed(\"Notes\") and \\@margaret"),]
        );
        crate::Edit::from(edit).commit_to(&mut graph).unwrap();
        assert_eq!(graph.node(target).and_then(label_of), Some("use-sqlite"));
        let index = Index::build(&graph);
        assert_eq!(index.labelled("use-sqlite"), Some(target));
        assert_eq!(index.block_reference_count(target), 2);
        assert!(to_labels(&graph, &index, true, |_| false).is_none(), "converted text converts to itself");

        let renamed = rename(&graph, &index, target, "sqlite").unwrap();
        assert_eq!(renamed.labels, [set(target, "sqlite")]);
        let rewritten: Vec<&str> = renamed.blocks.iter().map(|edit| edit.content.as_str()).collect();
        assert_eq!(rewritten, ["#embed(<sqlite>)", "see @sqlite at #time(1:02, <sqlite>), #embed(\"Notes\") and \\@margaret"]);
        assert!(rename(&graph, &index, target, "bad name").is_none());

        let map = labels(&graph);
        let back = to_ids("see @use-sqlite and #time(1:02, <use-sqlite>) @nope", |name| map.get(name).copied());
        assert_eq!(back, format!("see {} and #time(1:02, {}) @nope", markup::id_ref(target), markup::id_ref(target)));
        assert_eq!(to_ids("#embed(<use-sqlite>)", |name| map.get(name).copied()), format!("{{{{embed {}}}}}", markup::id_ref(target)));
        assert_eq!(to_ids("#embed(\"Notes\")", |_| None), "{{embed [[Notes]]}}");
    }
}

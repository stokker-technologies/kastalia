/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Renaming a page. References are text, `[[Title]]` and `#Title`, so a rename rewrites every block
// that names the page, keeping each reference's form: a link stays a link and a tag a tag, written
// `#tag("New Title")` when the new title is not a bare tag name. Pages filed under the page by a slash title,
// `Old/Child`, move with it to `New/Child`, and their references follow too. `tags` property members
// that named a renamed page take its new title. All of it is one `RenamePage` edit.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;

// Third Party Imports

// Local Imports
use crate::edits::{EditBlock, PageTitle, RenamePage, SetProperty};
use crate::error::Error;
use crate::graph::{Graph, Kind, NodeId, Property};
use crate::markup::{self, ReferenceKind, normalize};
use crate::metadata::{TAGS, property_tags, tag_key};
use crate::namespace::{SEPARATOR, canonical, parts};

/* === Constants === */

/* === Public Functions === */

/// The edit that renames `page` to the title `title` and rewrites every reference to it or to the
/// pages under it. The page takes the title's last part as its own name; the pages under it keep
/// theirs, since their titles are built from it. Filing the page under the namespace the rest of
/// the title names is the workspace's part, since that may create pages.
pub fn rename(graph: &Graph, page: NodeId, title: &str) -> Result<RenamePage, Error> {
    let node = graph.require(page)?;
    if node.kind != Kind::Page {
        return Err(Error::NotAPage(page));
    }
    if node.journal.is_some() {
        return Err(Error::JournalTitle(page));
    }
    let title = canonical(title);
    let title = title.as_str();
    if title.is_empty() {
        return Err(Error::EmptyTitle);
    }
    let name = parts(title).and_then(|parts| parts.last().map(|last| (*last).to_owned())).unwrap_or_else(|| title.to_owned());
    let titles = vec![PageTitle { page, title: name }];
    // References Name Titles, So Each Under the Page Moves From Its Old Title to the New One.
    let old = graph.page_title(page);
    let mut renamed: HashMap<String, String> = HashMap::from([(normalize(&old), title.to_owned())]);
    for under in graph.page_descendants(page) {
        let own = graph.page_title(under);
        if let Some(rest) = own.get(old.len()..).and_then(|rest| rest.strip_prefix(SEPARATOR)) {
            renamed.insert(normalize(&own), format!("{title}{SEPARATOR}{rest}"));
        }
    }

    let mut blocks = Vec::new();
    for (id, node) in graph.visible_nodes() {
        if node.kind != Kind::Block {
            continue;
        }
        if let Some(content) = rewrite(&node.content, &renamed) {
            blocks.push(EditBlock { block: *id, content });
        }
    }

    let mut values = Vec::new();
    for (id, node) in graph.visible_nodes() {
        for (member, property) in property_tags(node) {
            let Some(new) = renamed.get(member) else { continue };
            let key = tag_key(new);
            if key == member && property.value.trim() == new {
                continue;
            }
            if key != member {
                values.push(SetProperty {
                    node: *id,
                    key: format!("{TAGS}/{member}"),
                    value: None,
                });
            }
            values.push(SetProperty {
                node: *id,
                key: format!("{TAGS}/{key}"),
                value: Some(Property { kind: property.kind, value: new.clone() }),
            });
        }
    }
    Ok(RenamePage { titles, blocks, values })
}

/// `text` with every reference to a key of `renamed` rewritten to its new title, or `None` when it
/// names none of them.
pub fn rewrite(text: &str, renamed: &HashMap<String, String>) -> Option<String> {
    let references = markup::references(text);
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut changed = false;
    for reference in references {
        let Some(new) = renamed.get(&normalize(&reference.title)) else { continue };
        let source = &text[reference.span.clone()];
        let written = match reference.kind {
            ReferenceKind::Link if source.starts_with("#embed(") => markup::page_embed(new),
            ReferenceKind::Link => format!("[[{new}]]"),
            ReferenceKind::Tag => markup::tag_markup(new),
        };
        if written != source {
            out.push_str(&text[last..reference.span.start]);
            out.push_str(&written);
            last = reference.span.end;
            changed = true;
        }
    }
    changed.then(|| {
        out.push_str(&text[last..]);
        out
    })
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::{CreatePage, Edit, SetProperty};
    use crate::graph::PropertyKind;

    fn page(graph: &mut Graph, title: &str, text: &str) -> (NodeId, NodeId) {
        let (page, block) = (NodeId::generate(), NodeId::generate());
        Edit::from(CreatePage {
            page,
            block,
            title: title.into(),
            journal: None,
        })
        .commit_to(graph)
        .unwrap();
        Edit::from(EditBlock { block, content: text.into() }).commit_to(graph).unwrap();
        (page, block)
    }

    fn text(graph: &Graph, block: NodeId) -> &str {
        &graph.node(block).unwrap().content
    }

    #[test]
    fn references_keep_their_form_and_namespaces_follow() {
        let mut graph = Graph::default();
        let (project, _) = page(&mut graph, "Project", "");
        let (child, _) = page(&mut graph, "notes", "");
        Edit::from(SetProperty {
            node: child,
            key: crate::namespace::PARENT.into(),
            value: Some(crate::namespace::parent_property(project)),
        })
        .commit_to(&mut graph)
        .unwrap();
        assert_eq!(graph.page_title(child), "Project/notes");
        let (_, links) = page(&mut graph, "Today", "see [[project]], #Project and #tag(\"Project\"); also `[[Project]]`");
        let (_, nested) = page(&mut graph, "Plan", "read [[Project/Notes]] then [[Projects]]");
        let (_, embed) = page(&mut graph, "Board", "#embed(\"Project\")");
        Edit::from(SetProperty {
            node: nested,
            key: "tags/project".into(),
            value: Some(Property {
                kind: PropertyKind::Text,
                value: "Project".into(),
            }),
        })
        .commit_to(&mut graph)
        .unwrap();

        let edit = rename(&graph, project, "Big Project").unwrap();
        Edit::from(edit).commit_to(&mut graph).unwrap();
        assert_eq!(graph.node(project).unwrap().name, "Big Project");
        assert_eq!(graph.node(child).unwrap().name, "notes", "a page under it keeps its own name");
        assert_eq!(graph.page_title(child), "Big Project/notes");
        assert_eq!(text(&graph, links), "see [[Big Project]], #tag(\"Big Project\") and #tag(\"Big Project\"); also `[[Project]]`");
        assert_eq!(text(&graph, nested), "read [[Big Project/notes]] then [[Projects]]");
        assert_eq!(text(&graph, embed), "#embed(\"Big Project\")", "a page embed stays an embed");
        let node = graph.node(nested).unwrap();
        assert_eq!(node.properties.get("tags/big project").map(|property| property.value.as_str()), Some("Big Project"));
        assert!(!node.properties.contains_key("tags/project"));
    }

    #[test]
    fn renames_refuse_journals_taken_titles_and_blank_ones_but_allow_a_new_case() {
        let mut graph = Graph::default();
        let (project, _) = page(&mut graph, "Project", "");
        page(&mut graph, "Taken", "");
        assert_eq!(Edit::from(rename(&graph, project, "taken").unwrap()).commit_to(&mut graph), Err(Error::TitleTaken("taken".into())));
        assert_eq!(rename(&graph, project, "  ").err(), Some(Error::EmptyTitle));
        let journal = NodeId::generate();
        Edit::from(CreatePage {
            page: journal,
            block: NodeId::generate(),
            title: "Dec 18th, 2026".into(),
            journal: Some(20261218),
        })
        .commit_to(&mut graph)
        .unwrap();
        assert_eq!(rename(&graph, journal, "x").err(), Some(Error::JournalTitle(journal)));
        Edit::from(rename(&graph, project, "PROJECT").unwrap()).commit_to(&mut graph).unwrap();
        assert_eq!(graph.node(project).unwrap().name, "PROJECT");
    }
}

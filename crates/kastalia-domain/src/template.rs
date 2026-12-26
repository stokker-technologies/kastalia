/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Templates: a block or a page becomes a template when it has a `template` property naming it.
// Inserting one copies its outline into the edited block as one undoable `PasteBlocks` edit: a
// page template's blocks, or a block template's children (or the block itself when it has none).
// Typst variables such as `#today` and `#page.title` are filled in as the copy is made. Templates are ordinary
// properties and blocks, so they sync, import and undo like everything else.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use crate::edits::{Entry, ImportedBlock, PasteBlocks};
use crate::error::Error;
use crate::graph::{Graph, Kind, Node, NodeId};
use crate::markup::{self, InlineKind};
use crate::order;
use crate::task::LOGBOOK;

/* === Constants === */

/// The property that makes a block or a page a template: its name, as text.
pub const TEMPLATE: &str = "template";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One template of the graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pub node: NodeId,
    pub name: String,
    /// Whether the template is a whole page rather than a block.
    pub page: bool,
}

/// What template variables stand for where a template is inserted. The caller supplies them, so the
/// graph stays free of clocks and calendars.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Variables {
    /// The journal page titles of today, yesterday and tomorrow, such as `Dec 16th, 2026`.
    pub today: String,
    pub yesterday: String,
    pub tomorrow: String,
    /// The local time, such as `19:24`.
    pub time: String,
    /// The title of the page the template is inserted into.
    pub page: String,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Graph {
    /// Every live template, by name and then by id.
    pub fn templates(&self) -> Vec<Template> {
        let mut found: Vec<Template> = self
            .visible_nodes()
            .filter_map(|(id, node)| {
                let name = template_name(node)?;
                Some(Template {
                    node: *id,
                    name: name.to_owned(),
                    page: node.kind == Kind::Page,
                })
            })
            .collect();
        found.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()).then(left.node.cmp(&right.node)));
        found
    }

    /// The template called `name`, ignoring case; the oldest one when several share it.
    pub fn find_template(&self, name: &str) -> Option<NodeId> {
        let name = name.trim().to_lowercase();
        self.templates().into_iter().filter(|template| template.name.to_lowercase() == name).map(|template| template.node).min()
    }

    /// Whether `id` is a template or lies inside one, so views such as Tasks can leave it out;
    /// `kastalia_storage::query` applies the same rule to queries.
    pub fn in_template(&self, id: NodeId) -> bool {
        let mut current = Some(id);
        let mut steps = 0;
        while let Some(node) = current.and_then(|id| self.node(id)) {
            if template_name(node).is_some() {
                return true;
            }
            steps += 1;
            if steps > self.nodes.len() {
                return false;
            }
            current = node.parent;
        }
        false
    }
}

/* === Public Functions === */

/// `text` with every Kastalia variable filled in: `#today`, `#yesterday` and `#tomorrow` link the
/// journal day, `#time` is the time, and `#page.title` (or `#page`) links the page. A variable in a
/// raw span or a fenced block stays as it is written, as does `#page` where there is no page.
pub fn expand(text: &str, variables: &Variables) -> String {
    let link = |title: &str| format!("[[{title}]]");
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for inline in markup::parse(text) {
        let InlineKind::Variable(name) = &inline.kind else { continue };
        let value = match name.as_str() {
            "today" => link(&variables.today),
            "yesterday" => link(&variables.yesterday),
            "tomorrow" => link(&variables.tomorrow),
            "time" => variables.time.clone(),
            "page" | "page.title" if !variables.page.is_empty() => link(&variables.page),
            _ => continue,
        };
        out.push_str(&text[last..inline.source.start]);
        out.push_str(&value);
        last = inline.source.end;
    }
    out.push_str(&text[last..]);
    out
}

/// The edit that inserts `template` at the block `target`, whose text is now `text`. An empty target
/// takes the template's first block, and that block's children go beneath it; the other blocks, or all
/// of them when the target has text, follow it as siblings. Copies drop the `template` property and
/// time logs, and get fresh ids from `allocate`.
pub fn instantiate(
    graph: &Graph, template: NodeId, target: NodeId, text: &str, variables: &Variables, mut allocate: impl FnMut() -> NodeId,
) -> Result<PasteBlocks, Error> {
    if graph.is_project(template) {
        return Err(Error::Project);
    }
    let source = graph.require(template)?;
    let name = template_name(source).unwrap_or_default().to_owned();
    let target_node = graph.require_block(target)?;
    // A Block Template Brings Its Children; One Without Children Brings Itself.
    let roots: Vec<NodeId> = match (source.kind, source.children.is_empty()) {
        (Kind::Block, true) => vec![template],
        _ => source.children.clone(),
    };
    if roots.is_empty() {
        return Err(Error::EmptyTemplate(name));
    }
    let mut paste = PasteBlocks {
        block: target,
        content: text.to_owned(),
        properties: Vec::new(),
        blocks: Vec::new(),
    };
    let mut siblings = roots.as_slice();
    if text.trim().is_empty() {
        let first = graph.require(roots[0])?;
        paste.content = expand(&first.content, variables);
        paste.properties = copied_properties(first);
        let last = target_node.children.last().and_then(|child| graph.node(*child)).map(|child| child.order.as_str());
        let mut before = last.map(str::to_owned);
        for &child in &first.children {
            let order = order::between(before.as_deref(), None);
            copy(graph, child, target, order.clone(), variables, &mut allocate, &mut paste.blocks);
            before = Some(order);
        }
        siblings = &roots[1..];
    }
    if let Some(parent) = target_node.parent {
        let next = graph.position(target).and_then(|(parent, index)| graph.node(parent)?.children.get(index + 1).copied());
        let next = next.and_then(|next| graph.node(next)).map(|next| next.order.clone());
        let mut before = target_node.order.clone();
        for &root in siblings {
            let order = order::between(Some(&before), next.as_deref());
            copy(graph, root, parent, order.clone(), variables, &mut allocate, &mut paste.blocks);
            before = order;
        }
    }
    Ok(paste)
}

/* === Private Functions === */

/// A node's template name, when it is a template.
pub(crate) fn template_name(node: &Node) -> Option<&str> {
    node.properties.get(TEMPLATE).map(|value| value.value.trim()).filter(|name| !name.is_empty())
}

/// A node's properties as a copy carries them: without plugin values, the template name or time logs.
fn copied_properties(node: &Node) -> Vec<Entry> {
    node.visible_properties()
        .filter(|(key, _)| key.as_str() != TEMPLATE && !key.starts_with(&format!("{LOGBOOK}/")))
        .map(|(key, value)| Entry { key: key.clone(), value: value.clone() })
        .collect()
}

/// Appends a copy of `id` and its subtree, placed under `parent` at `order`, parents first.
fn copy(
    graph: &Graph, id: NodeId, parent: NodeId, order: String, variables: &Variables, allocate: &mut impl FnMut() -> NodeId,
    out: &mut Vec<ImportedBlock>,
) {
    let Some(node) = graph.node(id) else { return };
    let new = allocate();
    out.push(ImportedBlock {
        id: new,
        parent,
        order,
        content: expand(&node.content, variables),
        collapsed: node.collapsed,
        properties: copied_properties(node),
    });
    for &child in &node.children {
        let Some(order) = graph.node(child).map(|child| child.order.clone()) else { continue };
        copy(graph, child, new, order, variables, allocate, out);
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edits::{CreatePage, Edit, InsertBlock, SetProperty};
    use crate::graph::{Property, PropertyKind};
    use harmos_runtime::state::{Invertible, Transaction};

    fn text(value: &str) -> Property {
        Property {
            kind: PropertyKind::Text,
            value: value.into(),
        }
    }

    fn commit(graph: &mut Graph, edit: impl Into<Edit>) -> Edit {
        let edit = edit.into();
        edit.check(graph).unwrap();
        let undo = edit.inverse(graph);
        edit.apply(graph);
        undo
    }

    fn variables() -> Variables {
        Variables {
            today: "Dec 16th, 2026".into(),
            yesterday: "Dec 15th, 2026".into(),
            tomorrow: "Dec 17th, 2026".into(),
            time: "19:24".into(),
            page: "Acme".into(),
        }
    }

    /// A `Templates` page holding a `Meeting` block template with two children, the first with a child,
    /// and an `Inbox` page with an empty block 20 followed by block 21.
    fn graph() -> Graph {
        let mut graph = Graph::default();
        let page = |page, title: &str, block| CreatePage {
            page: NodeId(page),
            title: title.into(),
            journal: None,
            block: NodeId(block),
        };
        commit(&mut graph, page(1, "Templates", 2));
        commit(&mut graph, page(10, "Inbox", 20));
        let mut insert = |block, parent, content: &str| {
            let order = graph.order_at(NodeId(parent), graph.node(NodeId(parent)).unwrap().children.len(), None);
            commit(
                &mut graph,
                InsertBlock {
                    block: NodeId(block),
                    parent: NodeId(parent),
                    order,
                    content: content.into(),
                },
            );
        };
        insert(3, 2, "Agenda for #page.title");
        insert(4, 3, "Opened #today at #time");
        insert(5, 2, "Notes");
        insert(21, 10, "after");
        commit(
            &mut graph,
            crate::edits::EditBlock {
                block: NodeId(2),
                content: "Meeting".into(),
            },
        );
        commit(
            &mut graph,
            SetProperty {
                node: NodeId(2),
                key: TEMPLATE.into(),
                value: Some(text("Meeting")),
            },
        );
        commit(
            &mut graph,
            SetProperty {
                node: NodeId(3),
                key: "type".into(),
                value: Some(text("agenda")),
            },
        );
        graph
    }

    fn ids() -> impl FnMut() -> NodeId {
        let mut next = 100;
        move || {
            next += 1;
            NodeId(next)
        }
    }

    #[test]
    fn variables_fill_in_and_unknown_ones_stay() {
        let filled = expand("#today #time #page.title #weather `#today` #page", &variables());
        assert_eq!(filled, "[[Dec 16th, 2026]] 19:24 [[Acme]] #weather `#today` [[Acme]]");
        assert_eq!(expand("#yesterday-#tomorrow", &variables()), "[[Dec 15th, 2026]]-[[Dec 17th, 2026]]");
    }

    #[test]
    fn templates_are_listed_by_name_and_found_ignoring_case() {
        let mut graph = graph();
        commit(
            &mut graph,
            SetProperty {
                node: NodeId(10),
                key: TEMPLATE.into(),
                value: Some(text("Daily")),
            },
        );
        let names: Vec<_> = graph.templates().into_iter().map(|template| (template.name, template.page)).collect();
        assert_eq!(names, vec![("Daily".to_owned(), true), ("Meeting".to_owned(), false)]);
        assert_eq!(graph.find_template(" meeting "), Some(NodeId(2)));
        assert!(graph.in_template(NodeId(4)));
        assert!(!graph.in_template(NodeId(1)));
    }

    #[test]
    fn tasks_inside_templates_stay_out_of_the_task_list() {
        let mut graph = graph();
        commit(
            &mut graph,
            SetProperty {
                node: NodeId(4),
                key: crate::task::STATUS.into(),
                value: Some(text("todo")),
            },
        );
        commit(
            &mut graph,
            SetProperty {
                node: NodeId(21),
                key: crate::task::STATUS.into(),
                value: Some(text("todo")),
            },
        );
        let tasks: Vec<_> = graph.tasks().into_iter().map(|(id, _)| id).collect();
        assert_eq!(tasks, vec![NodeId(21)]);
    }

    #[test]
    fn an_empty_block_takes_the_first_block_and_the_rest_follow_it_in_one_undo() {
        let mut graph = graph();
        let before = graph.clone();
        let paste = instantiate(&graph, NodeId(2), NodeId(20), "", &variables(), ids()).unwrap();
        let undo = commit(&mut graph, paste);
        let target = graph.node(NodeId(20)).unwrap();
        assert_eq!(target.content, "Agenda for [[Acme]]");
        assert_eq!(target.properties["type"].value, "agenda");
        assert!(!target.properties.contains_key(TEMPLATE));
        let child = graph.node(target.children[0]).unwrap();
        assert_eq!(child.content, "Opened [[Dec 16th, 2026]] at 19:24");
        let order: Vec<_> = graph.node(NodeId(10)).unwrap().children.iter().map(|id| graph.node(*id).unwrap().content.clone()).collect();
        assert_eq!(order, vec!["Agenda for [[Acme]]", "Notes", "after"]);
        commit(&mut graph, undo);
        assert_eq!(graph.nodes, before.nodes, "one undo takes the whole template back");
    }

    #[test]
    fn copies_strip_bookkeeping() {
        let mut graph = graph();
        for id in [3, 4, 5] {
            graph.nodes.get_mut(&NodeId(id)).unwrap().properties.insert("plugin/org.example.member".into(), text("hidden"));
        }
        for (target, content) in [(20, ""), (21, "after")] {
            let paste = instantiate(&graph, NodeId(2), NodeId(target), content, &variables(), ids()).unwrap();
            assert!(
                paste.properties.iter().chain(paste.blocks.iter().flat_map(|b| &b.properties)).all(|e| !crate::plugin::reserved(&e.key))
            );
        }
        let outline = crate::outline::of_blocks(&graph, &[NodeId(3)]);
        let copied = crate::outline::write(&outline);
        assert!(!copied.contains("hidden"));
        let paste = crate::outline::paste(&graph, NodeId(20), "", "", &outline, ids()).unwrap();
        commit(&mut graph, paste);
        assert!(graph.node(NodeId(20)).unwrap().properties.is_empty());
        assert!(graph.node(NodeId(3)).unwrap().properties.contains_key("plugin/org.example.member"));
    }

    #[test]
    fn a_block_with_text_keeps_it_and_the_template_follows() {
        let graph = graph();
        let paste = instantiate(&graph, NodeId(2), NodeId(21), "after", &variables(), ids()).unwrap();
        assert_eq!(paste.content, "after");
        let roots: Vec<_> = paste.blocks.iter().filter(|block| block.parent == NodeId(10)).map(|block| block.content.as_str()).collect();
        assert_eq!(roots, vec!["Agenda for [[Acme]]", "Notes"]);
        let mut graph = graph;
        commit(&mut graph, paste);
        let last = *graph.node(NodeId(10)).unwrap().children.last().unwrap();
        assert_eq!(graph.node(last).unwrap().content, "Notes");
    }

    #[test]
    fn page_templates_bring_their_blocks_and_childless_blocks_bring_themselves() {
        let mut graph = graph();
        commit(
            &mut graph,
            SetProperty {
                node: NodeId(1),
                key: TEMPLATE.into(),
                value: Some(text("Page")),
            },
        );
        let paste = instantiate(&graph, NodeId(1), NodeId(20), "", &variables(), ids()).unwrap();
        assert_eq!(paste.content, "Meeting");
        assert_eq!(paste.blocks.len(), 3, "the template block's children come along");

        commit(
            &mut graph,
            SetProperty {
                node: NodeId(5),
                key: TEMPLATE.into(),
                value: Some(text("Notes")),
            },
        );
        let paste = instantiate(&graph, NodeId(5), NodeId(20), "", &variables(), ids()).unwrap();
        assert_eq!((paste.content.as_str(), paste.blocks.len()), ("Notes", 0));

        commit(
            &mut graph,
            SetProperty {
                node: NodeId(10),
                key: TEMPLATE.into(),
                value: Some(text("Empty")),
            },
        );
        commit(&mut graph, crate::edits::DeleteBlock { block: NodeId(20) });
        commit(&mut graph, crate::edits::DeleteBlock { block: NodeId(21) });
        assert_eq!(instantiate(&graph, NodeId(10), NodeId(3), "", &variables(), ids()), Err(Error::EmptyTemplate("Empty".into())));
    }

    #[test]
    fn carrier_templates_are_never_offered_or_copied() {
        let mut graph = graph();
        graph.project = Some(NodeId(1));
        assert!(graph.templates().is_empty());
        assert!(graph.find_template("Meeting").is_none());
        assert!(instantiate(&graph, NodeId(2), NodeId(20), "", &variables(), ids()).is_err());
    }
}

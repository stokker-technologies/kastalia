/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Imports a hand-made Logseq DB graph into a workspace: a root, one leaf of datoms and a tail.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;

// Third Party Imports

// Local Imports
use kastalia_domain::{NodeId, PropertyKind};
use kastalia_import::import_logseq;
use kastalia_runtime::Workspace;

/* === Constants === */

const TX: i64 = 536_870_913;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn uuid(n: u32) -> String {
    format!("~u00000000-0000-4000-8000-{n:012}")
}

/// Writes a Logseq DB graph holding two pages, one filed under the other, a journal day, a view block and a favorite, with the newest title
/// of one block only in the tail.
fn graph(folder: &Path) {
    let reference = uuid(12).trim_start_matches("~u").to_owned();
    let datoms = [
        format!(r#"[1,"~:db/ident","~:logseq.class/Page",{TX}]"#),
        format!(r#"[2,"~:db/ident","~:logseq.class/Journal",{TX}]"#),
        format!(r#"[3,"~:db/ident","~:logseq.kv/schema-version",{TX}]"#),
        format!(r#"[3,"~:kv/value",["^ ","~:major",65,"~:minor",34],{TX}]"#),
        format!(r#"[4,"~:block/title","Source",{TX}]"#),
        format!(r#"[4,"~:db/ident","~:user.property/source",{TX}]"#),
        format!(r#"[10,"~:block/tags",1,{TX}]"#),
        format!(r#"[10,"~:block/title","Rust",{TX}]"#),
        format!(r#"[10,"~:block/uuid","{}",{TX}]"#, uuid(10)),
        format!(r#"[11,"~:block/order","a1",{TX}]"#),
        format!(r#"[11,"~:block/page",10,{TX}]"#),
        format!(r#"[11,"~:block/parent",10,{TX}]"#),
        format!(r#"[11,"~:block/title","**Ownership** and [[{reference}]]",{TX}]"#),
        format!(r#"[11,"~:block/uuid","{}",{TX}]"#, uuid(11)),
        format!(r#"[11,"~:user.property/source","book",{TX}]"#),
        format!(r#"[12,"~:block/parent",10,{TX}]"#),
        format!(r#"[12,"~:block/tags",1,{TX}]"#),
        format!(r#"[12,"~:block/title","Borrowing",{TX}]"#),
        format!(r#"[12,"~:block/uuid","{}",{TX}]"#, uuid(12)),
        format!(r#"[13,"~:block/collapsed?",true,{TX}]"#),
        format!(r#"[13,"~:block/order","a0",{TX}]"#),
        format!(r#"[13,"~:block/page",10,{TX}]"#),
        format!(r#"[13,"~:block/parent",10,{TX}]"#),
        format!(r#"[13,"~:block/title","first",{TX}]"#),
        format!(r#"[13,"~:block/uuid","{}",{TX}]"#, uuid(13)),
        format!(r#"[14,"~:block/order","a0",{TX}]"#),
        format!(r#"[14,"~:block/page",10,{TX}]"#),
        format!(r#"[14,"~:block/parent",13,{TX}]"#),
        format!(r#"[14,"~:block/title","costs $5",{TX}]"#),
        format!(r#"[14,"~:block/uuid","{}",{TX}]"#, uuid(14)),
        format!(r#"[16,"~:block/order","a3",{TX}]"#),
        format!(r#"[16,"~:block/page",10,{TX}]"#),
        format!(r#"[16,"~:block/parent",10,{TX}]"#),
        format!(r#"[16,"~:block/title","price: [[{}]]",{TX}]"#, uuid(14).trim_start_matches("~u")),
        format!(r#"[16,"~:block/uuid","{}",{TX}]"#, uuid(16)),
        format!(r#"[17,"~:block/order","a4",{TX}]"#),
        format!(r#"[17,"~:block/page",10,{TX}]"#),
        format!(r#"[17,"~:block/parent",10,{TX}]"#),
        format!(r#"[17,"~:block/link",13,{TX}]"#),
        format!(r#"[17,"~:block/title","",{TX}]"#),
        format!(r#"[17,"~:block/uuid","{}",{TX}]"#, uuid(17)),
        format!(r#"[15,"~:block/order","a2",{TX}]"#),
        format!(r#"[15,"~:block/page",10,{TX}]"#),
        format!(r#"[15,"~:block/parent",10,{TX}]"#),
        format!(r#"[15,"~:block/title","Linked references",{TX}]"#),
        format!(r#"[15,"~:logseq.property/view-for",10,{TX}]"#),
        format!(r#"[20,"~:block/journal-day",20261212,{TX}]"#),
        format!(r#"[20,"~:block/tags",2,{TX}]"#),
        format!(r#"[20,"~:block/title","Dec 12th, 2026",{TX}]"#),
        format!(r#"[20,"~:block/uuid","{}",{TX}]"#, uuid(20)),
        format!(r#"[21,"~:block/order","a0",{TX}]"#),
        format!(r#"[21,"~:block/page",20,{TX}]"#),
        format!(r#"[21,"~:block/parent",20,{TX}]"#),
        format!(r#"[21,"~:block/title","journal note",{TX}]"#),
        format!(r#"[21,"~:block/uuid","{}",{TX}]"#, uuid(21)),
        format!(r#"[21,"~:logseq.property/heading",2,{TX}]"#),
        format!(r#"[30,"~:block/tags",1,{TX}]"#),
        format!(r#"[30,"~:block/title","$$$favorites",{TX}]"#),
        format!(r#"[30,"~:logseq.property/hide?",true,{TX}]"#),
        format!(r#"[31,"~:block/link",12,{TX}]"#),
        format!(r#"[31,"~:block/order","a0",{TX}]"#),
        format!(r#"[31,"~:block/page",30,{TX}]"#),
        format!(r#"[31,"~:block/parent",30,{TX}]"#),
    ];
    let connection = rusqlite::Connection::open(folder.join("db.sqlite")).unwrap();
    connection.execute("CREATE TABLE kvs (addr INTEGER primary key, content TEXT, addresses JSON)", []).unwrap();
    let insert = |address: i64, content: String| {
        connection
            .execute("INSERT INTO kvs (addr, content, addresses) VALUES (?1, ?2, NULL)", rusqlite::params![address, content])
            .unwrap();
    };
    insert(0, r#"["^ ","~:eavt",1000001,"~:max-tx",536870913]"#.into());
    insert(1000001, format!(r#"["^ ","~:keys",[{}]]"#, datoms.join(",")));
    insert(1, format!(r#"[[[13,"~:block/title","first, edited",{}]]]"#, TX + 7));
}

/// Whether the graph the workspace serves is the one SQLite holds, read back from its rows.
fn stored(workspace: &Workspace) -> bool {
    let store = kastalia_storage::Store::open_read_only(workspace.path().unwrap()).unwrap();
    workspace.read(|graph| graph == store.graph())
}

/* === Tests === */

#[test]
fn imports_pages_outlines_and_properties_once() {
    let directory = tempfile::tempdir().unwrap();
    graph(directory.path());
    let mut workspace = Workspace::open(directory.path().join("graph.db")).unwrap();

    let report = import_logseq(&mut workspace, directory.path()).unwrap();
    assert_eq!((report.created, report.blocks), (3, 6), "{report:?}");
    assert_eq!(report.skipped.get("headings"), None, "headings come over as Typst headings");

    let graph = workspace.read(kastalia_domain::Graph::clone);
    let rust = graph.find_page("Rust").unwrap();
    let blocks: Vec<&str> = graph.node(rust).unwrap().children.iter().map(|id| graph.node(*id).unwrap().content.as_str()).collect();
    assert_eq!(blocks[..2], ["first, edited", "*Ownership* and [[Rust/Borrowing]]"], "the tail's title wins and views are left out");
    let first_id = graph.node(rust).unwrap().children[0];
    let first = graph.node(first_id).unwrap();
    let costs = first.children[0];
    assert_eq!(blocks[2], "price: @costs-5", "a block reference names the imported block by its label");
    assert_eq!(workspace.index().labelled("costs-5"), Some(costs));
    let embedded = match kastalia_domain::markup::embed(blocks[3]) {
        Some(kastalia_domain::markup::Embed::Label(name)) => workspace.index().labelled(&name),
        _ => None,
    };
    assert_eq!(embedded, Some(first_id), "an embed too");
    assert!(first.collapsed);
    assert_eq!(graph.node(first.children[0]).unwrap().content, "costs \\$5");
    let second = graph.node(graph.node(rust).unwrap().children[1]).unwrap();
    assert_eq!(second.properties["Source"].value, "book");
    assert_eq!(second.properties["Source"].kind, PropertyKind::Text);
    let borrowing = graph.find_page("Rust/Borrowing").expect("a page without blocks still comes over, under its namespace");
    assert_eq!(graph.page_parent(borrowing), Some(rust), "a Logseq namespace page stays under its parent");
    assert_eq!(graph.node(borrowing).unwrap().properties["favorite"].value, "true", "Logseq favorites stay favorites");
    assert!(graph.find_page("$$$favorites").is_none(), "hidden pages stay out");
    let day = graph.find_page("Dec 12th, 2026").unwrap();
    assert_eq!(graph.node(graph.node(day).unwrap().children[0]).unwrap().content, "== journal note");
    assert_eq!(day, NodeId::derive(workspace.store().graph_id(), "journal/20261212"), "a journal day has the id Kastalia gives it");
    assert!(stored(&workspace));

    let again = import_logseq(&mut workspace, directory.path()).unwrap();
    assert_eq!((again.created, again.blocks, again.unchanged), (0, 0, 6), "importing again adds nothing");
}

#[test]
fn a_folder_without_a_graph_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let mut workspace = Workspace::open(directory.path().join("graph.db")).unwrap();
    assert!(matches!(import_logseq(&mut workspace, directory.path()), Err(kastalia_import::Error::NotAGraph(_))));
}

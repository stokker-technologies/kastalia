/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Replicas converge: a host and its replicas exchange operations in shuffled orders, each editing
// concurrently, and end with the same graph.

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use kastalia_domain::{
    CreatePage, DeleteBlock, Edit, EditBlock, Graph, InsertBlock, Kind, MoveBlock, NodeId, Property, PropertyKind, SetCollapsed,
    SetProperty,
};
use kastalia_runtime::Workspace;
use kastalia_storage::Envelope;

/* === Structs === */

/// A small deterministic xorshift generator.
struct Sequence(u64);

/* === Implementations === */

impl Sequence {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound.max(1)).unwrap()).unwrap()
    }
}

/* === Private Functions === */

/// Sends a replica's outbox to the host, as Push does: the host applies and sequences it.
fn push(replica: &mut Workspace, host: &mut Workspace) {
    let unsent = replica.store().unsent(1, 10_000).unwrap();
    if unsent.is_empty() {
        return;
    }
    host.apply_remote(None, &unsent).unwrap();
    let acks: Vec<(NodeId, i64, i64)> = unsent
        .into_iter()
        .filter_map(|envelope| {
            let seq = host.store().sequence_of(None, envelope.device, envelope.counter).unwrap()?;
            Some((envelope.device, envelope.counter, seq))
        })
        .collect();
    replica.acknowledge(1, &acks).unwrap();
}

/// Brings a replica up to the host's log, as Pull does.
fn pull(replica: &mut Workspace, host: &Workspace) {
    let after = replica.store().cursor(1).unwrap();
    let ops = host.store().sequenced_after(None, after, 10_000).unwrap();
    replica.apply_remote(Some(1), &ops).unwrap();
}

/// Starts a replica from the host's original operations, as joining does.
fn join(host: &Workspace) -> Workspace {
    join_into(host, Workspace::open_in_memory().unwrap())
}

/// Builds `replica`, an empty graph, from the host's original operations.
fn join_into(host: &Workspace, mut replica: Workspace) -> Workspace {
    replica.store_mut().adopt_graph_id(host.store().graph_id()).unwrap();
    pull(&mut replica, host);
    replica
}

/// A random edit that fits the graph, or `None` when the graph offers nothing to do.
fn random_edit(graph: &Graph, sequence: &mut Sequence, author: usize) -> Option<Edit> {
    let blocks: Vec<NodeId> = graph.nodes.iter().filter(|(_, node)| node.kind == Kind::Block).map(|(id, _)| *id).collect();
    let pages: Vec<NodeId> = graph.nodes.iter().filter(|(_, node)| node.kind == Kind::Page).map(|(id, _)| *id).collect();
    let block = *blocks.get(sequence.below(blocks.len()))?;
    Some(match sequence.below(7) {
        0 | 1 => EditBlock {
            block,
            content: format!("text {} by {author}", sequence.next() % 1000),
        }
        .into(),
        2 => {
            let parent = if sequence.below(2) == 0 { block } else { pages[sequence.below(pages.len())] };
            InsertBlock {
                block: NodeId::generate(),
                parent,
                order: graph.order_at(parent, 0, None),
                content: format!("new by {author}"),
            }
            .into()
        }
        3 => {
            let parent = if sequence.below(2) == 0 { blocks[sequence.below(blocks.len())] } else { pages[sequence.below(pages.len())] };
            if graph.is_within(parent, block) {
                return None;
            }
            MoveBlock {
                block,
                parent,
                order: graph.order_at(parent, 0, Some(block)),
            }
            .into()
        }
        4 => SetProperty {
            node: block,
            key: "status".into(),
            value: Some(Property {
                kind: PropertyKind::Text,
                value: format!("s{}", sequence.next() % 5),
            }),
        }
        .into(),
        5 => SetCollapsed { block, collapsed: sequence.below(2) == 0 }.into(),
        _ => DeleteBlock { block }.into(),
    })
}

fn edit(workspace: &mut Workspace, sequence: &mut Sequence, author: usize) {
    for _ in 0..4 {
        let Some(edit) = workspace.read(|graph| random_edit(graph, sequence, author)) else { continue };
        if workspace.apply(edit).is_ok() {
            return;
        }
    }
}

// Share the independent Phase 1 oracle. No storage or fast move replay enters this fold.
#[path = "../../../kastalia-domain/tests/integration/reference.rs"]
mod reference;

fn originals(workspace: &Workspace) -> Vec<Envelope> {
    workspace
        .store()
        .changes_since(0)
        .unwrap()
        .into_iter()
        .map(|record| {
            let mut row = Envelope::from(record);
            row.server_seq = None;
            row
        })
        .collect()
}

fn compare(workspace: &Workspace, seed: u64) {
    use kastalia_domain::merge::{Hlc, Version};
    let log = originals(workspace)
        .into_iter()
        .map(|e| {
            (
                Version {
                    device: e.device,
                    counter: e.counter,
                    hlc: Hlc::from_packed(e.hlc).unwrap(),
                },
                kastalia_storage::decode_op(&e.op).unwrap(),
            )
        })
        .collect();
    let (fields, projection) = reference::fold(&log);
    assert_eq!(workspace.store().merge().ledger(), &fields, "ledger seed {seed}");
    assert_eq!(workspace.store().merge().projection(), projection, "merge seed {seed}");
    assert_eq!(shape(workspace), projection.graph, "workspace seed {seed}");
    assert_eq!(workspace.store().read_graph().unwrap(), projection.graph, "storage seed {seed}");
    for id in projection.graph.nodes.keys() {
        assert_eq!(workspace.stamp(*id), projection.stamps[id], "stamp seed {seed}");
    }
    let index = projection.index();
    for page in projection.graph.pages() {
        let title = projection.graph.page_title(page);
        assert_eq!(workspace.index().find_page(&title), index.find_page(&title), "index seed {seed}");
    }
}

#[test]
fn reserved_key_whitespace() {
    use kastalia_domain::Op;
    use kastalia_storage::{decode_op, store::encode_op};

    let mut host = Workspace::open_in_memory().unwrap();
    let page = host.page("Cards").unwrap();
    let block = host.read(|graph| graph.nodes[&page].children[0]);
    for key in ["tab", "nbsp", "plugins"] {
        host.apply(SetProperty {
            node: block,
            key: key.into(),
            value: Some(Property {
                kind: PropertyKind::Text,
                value: "text".into(),
            }),
        })
        .unwrap();
    }
    // Simulate a legacy peer whose writes predate the reserved namespace.
    let mut changes = originals(&host);
    for change in &mut changes {
        if let Some(Op::Value(mut set)) = decode_op(&change.op) {
            set.key = match set.key.as_str() {
                "tab" => "plugin\t/member".into(),
                "nbsp" => "\u{a0}PLUGIN\u{a0}/member".into(),
                _ => continue,
            };
            change.op = encode_op(&Op::Value(set));
        }
    }
    let mut peer = Workspace::open_in_memory().unwrap();
    peer.apply_remote(None, &changes).unwrap();
    peer.read(|graph| {
        let node = &graph.nodes[&block];
        assert_eq!(node.properties.len(), 3);
        assert_eq!(node.visible_properties().count(), 1);
    });
    assert_eq!(peer.property_keys().unwrap(), ["plugins"]);
}

#[test]
fn plugin_members_sync() {
    use kastalia_domain::plugin::{Entry, Scope};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cards.db");
    let mut host = Workspace::open(&path).unwrap();
    let page = host.page("Cards").unwrap();
    let block = host.read(|graph| graph.nodes[&page].children[0]);
    host.start_hosting().unwrap();
    let mut peer = join(&host);
    let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let local = Scope::new("org.example.anki", a).unwrap();
    let remote = Scope::new("org.example.anki", b).unwrap();
    let card = |device: &str, value: &str| Entry {
        block,
        device: device.into(),
        card: "front".into(),
        value: Some(value.into()),
    };
    let first = card(a, "10:sent");
    let second = card(b, "20:sent");
    host.set_own_properties(local, std::slice::from_ref(&first), host.revision()).unwrap();
    peer.set_own_properties(remote, std::slice::from_ref(&second), peer.revision()).unwrap();
    push(&mut peer, &mut host);
    pull(&mut peer, &host);
    assert_eq!(shape(&peer), shape(&host));
    assert_eq!(peer.read(|g| remote.read(g, &[block])).unwrap(), [first.clone(), second.clone()]);
    host.close().unwrap();
    let mut host = Workspace::open(&path).unwrap();
    assert_eq!(host.read(|g| local.read(g, &[block])).unwrap(), [first.clone(), second.clone()]);
    assert!(
        host.read(kastalia_domain::snapshot).iter().any(|op| matches!(op, kastalia_domain::Op::Value(v) if v.key.starts_with("plugin/")))
    );
    host.set_own_properties(local, &[Entry { value: None, ..first }], host.revision()).unwrap();
    pull(&mut peer, &host);
    assert_eq!(peer.read(|g| remote.read(g, &[block])).unwrap(), [second]);
    assert_eq!(shape(&peer), shape(&host));
}

#[test]
fn independent_migrations_of_the_same_legacy_redo_converge() {
    let dir = tempfile::tempdir().unwrap();
    let publisher = dir.path().join("publisher.db");
    let server = dir.path().join("server.db");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../kastalia-storage/tests/fixtures/v6.db");
    std::fs::copy(fixture, &publisher).unwrap();
    let db = rusqlite::Connection::open(&publisher).unwrap();
    let block: String = db.query_row("SELECT node FROM changes WHERE op='delete' LIMIT 1", [], |r| r.get(0)).unwrap();
    // Version 6 could redo creation over a tombstone. Both copies need a visibility repair.
    assert_eq!(
        db.execute(
            "INSERT INTO changes(device,counter,hlc,at,actor,cause,edit,batch,node,op,payload)
         SELECT ?1,1,(SELECT max(hlc)+1 FROM changes),0,'local','redo','',1,node,op,payload FROM changes
         WHERE node=?2 AND op='create' LIMIT 1",
            rusqlite::params![NodeId::generate().to_string(), block],
        )
        .unwrap(),
        1
    );
    db.execute("UPDATE nodes SET deleted_at=NULL,deleted_with=NULL WHERE id=?1", [&block]).unwrap();
    drop(db);
    std::fs::copy(&publisher, &server).unwrap();
    let mut client = Workspace::open(&publisher).unwrap();
    let mut host = Workspace::open(&server).unwrap();
    let repair = |w: &Workspace| {
        originals(w)
            .into_iter()
            .find(|e| {
                e.edit == "migration"
                    && matches!(kastalia_storage::decode_op(&e.op), Some(kastalia_domain::Op::Undelete(u)) if u.node.to_string()==block)
            })
            .unwrap()
            .device
    };
    assert_ne!(repair(&client), repair(&host));
    host.start_hosting().unwrap();
    push(&mut client, &mut host);
    pull(&mut client, &host);
    assert!(client.store().unsent(1, 1).unwrap().is_empty());
    let expected = shape(&host);
    assert!(expected.node(NodeId::parse(&block).unwrap()).is_some());
    let ledger = host.store().merge().ledger().clone();
    for workspace in [client, host] {
        assert_eq!(shape(&workspace), expected);
        assert_eq!(workspace.store().merge().ledger(), &ledger);
        workspace.close().unwrap();
    }
    for path in [publisher, server] {
        let reopened = Workspace::open(path).unwrap();
        assert_eq!(shape(&reopened), expected);
        assert_eq!(reopened.store().merge().ledger(), &ledger);
    }
}

#[test]
fn independent_receipts_converge_after_partition_and_restart() {
    for seed in 1..=4 {
        let bridges = 1 + seed as usize % 2;
        let mut random = Sequence(seed);
        let dir = tempfile::tempdir().unwrap();
        let path = |i: usize| dir.path().join(format!("{i}.db"));
        let mut replicas: Vec<_> = (0..5).map(|i| Workspace::open(path(i)).unwrap()).collect();
        let graph = replicas[0].store().graph_id();
        for workspace in &mut replicas[1..] {
            workspace.store_mut().adopt_graph_id(graph).unwrap();
        }
        for server in &mut replicas[3..] {
            server.start_hosting().unwrap();
        }
        let page = replicas[0].page("Root").unwrap();
        for n in 0..4 {
            replicas[0]
                .apply(InsertBlock {
                    parent: page,
                    block: NodeId(100 + n),
                    order: "V".into(),
                    content: format!("seed {seed}"),
                })
                .unwrap();
        }
        let initial = originals(&replicas[0]);
        for workspace in &mut replicas[1..] {
            workspace.apply_remote(Some(1), &initial).unwrap();
        }
        // Servers 3 and 4 each have a private client. One or two clients carry originals both ways.
        let mut routes = vec![(0, 3), (1, 4), (2, 3), (2, 4)];
        if bridges == 2 {
            routes.push((1, 3));
        }
        for step in 0..24 {
            let client = random.below(3);
            edit(&mut replicas[client], &mut random, client);
            let (a, b) = routes[random.below(if step < 12 { 2 } else { routes.len() })];
            let (from, to) = if random.below(2) == 0 { (a, b) } else { (b, a) };
            let mut queue = originals(&replicas[from]);
            queue.reverse();
            queue.retain(|_| random.below(3) != 0);
            if let Some(first) = queue.first().cloned() {
                queue.push(first);
            }
            replicas[to].apply_remote(Some(1), &queue).unwrap();
            if step == 13 {
                replicas.remove(to).close().unwrap();
                replicas.insert(to, Workspace::open(path(to)).unwrap());
            }
        }
        for _ in 0..5 {
            for &(a, b) in &routes {
                let upload = originals(&replicas[a]);
                replicas[b].apply_remote(Some(1), &upload).unwrap();
                let download = originals(&replicas[b]);
                replicas[a].apply_remote(Some(1), &download).unwrap();
            }
        }
        let count = replicas[0].store().last_change().unwrap();
        for (i, workspace) in replicas.into_iter().enumerate() {
            assert_eq!(workspace.store().last_change().unwrap(), count, "seed {seed}");
            if i >= 3 {
                assert_eq!(workspace.store().head(), count, "no echo growth, seed {seed}");
                assert!(!workspace.reversals().unwrap().undoable);
            }
            compare(&workspace, seed);
            workspace.close().unwrap();
            compare(&Workspace::open(path(i)).unwrap(), seed);
        }
    }
}

#[test]
fn future_receipts_survive_restart_and_do_not_hold_up_the_batch() {
    use kastalia_domain::merge::{FUTURE_ALLOWANCE_MS, Hlc};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("future.db");
    let mut host = Workspace::open_in_memory().unwrap();
    let page = host.page("Ready").unwrap();
    let block = host.read(|graph| graph.nodes[&page].children[0]);
    host.apply(EditBlock { block, content: "later".into() }).unwrap();
    host.start_hosting().unwrap();
    let mut rows = host.store().sequenced_after(None, 0, 10).unwrap();
    let now = kastalia_storage::store::now();
    let future = now + FUTURE_ALLOWANCE_MS + 600_000;
    rows[2].hlc = Hlc::pack(future, 0).unwrap().packed();
    let mut replica = Workspace::open(&path).unwrap();
    replica.apply_remote_at(Some(1), &rows[1..], now).unwrap();
    assert_eq!(replica.store().cursor(1).unwrap(), 0);
    replica.apply_remote_at(Some(1), &rows, now).unwrap();
    assert_eq!(replica.store().cursor(1).unwrap(), 3);
    assert_eq!(replica.store().last_change().unwrap(), 2);
    assert!(replica.store().unsent(1, 100).unwrap().is_empty());
    assert_eq!(shape(&replica).nodes[&block].content, "");
    replica.close().unwrap();
    let mut replica = Workspace::open(&path).unwrap();
    replica.apply_remote_at(Some(1), &[], future - FUTURE_ALLOWANCE_MS).unwrap();
    assert_eq!(shape(&replica).nodes[&block].content, "later");
    assert!(replica.store().unsent(1, 100).unwrap().is_empty());
    replica.close().unwrap();
    let mut replica = Workspace::open(&path).unwrap();
    assert!(replica.store().clock_problem().is_some());
    replica.apply(EditBlock { block, content: "after rollback".into() }).unwrap();
    assert!(replica.store().unsent(1, 1).unwrap()[0].hlc > rows[2].hlc);
    compare(&replica, 0);
}

#[test]
fn redo_creation_undeletes_and_preserves_hidden_writes() {
    let mut workspace = Workspace::open_in_memory().unwrap();
    let page = workspace.page("Redo").unwrap();
    let block = shape(&workspace).nodes[&page].children[0];
    let mut peer = Workspace::open_in_memory().unwrap();
    peer.apply_remote(Some(1), &originals(&workspace)).unwrap();
    workspace.undo().unwrap();
    peer.apply(EditBlock { block, content: "while hidden".into() }).unwrap();
    let child = NodeId::generate();
    peer.apply(InsertBlock {
        parent: block,
        block: child,
        order: "V".into(),
        content: "child".into(),
    })
    .unwrap();
    workspace.apply_remote(Some(1), &originals(&peer)).unwrap();
    assert!(shape(&workspace).tombstones.contains_key(&child));
    assert_eq!(workspace.deleted_items()[&child], block);
    let before = workspace.store().last_change().unwrap();
    workspace.redo().unwrap();
    let changes = workspace.store().changes_since(before).unwrap();
    assert_eq!(changes.len(), 2);
    assert!(changes.iter().all(|e| matches!(kastalia_storage::decode_op(&e.op), Some(kastalia_domain::Op::Undelete(_)))));
    assert_eq!(shape(&workspace).nodes[&block].content, "while hidden");
    assert_eq!(shape(&workspace).nodes[&block].children, [child]);
    compare(&workspace, 0);
}

/// Live content as every replica should show it: each node's row, without the order of children
/// among equal keys, which the id breaks the same way everywhere.
fn shape(workspace: &Workspace) -> Graph {
    workspace.read(Graph::clone)
}

/* === Tests === */

#[test]
fn offline_bibliography_additions_merge_or_preserve_a_conflict() {
    use kastalia_bibliography::Bibliography;
    use std::fs;
    for (seed, same_key) in [("", false), ("# Shared\nstart: {type: Book}\n", false), ("", true)] {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user");
        let mut host = Workspace::open(dir.path().join("host.db")).unwrap();
        host.start_hosting().unwrap();
        let mut peer = join_into(&host, Workspace::open(dir.path().join("peer.db")).unwrap());
        let a = dir.path().join("host.typst/bibliography.yml");
        let b = dir.path().join("peer.typst/bibliography.yml");
        for path in [&a, &b] {
            fs::create_dir(path.parent().unwrap()).unwrap();
        }
        if !seed.is_empty() {
            fs::write(&a, seed).unwrap();
            host.sync_project(&user, false).unwrap();
            peer.blobs().put(seed.as_bytes()).unwrap();
            pull(&mut peer, &host);
            peer.sync_project(&user, false).unwrap();
        }
        let left = format!("{seed}one: {{type: Book, title: First}} # left\n");
        let key = if same_key { "one" } else { "two" };
        let right = format!("{seed}{key}: {{type: Book, title: Second}} # right\n");
        fs::write(&a, &left).unwrap();
        fs::write(&b, &right).unwrap();
        peer.blobs().put(left.as_bytes()).unwrap();
        host.blobs().put(right.as_bytes()).unwrap();
        host.sync_project(&user, false).unwrap();
        peer.sync_project(&user, false).unwrap();
        push(&mut peer, &mut host);
        pull(&mut peer, &host);
        let host_report = host.sync_project(&user, false).unwrap();
        let peer_report = peer.sync_project(&user, false).unwrap();
        if same_key {
            let copies = [(&a, host_report), (&b, peer_report)]
                .into_iter()
                .flat_map(|(path, report)| {
                    report.conflicts.into_iter().map(move |name| fs::read_to_string(path.with_file_name(name)).unwrap())
                })
                .collect::<Vec<_>>();
            assert_eq!(copies.len(), 1);
            assert_ne!(copies[0], fs::read_to_string(&a).unwrap());
        } else {
            assert!(host_report.conflicts.is_empty() && peer_report.conflicts.is_empty());
            assert_eq!(host_report.published.len() + peer_report.published.len(), 1);
            host.blobs().put(&fs::read(&b).unwrap()).unwrap();
            peer.blobs().put(&fs::read(&a).unwrap()).unwrap();
            push(&mut peer, &mut host);
            pull(&mut peer, &host);
            for ws in [&mut host, &mut peer] {
                let report = ws.sync_project(&user, false).unwrap();
                assert!(report.published.is_empty() && report.conflicts.is_empty());
            }
            let merged = fs::read_to_string(&a).unwrap();
            assert!(merged.starts_with(seed) && merged.contains("# left") && merged.contains("# right"));
            let library = Bibliography::read(&merged);
            assert!(library.get("one").is_some() && library.get("two").is_some());
        }
        assert_eq!(fs::read(&a).unwrap(), fs::read(&b).unwrap());
        assert_eq!(shape(&host), shape(&peer));
    }
}

#[test]
fn concurrent_project_registers() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let mut host = Workspace::open(dir.path().join("host.db")).unwrap();
    host.start_hosting().unwrap();
    let mut peer = join_into(&host, Workspace::open(dir.path().join("peer.db")).unwrap());
    let a = dir.path().join("host.typst");
    let b = dir.path().join("peer.typst");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let a = a.join("lib.typ");
    let b = b.join("lib.typ");
    // Both Replicas Have Already Committed Before They Exchange Operations.
    for (ours, theirs) in [("one", Some("two")), ("three", None), ("four", Some("five"))] {
        fs::write(&a, ours).unwrap();
        peer.blobs().put(ours.as_bytes()).unwrap();
        if let Some(content) = theirs {
            fs::write(&b, content).unwrap();
            host.blobs().put(content.as_bytes()).unwrap();
        } else {
            fs::remove_file(&b).unwrap();
        }
        host.sync_project(&dir.path().join("user"), false).unwrap();
        peer.sync_project(&dir.path().join("user"), false).unwrap();
        push(&mut peer, &mut host);
        pull(&mut peer, &host);
        assert_eq!(shape(&host), shape(&peer));
        let left = host.sync_project(&dir.path().join("user"), false).unwrap();
        let right = peer.sync_project(&dir.path().join("user"), false).unwrap();
        assert!(left.published.is_empty() && right.published.is_empty());
        assert_eq!([left.superseded, right.superseded].concat(), ["lib.typ"]);
        assert_eq!(fs::read(&a).ok(), fs::read(&b).ok());
        assert!(theirs.is_none() || a.exists());
    }
}

#[test]
fn project_replicas() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let mut host = Workspace::open(dir.path().join("host.db")).unwrap();
    host.start_hosting().unwrap();
    let mut peer = join_into(&host, Workspace::open(dir.path().join("peer.db")).unwrap());
    let a = dir.path().join("host.typst");
    let b = dir.path().join("peer.typst");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    fs::write(a.join("lib.typ"), "first").unwrap();
    fs::write(b.join("anki.typ"), "other").unwrap();
    host.sync_project(&dir.path().join("user"), false).unwrap();
    peer.sync_project(&dir.path().join("user"), false).unwrap();
    push(&mut peer, &mut host);
    pull(&mut peer, &host);
    assert_eq!(shape(&host), shape(&peer));
    assert_eq!(peer.sync_project(&dir.path().join("user"), false).unwrap().pending, ["lib.typ"]);
    host.blobs().put(b"other").unwrap();
    peer.blobs().put(b"first").unwrap();
    peer.sync_project(&dir.path().join("user"), false).unwrap();
    host.sync_project(&dir.path().join("user"), false).unwrap();
    assert_eq!(fs::read(a.join("anki.typ")).unwrap(), b"other");
    assert_eq!(fs::read(b.join("lib.typ")).unwrap(), b"first");

    // A Later Edit That Saw the First Publication Is Not a Concurrent Winner.
    fs::write(b.join("lib.typ"), "second").unwrap();
    peer.sync_project(&dir.path().join("user"), false).unwrap();
    host.blobs().put(b"second").unwrap();
    push(&mut peer, &mut host);
    let report = host.sync_project(&dir.path().join("user"), false).unwrap();
    assert!(report.superseded.is_empty());
    assert_eq!(fs::read(a.join("lib.typ")).unwrap(), b"second");

    // A Local Save and an Incoming Save.
    fs::write(a.join("lib.typ"), "remote").unwrap();
    fs::write(b.join("lib.typ"), "local").unwrap();
    host.sync_project(&dir.path().join("user"), false).unwrap();
    pull(&mut peer, &host);
    peer.blobs().put(b"remote").unwrap();
    let conflict = peer.sync_project(&dir.path().join("user"), false).unwrap().conflicts.remove(0);
    assert_eq!(fs::read(b.join(&conflict)).unwrap(), b"local");
    assert_eq!(fs::read(b.join("lib.typ")).unwrap(), b"remote");

    // An Incoming Delete Preserves an Unpublished Edit.
    fs::remove_file(a.join("lib.typ")).unwrap();
    fs::write(b.join("lib.typ"), "saved").unwrap();
    host.sync_project(&dir.path().join("user"), false).unwrap();
    pull(&mut peer, &host);
    let conflict = peer.sync_project(&dir.path().join("user"), false).unwrap().conflicts.remove(0);
    assert_eq!(fs::read(b.join(&conflict)).unwrap(), b"saved");
    assert!(!b.join("lib.typ").exists());

    // The Same File Register Can Be Reattached.
    fs::write(a.join("lib.typ"), "again").unwrap();
    host.sync_project(&dir.path().join("user"), false).unwrap();
    pull(&mut peer, &host);
    peer.blobs().put(b"again").unwrap();
    peer.sync_project(&dir.path().join("user"), false).unwrap();
    assert_eq!(fs::read(b.join("lib.typ")).unwrap(), b"again");
}

#[test]
fn a_joined_replica_starts_from_originals_and_follows_edits() {
    let mut host = Workspace::open_in_memory().unwrap();
    let (page, block) = (NodeId::generate(), NodeId::generate());
    host.apply(CreatePage {
        page,
        title: "Notes".into(),
        journal: None,
        block,
    })
    .unwrap();
    host.apply(EditBlock { block, content: "before sharing".into() }).unwrap();
    host.start_hosting().unwrap();
    let mut replica = join(&host);
    assert_eq!(shape(&replica), shape(&host));
    assert!(replica.store().unsent(1, 10).unwrap().is_empty());

    host.apply(EditBlock { block, content: "from the host".into() }).unwrap();
    pull(&mut replica, &host);
    assert_eq!(replica.read(|graph| graph.node(block).unwrap().content.clone()), "from the host");

    replica
        .apply(EditBlock {
            block,
            content: "from the replica".into(),
        })
        .unwrap();
    push(&mut replica, &mut host);
    assert_eq!(host.read(|graph| graph.node(block).unwrap().content.clone()), "from the replica");
    assert!(replica.store().unsent(1, 10).unwrap().is_empty());
    pull(&mut replica, &host);
    assert_eq!(shape(&replica), shape(&host));

    // Remote Operations Never Enter the Person's Undo.
    assert!(host.undo().unwrap());
    assert_eq!(host.read(|graph| graph.node(block).unwrap().content.clone()), "from the replica");
    assert_eq!(host.conflicts(), &[kastalia_domain::merge::Field::Text(block)]);
}

#[test]
fn a_batch_that_fails_to_store_is_pulled_again() {
    let mut host = Workspace::open_in_memory().unwrap();
    let (page, block) = (NodeId::generate(), NodeId::generate());
    host.apply(CreatePage {
        page,
        title: "Notes".into(),
        journal: None,
        block,
    })
    .unwrap();
    host.start_hosting().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut replica = join_into(&host, Workspace::open(&path).unwrap());
    let cursor = replica.store().cursor(1).unwrap();

    // The Disk Refuses the Host's Next Operation, as When It Is Full.
    let disk = rusqlite::Connection::open(&path).unwrap();
    let host_device = host.store().device_id().to_string();
    disk.execute_batch(&format!(
        "CREATE TRIGGER full BEFORE INSERT ON changes WHEN NEW.device = '{host_device}' BEGIN SELECT RAISE(ABORT, 'disk full'); END"
    ))
    .unwrap();
    host.apply(EditBlock { block, content: "from the host".into() }).unwrap();
    let batch = host.store().sequenced_after(None, cursor, 10_000).unwrap();
    assert!(replica.apply_remote(Some(1), &batch).is_err());
    assert_eq!(replica.store().cursor(1).unwrap(), cursor, "the cursor stays before the batch it could not store");

    // The Same Batch Comes Again Once the Disk Has Room, and Is Logged as the Host's, Not as This Device's.
    disk.execute_batch("DROP TRIGGER full").unwrap();
    pull(&mut replica, &host);
    assert_eq!(shape(&replica), shape(&host));
    assert!(replica.store().unsent(1, 10).unwrap().is_empty(), "nothing of the host's is pushed back as this device's");
    assert!(replica.store().contains(host.store().device_id(), batch[0].counter).unwrap());

    // Lost Before It Was Stored, the Batch Is Still Recoverable After a Restart.
    disk.execute_batch(&format!(
        "CREATE TRIGGER full BEFORE INSERT ON changes WHEN NEW.device = '{host_device}' BEGIN SELECT RAISE(ABORT, 'disk full'); END"
    ))
    .unwrap();
    host.apply(EditBlock {
        block,
        content: "after the restart".into(),
    })
    .unwrap();
    let cursor = replica.store().cursor(1).unwrap();
    assert!(replica.apply_remote(Some(1), &host.store().sequenced_after(None, cursor, 10_000).unwrap()).is_err());
    replica.close().unwrap();
    disk.execute_batch("DROP TRIGGER full").unwrap();
    let mut replica = Workspace::open(&path).unwrap();
    assert_eq!(replica.store().cursor(1).unwrap(), cursor);
    pull(&mut replica, &host);
    assert_eq!(shape(&replica), shape(&host));
    assert!(replica.store().unsent(1, 10).unwrap().is_empty());
    replica.close().unwrap();
}

#[test]
fn an_outbox_made_under_an_earlier_device_id_is_still_acknowledged() {
    let mut host = Workspace::open_in_memory().unwrap();
    let (page, block) = (NodeId::generate(), NodeId::generate());
    host.apply(CreatePage {
        page,
        title: "Notes".into(),
        journal: None,
        block,
    })
    .unwrap();
    host.start_hosting().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("graph.db");
    let mut replica = join_into(&host, Workspace::open(&path).unwrap());
    replica.apply(EditBlock { block, content: "offline".into() }).unwrap();
    let before = replica.store().device_id();
    replica.close().unwrap();

    // The Folder Moves to Another Disk, So the File Opens With a Device Id of Its Own.
    let moved = directory.path().join("moved.db");
    std::fs::copy(&path, &moved).unwrap();
    let mut replica = Workspace::open(&moved).unwrap();
    assert_ne!(replica.store().device_id(), before);
    push(&mut replica, &mut host);
    pull(&mut replica, &host);
    assert!(replica.store().unsent(1, 10).unwrap().is_empty(), "the edit made before the new id is acknowledged");
    assert_eq!(shape(&replica), shape(&host));
    replica.close().unwrap();
}

#[test]
fn a_pending_local_write_loses_to_a_newer_remote_one() {
    let mut host = Workspace::open_in_memory().unwrap();
    let (page, block) = (NodeId::generate(), NodeId::generate());
    host.apply(CreatePage {
        page,
        title: "Notes".into(),
        journal: None,
        block,
    })
    .unwrap();
    host.start_hosting().unwrap();
    let mut replica = join(&host);

    replica.apply(EditBlock { block, content: "replica".into() }).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    host.apply(EditBlock { block, content: "host".into() }).unwrap();
    pull(&mut replica, &host);
    assert_eq!(replica.read(|graph| graph.node(block).unwrap().content.clone()), "host");
    push(&mut replica, &mut host);
    pull(&mut replica, &host);
    assert_eq!(host.read(|graph| graph.node(block).unwrap().content.clone()), "host");
    assert_eq!(shape(&replica), shape(&host));
}

#[test]
fn concurrent_moves_that_would_cycle_converge() {
    let mut host = Workspace::open_in_memory().unwrap();
    let (page, a) = (NodeId::generate(), NodeId::generate());
    host.apply(CreatePage {
        page,
        title: "Notes".into(),
        journal: None,
        block: a,
    })
    .unwrap();
    let b = NodeId::generate();
    let order = host.read(|graph| graph.order_at(page, 1, None));
    host.apply(InsertBlock {
        block: b,
        parent: page,
        order,
        content: "b".into(),
    })
    .unwrap();
    host.start_hosting().unwrap();
    let mut replica = join(&host);

    let order = host.read(|graph| graph.order_at(a, 0, Some(b)));
    host.apply(MoveBlock { block: b, parent: a, order }).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let order = replica.read(|graph| graph.order_at(b, 0, Some(a)));
    replica.apply(MoveBlock { block: a, parent: b, order }).unwrap();
    pull(&mut replica, &host);
    push(&mut replica, &mut host);
    pull(&mut replica, &host);
    assert_eq!(shape(&replica), shape(&host));
    assert_eq!(host.read(|graph| graph.node(b).unwrap().parent), Some(a));
}

#[test]
fn shuffled_concurrent_histories_converge() {
    for seed in 1..=12_u64 {
        let mut sequence = Sequence(0x9E37_79B9_7F4A_7C15 ^ seed.wrapping_mul(0x1234_5678_9ABC_DEF1));
        let mut host = Workspace::open_in_memory().unwrap();
        let (page, block) = (NodeId::generate(), NodeId::generate());
        host.apply(CreatePage {
            page,
            title: "Notes".into(),
            journal: None,
            block,
        })
        .unwrap();
        for index in 0..6 {
            let order = host.read(|graph| graph.order_at(page, index + 1, None));
            host.apply(InsertBlock {
                block: NodeId::generate(),
                parent: page,
                order,
                content: format!("block {index}"),
            })
            .unwrap();
        }
        host.start_hosting().unwrap();
        let mut replicas = vec![join(&host), join(&host)];
        for _ in 0..60 {
            match sequence.below(5) {
                0 => edit(&mut host, &mut sequence, 0),
                1 | 2 => {
                    let index = sequence.below(replicas.len());
                    edit(&mut replicas[index], &mut sequence, index + 1);
                }
                3 => {
                    let index = sequence.below(replicas.len());
                    push(&mut replicas[index], &mut host);
                }
                _ => {
                    let index = sequence.below(replicas.len());
                    pull(&mut replicas[index], &host);
                }
            }
        }
        for _ in 0..2 {
            for replica in &mut replicas {
                push(replica, &mut host);
            }
        }
        for replica in &mut replicas {
            pull(replica, &host);
        }
        for (index, replica) in replicas.iter().enumerate() {
            assert_eq!(shape(replica), shape(&host), "seed {seed}: replica {index} diverged");
        }
    }
}

#[test]
fn late_birth_exposes_the_newest_masked_text_after_reopen() {
    use kastalia_domain::merge::Hlc;
    let mut source = Workspace::open_in_memory().unwrap();
    let page = source.page("Late birth").unwrap();
    let block = shape(&source).nodes[&page].children[0];
    for value in ["older", "newer"] {
        source.apply(EditBlock { block, content: value.into() }).unwrap();
    }
    let mut ops = originals(&source);
    for (op, ms) in ops.iter_mut().zip([1, 5, 3, 4]) {
        op.hlc = Hlc::pack(ms, 0).unwrap().packed();
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("late.db");
    let mut writer = Workspace::open(&path).unwrap();
    writer.apply_remote(Some(1), &ops).unwrap();
    assert_eq!(shape(&writer).nodes[&block].content, "");
    writer.close().unwrap();

    let mut writer = Workspace::open(&path).unwrap();
    let mut early = ops[1].clone();
    early.device = NodeId::generate();
    early.hlc = Hlc::pack(2, 0).unwrap().packed();
    writer.apply_remote(Some(1), &[early]).unwrap();
    assert_eq!(shape(&writer).nodes[&block].content, "newer");
    writer.apply_remote(Some(1), &ops).unwrap();
    let mut conflict = ops[2].clone();
    conflict.op = ops[3].op.clone();
    assert!(writer.apply_remote(Some(1), &[conflict]).is_err());
    compare(&writer, 5);
    writer.close().unwrap();
    compare(&Workspace::open(path).unwrap(), 5);
}

#[test]
fn late_move_after_reopen_uses_the_warm_suffix() {
    use kastalia_domain::merge::{Hlc, Tree};
    use kastalia_domain::{Op, PlaceNode};
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("moves.db");
    let mut workspace = Workspace::open(&path).unwrap();
    let page = workspace.page("Moves").unwrap();
    let block = shape(&workspace).nodes[&page].children[0];
    let mut envelope = originals(&workspace).pop().unwrap();
    let now = Hlc::from_packed(envelope.hlc).unwrap().physical_ms() + 10;
    envelope.device = NodeId::generate();
    envelope.counter = 1;
    envelope.hlc = Hlc::pack(now, 2).unwrap().packed();
    envelope.op = kastalia_storage::store::encode_op(&Op::Place(PlaceNode {
        node: block,
        parent: page,
        order: "W".into(),
    }));
    workspace.apply_remote(Some(1), std::slice::from_ref(&envelope)).unwrap();
    workspace.close().unwrap();
    let mut workspace = Workspace::open(&path).unwrap();
    assert_eq!(workspace.store().merge().window_len(Tree::Outline), 2);
    envelope.counter = 2;
    envelope.hlc = Hlc::pack(now, 1).unwrap().packed();
    let batch = workspace.store_mut().prepare_remote(Some(1), std::slice::from_ref(&envelope), now).unwrap();
    assert!(!batch.delta.replay[&Tree::Outline].rebuilt);
    assert_eq!(batch.delta.replay[&Tree::Outline].visited, 2);
    workspace.store_mut().reload_merge().unwrap();
    workspace.apply_remote(Some(1), &[envelope]).unwrap();
    compare(&workspace, 1);
}

#[test]
fn host_does_not_ack_a_future_push_before_admission() {
    use kastalia_domain::merge::Hlc;
    let mut client = Workspace::open_in_memory().unwrap();
    client.page("Mixed").unwrap();
    let mut ops = originals(&client);
    let now = kastalia_storage::store::now();
    ops[0].hlc = Hlc::pack(now + 400_000, 0).unwrap().packed();
    let mut host = Workspace::open_in_memory().unwrap();
    host.start_hosting().unwrap();
    host.apply_remote_at(None, &ops, now).unwrap();
    assert_eq!(host.store().head(), 1);
    assert_eq!(host.store().sequence_of(None, ops[0].device, ops[0].counter).unwrap(), None);
    host.apply_remote_at(None, &[], now + 100_000).unwrap();
    assert_eq!(host.store().head(), 2);
    host.apply_remote_at(None, &ops, now + 100_000).unwrap();
    assert_eq!(host.store().head(), 2);
    compare(&host, 2);
}

#[test]
fn file_blocks_survive_redo_reverse_delivery_and_reopen() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("files.db");
    let mut writer = Workspace::open(&path).unwrap();
    let page = writer.page("Files").unwrap();
    let ids = writer.add_files(page, &[("notes.txt".into(), b"body".to_vec())]).unwrap();
    let expected = shape(&writer);
    let hash = kastalia_domain::file_block::file_of(&expected.nodes[&ids[0]]).unwrap().hash;
    assert!(writer.undo().unwrap());
    assert!(shape(&writer).tombstone(ids[0]).is_some());
    assert!(writer.redo().unwrap());
    assert_eq!(shape(&writer), expected);
    let mut reader = Workspace::open_in_memory().unwrap();
    for e in originals(&writer).into_iter().rev() {
        reader.apply_remote(Some(1), &[e]).unwrap();
    }
    assert_eq!(shape(&reader), expected);
    compare(&reader, 3);
    writer.close().unwrap();
    let reopened = Workspace::open(&path).unwrap();
    assert_eq!(shape(&reopened), expected);
    assert_eq!(reopened.blobs().get(&hash).unwrap(), b"body");
    compare(&reopened, 3);
}

#[test]
fn undo_updates_an_owned_field_hidden_by_a_peer() {
    let mut writer = Workspace::open_in_memory().unwrap();
    let page = writer.page("Hidden").unwrap();
    let block = shape(&writer).nodes[&page].children[0];
    writer.apply(EditBlock { block, content: "local".into() }).unwrap();
    let mut peer = Workspace::open_in_memory().unwrap();
    peer.apply_remote(Some(1), &originals(&writer)).unwrap();
    peer.apply(DeleteBlock { block }).unwrap();
    writer.apply_remote(Some(1), &originals(&peer)).unwrap();
    assert!(writer.undo().unwrap());
    assert!(writer.conflicts().is_empty());
    assert!(shape(&writer).tombstones[&block].content.is_empty());
    assert!(writer.redo().unwrap());
    assert_eq!(shape(&writer).tombstones[&block].content, "local");
    compare(&writer, 4);
}

#[test]
fn independent_link_receipts() {
    let mut host = Workspace::open_in_memory().unwrap();
    host.page("A").unwrap();
    host.start_hosting().unwrap();
    let mut ops = host.store().sequenced_after(None, 0, 10).unwrap();
    let mut bridge = Workspace::open_in_memory().unwrap();
    let a = bridge.store_mut().add_link("first", "a").unwrap();
    let b = bridge.store_mut().add_link("second", "b").unwrap();
    bridge.apply_remote(Some(a), &ops).unwrap();
    assert!(bridge.store().unsent(a, 10).unwrap().is_empty());
    assert_eq!(bridge.store().unsent(b, 10).unwrap().len(), 2);
    let first = &ops[0];
    bridge.store_mut().park(b, &[(first.device, first.counter, "denied".into())], i64::MAX).unwrap();
    assert_eq!(bridge.store().unsent(b, 10).unwrap()[0].counter, ops[1].counter);
    bridge.acknowledge(b, &[(ops[1].device, ops[1].counter, 1)]).unwrap();
    assert_eq!(bridge.store().cursor(b).unwrap(), 0);
    ops[0].server_seq = Some(2);
    ops[0].actor = "peer:Another name".into();
    bridge.apply_remote(Some(b), &ops[..1]).unwrap();
    assert_eq!(bridge.store().cursor(b).unwrap(), 2);
    assert_eq!(bridge.store().cursor(a).unwrap(), 2);
    assert_eq!(bridge.store().last_change().unwrap(), 2);
    assert_eq!(bridge.store().sequence_of(Some(a), ops[0].device, ops[0].counter).unwrap(), Some(1));
    assert_eq!(bridge.store().sequence_of(Some(b), ops[0].device, ops[0].counter).unwrap(), Some(2));
    assert_eq!(bridge.store().merge().ledger(), host.store().merge().ledger());
}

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
    SetProperty, snapshot,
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
    let unsent = replica.store().unsent(10_000).unwrap();
    if unsent.is_empty() {
        return;
    }
    host.apply_remote(&unsent).unwrap();
    let acks: Vec<(NodeId, i64, i64)> = unsent
        .into_iter()
        .filter_map(|envelope| {
            let seq = host.store().sequence_of(envelope.device, envelope.counter).unwrap()?;
            Some((envelope.device, envelope.counter, seq))
        })
        .collect();
    replica.acknowledge(&acks).unwrap();
}

/// Brings a replica up to the host's log, as Pull does.
fn pull(replica: &mut Workspace, host: &Workspace) {
    let after = replica.store().cursor().unwrap();
    let ops = host.store().sequenced_after(after, 10_000).unwrap();
    replica.apply_remote(&ops).unwrap();
}

/// Starts a replica from the host's snapshot, as joining does.
fn join(host: &Workspace) -> Workspace {
    join_into(host, Workspace::open_in_memory().unwrap())
}

/// Builds `replica`, an empty graph, from the host's snapshot.
fn join_into(host: &Workspace, mut replica: Workspace) -> Workspace {
    replica.store_mut().adopt_graph_id(host.store().graph_id()).unwrap();
    let head = host.store().head();
    let ops = host.read(snapshot);
    let origin = NodeId::derive(host.store().graph_id(), &format!("snapshot-{head}"));
    let envelopes: Vec<Envelope> = ops
        .iter()
        .zip(1..)
        .map(|(op, counter)| Envelope {
            device: origin,
            counter,
            hlc: 0,
            at: 0,
            actor: "sync".into(),
            cause: "edit".into(),
            edit: "snapshot".into(),
            batch: 1,
            op: kastalia_storage::store::encode_op(op),
            server_seq: Some(0),
        })
        .collect();
    replica.apply_remote(&envelopes).unwrap();
    replica.store_mut().advance(head).unwrap();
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

/// Live content as every replica should show it: each node's row, without the order of children
/// among equal keys, which the id breaks the same way everywhere.
fn shape(workspace: &Workspace) -> Graph {
    workspace.read(Graph::clone)
}

/* === Tests === */

#[test]
fn a_joined_replica_starts_from_the_snapshot_and_follows_edits() {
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
    assert!(replica.store().unsent(10).unwrap().is_empty());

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
    assert!(replica.store().unsent(10).unwrap().is_empty());
    pull(&mut replica, &host);
    assert_eq!(shape(&replica), shape(&host));

    // Remote Operations Never Enter the Person's Undo.
    assert!(host.undo().unwrap());
    assert_eq!(host.read(|graph| graph.node(block).unwrap().content.clone()), "before sharing");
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
    let cursor = replica.store().cursor().unwrap();

    // The Disk Refuses the Host's Next Operation, as When It Is Full.
    let disk = rusqlite::Connection::open(&path).unwrap();
    let host_device = host.store().device_id().to_string();
    disk.execute_batch(&format!(
        "CREATE TRIGGER full BEFORE INSERT ON changes WHEN NEW.device = '{host_device}' BEGIN SELECT RAISE(ABORT, 'disk full'); END"
    ))
    .unwrap();
    host.apply(EditBlock { block, content: "from the host".into() }).unwrap();
    let batch = host.store().sequenced_after(cursor, 10_000).unwrap();
    assert!(replica.apply_remote(&batch).is_err());
    assert_eq!(replica.store().cursor().unwrap(), cursor, "the cursor stays before the batch it could not store");

    // The Same Batch Comes Again Once the Disk Has Room, and Is Logged as the Host's, Not as This Device's.
    disk.execute_batch("DROP TRIGGER full").unwrap();
    pull(&mut replica, &host);
    assert_eq!(shape(&replica), shape(&host));
    assert!(replica.store().unsent(10).unwrap().is_empty(), "nothing of the host's is pushed back as this device's");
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
    let cursor = replica.store().cursor().unwrap();
    assert!(replica.apply_remote(&host.store().sequenced_after(cursor, 10_000).unwrap()).is_err());
    replica.close().unwrap();
    disk.execute_batch("DROP TRIGGER full").unwrap();
    let mut replica = Workspace::open(&path).unwrap();
    assert_eq!(replica.store().cursor().unwrap(), cursor);
    pull(&mut replica, &host);
    assert_eq!(shape(&replica), shape(&host));
    assert!(replica.store().unsent(10).unwrap().is_empty());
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
    assert!(replica.store().unsent(10).unwrap().is_empty(), "the edit made before the new id is acknowledged");
    assert_eq!(shape(&replica), shape(&host));
    replica.close().unwrap();
}

#[test]
fn a_pending_local_write_wins_over_an_earlier_remote_one() {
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

    host.apply(EditBlock { block, content: "host".into() }).unwrap();
    replica.apply(EditBlock { block, content: "replica".into() }).unwrap();
    pull(&mut replica, &host);
    assert_eq!(replica.read(|graph| graph.node(block).unwrap().content.clone()), "replica");
    push(&mut replica, &mut host);
    pull(&mut replica, &host);
    assert_eq!(host.read(|graph| graph.node(block).unwrap().content.clone()), "replica");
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

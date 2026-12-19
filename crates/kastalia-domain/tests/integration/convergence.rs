/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Seeded delivery over independent receipt logs, with one or two clients bridging every server.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, BTreeSet};

// Third Party Imports
use harmos_runtime::state::Transaction;
use kastalia_domain::merge::{Merge, Version};
use kastalia_domain::{
    ArrangePages, AttachFile, CreatePage, DeleteBlock, DeleteNode, DetachFile, Edit, EditBlock, File, FileId, InsertBlock, Kind, MoveBlock,
    NodeId, Op, PageParent, Property, SetCollapsed, SetProperty, UndeleteNode,
};

// Local Imports
use super::{PAGE, X, Y, Z, create, file, link, place, reference, siblings, text, version};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

type Log = BTreeMap<Version, Op>;

/* === Structs === */

struct Random(u64);

#[derive(Default)]
struct Replica {
    state: Merge,
    log: Log,
    deliveries: Vec<Version>,
    counter: i64,
}

#[derive(Default)]
struct Server {
    log: Log,
    receipts: Vec<Version>,
}

struct Link {
    client: usize,
    server: usize,
    acked: BTreeSet<Version>,
}

struct Network {
    replicas: Vec<Replica>,
    servers: Vec<Server>,
    links: Vec<Link>,
    queue: Vec<Message>,
}

/* === Enums === */

#[derive(Clone, Copy)]
enum Message {
    Push(usize, Version),
    Ack(usize, Version),
    Pull(usize, Version),
}

/* === Traits === */

/* === Implementations === */

impl Random {
    fn pick(&mut self, count: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 as usize % count
    }
}

impl Replica {
    fn receive(&mut self, v: Version, op: Op) {
        let delta = self.state.merge([(v, op.clone())], 1000).unwrap();
        let fresh = self.log.insert(v, op).is_none();
        assert_eq!(delta.accepted.len(), usize::from(fresh));
        if fresh {
            self.deliveries.push(v);
        }
    }

    fn issue(&mut self, device: NodeId, edit: Edit, now: i64) {
        edit.check(&self.state.projection().graph).unwrap();
        let mut clock = self.state.clock();
        for op in edit.ops() {
            let v = Version::issue(device, &mut self.counter, &mut clock, now).unwrap();
            self.receive(v, op);
        }
    }

    fn edit(&mut self, device: NodeId, random: &mut Random) {
        let graph = self.state.projection().graph;
        let blocks: Vec<_> = graph.nodes.iter().filter(|(_, n)| n.kind == Kind::Block).map(|(&id, _)| id).collect();
        let pages = graph.pages();
        let page = pages[random.pick(pages.len())];
        let new = NodeId(device.0 * 1000 + self.counter as u128 + 1);
        let insert = || {
            Edit::from(InsertBlock {
                block: new,
                parent: page,
                order: "V".into(),
                content: "insert".into(),
            })
        };
        let Some(&block) = blocks.get(random.pick(blocks.len().max(1))) else {
            self.issue(device, insert(), 500);
            return;
        };
        let other = blocks[random.pick(blocks.len())];
        let content = format!("device {} [[P1]] #work", device.0);
        let edit: Edit = match random.pick(9) {
            0 => insert(),
            1 => EditBlock { block, content }.into(),
            2 => SetCollapsed { block, collapsed: random.pick(2) == 0 }.into(),
            3 => SetProperty {
                node: block,
                key: format!("tags/{}", random.pick(3)),
                value: (random.pick(2) == 0).then_some(Property { value: content, ..Property::default() }),
            }
            .into(),
            4 => DeleteBlock { block }.into(),
            5 => {
                let parent = pages[random.pick(pages.len())];
                ArrangePages {
                    parents: vec![PageParent {
                        page,
                        parent: (parent != page).then_some(parent),
                    }],
                    ..ArrangePages::default()
                }
                .into()
            }
            6 => match graph.nodes[&block].files.first() {
                Some(file) => DetachFile { node: block, file: file.id }.into(),
                None => AttachFile {
                    node: block,
                    file: File {
                        id: FileId(new.0),
                        hash: "a".repeat(64),
                        name: content,
                        mime: "text/plain".into(),
                        size: 42,
                    },
                }
                .into(),
            },
            _ => MoveBlock {
                block,
                parent: if graph.is_within(other, block) { page } else { other },
                order: "W".into(),
            }
            .into(),
        };
        let valid = if edit.check(&graph).is_ok() { edit } else { insert() };
        self.issue(device, valid, 500 + random.pick(8) as i64);
    }

    fn verify(&self) {
        let (fields, expected) = reference::fold(&self.log);
        let actual = self.state.projection();
        if self.state.ledger() != &fields || actual != expected {
            let mut trace = self.deliveries.clone();
            for v in &self.deliveries {
                let smaller: Vec<_> = trace.iter().copied().filter(|key| key != v).collect();
                let mut reduced = Replica::default();
                for &key in &smaller {
                    reduced.receive(key, self.log[&key].clone());
                }
                let (ledger, view) = reference::fold(&reduced.log);
                if reduced.state.ledger() != &ledger || reduced.state.projection() != view {
                    trace = smaller;
                }
            }
            panic!("merge differs from sorted fold, reduced deliveries {trace:?}");
        }
        let mut placed = BTreeSet::new();
        for (&id, node) in &actual.graph.nodes {
            for child in &node.children {
                assert!(placed.insert(child));
                assert_eq!(actual.graph.nodes[child].parent, Some(id));
            }
            if node.kind == Kind::Block {
                assert!(actual.graph.page_of(id).is_some());
            }
        }
        assert_eq!(placed.len() + actual.graph.pages().len(), actual.graph.nodes.len());
        let index = actual.index();
        assert_eq!(index.search(&actual.graph, "work", 20), expected.index().search(&expected.graph, "work", 20));
    }
}

impl Network {
    fn new(n: usize, m: usize, bridges: usize) -> Self {
        let mut baseline = Replica::default();
        for id in 1..=3 {
            baseline.issue(
                NodeId(1),
                CreatePage {
                    page: NodeId(id),
                    block: NodeId(10 + id),
                    title: format!("P{id}"),
                    journal: None,
                }
                .into(),
                100,
            );
        }
        let mut replicas = Vec::new();
        let mut links = Vec::new();
        for client in 0..n {
            let mut replica = Replica::default();
            for (&v, op) in &baseline.log {
                replica.receive(v, op.clone());
            }
            replicas.push(replica);
            for server in 0..m {
                if client < bridges || server == client % m {
                    links.push(Link { client, server, acked: BTreeSet::new() });
                }
            }
        }
        Self {
            replicas,
            servers: (0..m).map(|_| Server::default()).collect(),
            links,
            queue: Vec::new(),
        }
    }

    fn enqueue(&mut self, partitioned: bool) {
        for (i, link) in self.links.iter().enumerate() {
            if partitioned && link.server != link.client % self.servers.len() {
                continue;
            }
            let local = &self.replicas[link.client].log;
            for &v in local.keys() {
                if !link.acked.contains(&v) {
                    self.queue.push(Message::Push(i, v));
                }
            }
            for &v in &self.servers[link.server].receipts {
                if !local.contains_key(&v) {
                    self.queue.push(Message::Pull(i, v));
                }
            }
        }
    }

    fn deliver(&mut self, message: Message) {
        match message {
            Message::Push(i, v) => {
                let link = &self.links[i];
                let op = &self.replicas[link.client].log[&v];
                let server = &mut self.servers[link.server];
                if let Some(original) = server.log.insert(v, op.clone()) {
                    assert_eq!(&original, op);
                } else {
                    server.receipts.push(v);
                }
                self.queue.push(Message::Ack(i, v));
            }
            Message::Pull(i, v) => {
                let link = &self.links[i];
                let op = self.servers[link.server].log[&v].clone();
                self.replicas[link.client].receive(v, op);
            }
            Message::Ack(i, v) => {
                self.links[i].acked.insert(v);
            }
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

#[test]
fn relay_convergence() {
    for seed in 1..=24 {
        let mut random = Random(seed);
        let bridges = 1 + seed as usize % 2;
        let m = 2 + seed as usize % 3;
        let n = m + bridges + random.pick(3);
        eprintln!("seed {seed}, {n} replicas, {m} servers, {bridges} bridges");
        let mut network = Network::new(n, m, bridges);
        for round in 0..12 {
            for (i, replica) in network.replicas.iter_mut().enumerate() {
                replica.edit(NodeId(i as u128 + 2), &mut random);
            }
            network.enqueue(matches!(round, 0..=3 | 7..=9));
            while !network.queue.is_empty() {
                let message = network.queue.swap_remove(random.pick(network.queue.len()));
                match random.pick(5) {
                    0 => continue,
                    1 => network.deliver(message),
                    _ => {}
                }
                network.deliver(message);
            }
            for replica in &network.replicas {
                replica.verify();
            }
        }

        let union: Log = network.replicas.iter().flat_map(|r| r.log.clone()).collect();
        for _ in 0..=n + m {
            network.enqueue(false);
            if network.queue.is_empty() {
                break;
            }
            while let Some(message) = network.queue.pop() {
                network.deliver(message);
            }
        }
        network.enqueue(false);
        assert!(network.queue.is_empty(), "retry failed to quiesce");
        for server in &network.servers {
            assert_eq!(server.log, union);
            assert_eq!(server.receipts.len(), union.len());
        }
        for replica in &network.replicas {
            assert_eq!(replica.log, union);
            replica.verify();
        }
    }
}

#[test]
fn shuffled_dependencies() {
    let mut originals = BTreeMap::from(siblings());
    let writes = [
        create(Z, Some(X)),
        create(Z, None),
        link(Z, Some(PAGE)),
        link(PAGE, Some(Z)),
        place(X, Z, "A"),
        place(Y, Z, "A"),
        place(Z, Y, "B"),
        file(Z, Some("first")),
        file(X, Some("other")),
        file(Z, None),
        Op::Delete(DeleteNode { node: Z }),
        text(Z, "hidden"),
        Op::Undelete(UndeleteNode { node: Z }),
        place(Z, PAGE, "D"),
    ];
    for (i, op) in writes.into_iter().enumerate() {
        originals.insert(version(4 + i as i64), op);
    }
    for seed in 1..=32 {
        eprintln!("dependency seed {seed}");
        let mut random = Random(seed);
        let mut queue: Vec<_> = originals.clone().into_iter().collect();
        let mut replica = Replica::default();
        while !queue.is_empty() {
            let (version, op) = queue.swap_remove(random.pick(queue.len()));
            replica.receive(version, op);
            replica.verify();
        }
    }
}

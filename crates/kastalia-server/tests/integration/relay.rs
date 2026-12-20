/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Two independent gRPC-Web servers and ordinary graph owners on temporary disks.
/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;

// Local Imports
use super::*;
use kastalia_protocol::sync::v1::{PushRequest, sync_service_client::SyncServiceClient};
use kastalia_storage::{Log, Store};

/* === Structs === */

struct Site {
    running: Running,
    address: ServerAddress,
    owner: ServerAddress,
    account: String,
    db: PathBuf,
}

/* === Implementations === */

impl Site {
    async fn new(root: &Path, id: NodeId) -> Self {
        let (running, code) = start(root).await;
        let owner = redeem(&running.url, &code, "Owner").await;
        let address = ServerAddress {
            url: running.url.clone(),
            token: owner.token,
        };
        let created = accounts(&address.url, &address.token)
            .create_graph(pb::CreateGraphRequest {
                name: "Bridge".into(),
                id: id.to_string(),
            })
            .await
            .unwrap()
            .into_inner()
            .graph
            .unwrap();
        assert_eq!(created.id, id.to_string());
        let db = Config::local(root).library.join(created.id).join("graph.db");
        Self {
            running,
            owner: address.clone(),
            address,
            account: owner.account.unwrap().id,
            db,
        }
    }

    async fn grant(&self, id: NodeId, role: &str, token: &str) -> Option<pb::SignedIn> {
        let code = accounts(&self.address.url, &self.address.token)
            .create_share_code(pb::CreateShareCodeRequest {
                graph: id.to_string(),
                role: role.into(),
                uses: 1,
                days: 0,
            })
            .await
            .unwrap()
            .into_inner()
            .code
            .unwrap()
            .code;
        accounts(&self.address.url, token)
            .redeem_code(pb::RedeemCodeRequest {
                code,
                device_name: "Relay".into(),
                name: "Sam".into(),
            })
            .await
            .unwrap()
            .into_inner()
            .signed_in
    }
}

struct Bridge {
    db: PathBuf,
    id: NodeId,
    host: Host,
    thread: std::thread::JoinHandle<Graph<'static>>,
    links: Vec<(i64, Replica)>,
}

impl Bridge {
    async fn open(root: &Path, id: NodeId) -> Self {
        let db = root.join("graph.db");
        let path = db.clone();
        let (host, thread) = tokio::task::spawn_blocking(move || {
            let mut graph = Graph::create(path).unwrap();
            graph.workspace_mut().unwrap().store_mut().adopt_graph_id(id).unwrap();
            Host::spawn(graph).unwrap()
        })
        .await
        .unwrap();
        Self { db, id, host, thread, links: vec![] }
    }

    async fn connect(&mut self, sites: &[&Site]) -> Vec<i64> {
        self.links.clear();
        let entries: Vec<_> = sites.iter().map(|s| (s.address.url.clone(), s.account.clone())).collect();
        let ids = on(&self.host, move |g| {
            let entries: Vec<_> = entries.iter().map(|(url, account)| (url.as_str(), account.as_str())).collect();
            g.workspace_mut().unwrap().store_mut().reconcile_links(&entries).unwrap()
        })
        .await;
        for (&link, site) in ids.iter().zip(sites) {
            let options = ReplicaOptions {
                check_interval: Some(Duration::from_secs(1)),
                graph: self.id,
                link,
                server: site.address.clone(),
                database: self.db.clone(),
                sources: sites.iter().filter(|s| s.address.url != site.address.url).map(|s| s.address.clone()).collect(),
            };
            self.links.push((link, Replica::start(self.host.clone(), options, "test")));
        }
        ids
    }

    async fn page(&self, name: &'static str) -> NodeId {
        on(&self.host, move |graph| graph.create_page(name, &["one block".into()]).unwrap()).await
    }

    async fn close(self) {
        drop((self.links, self.host));
        tokio::task::spawn_blocking(move || self.thread.join().unwrap().close().unwrap()).await.unwrap();
    }
}

/* === Private Functions === */

fn count(db: &Path) -> i64 {
    Store::open_read_only(db).unwrap().last_change().unwrap()
}

/// Wait for all receipt streams (including echoes), wake each sender again, then
/// compare the persisted projection, ledger and exact set of original operations.
async fn settled(sites: &[&Site], devices: &[&Bridge], expected: i64) {
    eventually("all receipt streams to drain", || async {
        sites.iter().all(|s| Log::open(&s.db).unwrap().head().unwrap() == expected)
            && devices.iter().all(|b| {
                let store = Store::open_read_only(&b.db).unwrap();
                store.last_change().unwrap() == expected && b.links.iter().all(|(link, _)| store.cursor(*link).unwrap() == expected)
            })
    })
    .await;
    // Explicitly retry a complete acknowledged page as if its reply had been lost.
    // The authenticated uploader may differ from the original writer.
    for site in sites {
        let (transport, origin) = server_transport(&site.owner).unwrap();
        let mut client = SyncServiceClient::with_origin(transport, origin);
        let log = Log::open(&site.db).unwrap();
        let page = log.sequenced_after(0, 1000).unwrap();
        let mut ops: Vec<_> = page.iter().map(kastalia_engine::sync::convert::envelope_to_pb).collect();
        for op in &mut ops {
            op.actor = "local".into();
            op.seq = 0;
        }
        let acks = client.push(PushRequest { graph: devices[0].id.to_string(), ops }).await.unwrap().into_inner().acks;
        assert_eq!(acks.len(), page.len());
        for (ack, e) in acks.iter().zip(&page) {
            assert_eq!((ack.device.as_str(), ack.counter, Some(ack.seq)), (e.device.to_string().as_str(), e.counter, e.server_seq));
        }
        assert_eq!(log.head().unwrap(), expected);
    }
    for device in devices {
        device.host.changed();
    }
    let reference = Store::open_read_only(&sites[0].db).unwrap();
    let originals = |store: &Store| {
        let mut rows = store.changes_since(0).unwrap();
        rows.sort_by_key(|e| (e.device, e.counter));
        rows.into_iter().map(|e| (e.device, e.counter, e.hlc, e.batch, e.at, e.op)).collect::<Vec<_>>()
    };
    for path in sites.iter().map(|s| &s.db).chain(devices.iter().map(|b| &b.db)) {
        let store = Store::open_read_only(path).unwrap();
        assert_eq!(store.graph_id(), reference.graph_id());
        assert_eq!(store.graph(), reference.graph());
        assert_eq!(store.merge().ledger(), reference.merge().ledger());
        assert_eq!(store.last_change().unwrap(), expected);
        assert_eq!(originals(&store), originals(&reference));
        if store.is_hosting() {
            assert_eq!(store.head(), expected)
        }
    }
    for device in devices {
        for (link, _) in &device.links {
            assert_eq!(Log::open(&device.db).unwrap().pending(*link).unwrap(), 0);
        }
    }
}

/* === Tests === */

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bridge_and_loop() {
    let root = tempfile::tempdir().unwrap();
    let path = |name: &str| root.path().join(name);
    let id = NodeId::generate();
    let a = Site::new(&path("a"), id).await;
    let b = Site::new(&path("b"), id).await;
    let mut left = Bridge::open(&path("left"), id).await;
    let mut right = Bridge::open(&path("right"), id).await;
    left.connect(&[&a]).await;
    right.connect(&[&b]).await;
    let page = left.page("Left").await;
    right.page("Right").await;
    on(&left.host, move |g| {
        g.attach(page, "test.txt", b"through the bridge").unwrap();
    })
    .await;
    let total = count(&left.db) + count(&right.db);
    let mut first = Bridge::open(&path("first"), id).await;
    first.connect(&[&a]).await;
    settled(&[&a], &[&left, &first], count(&left.db)).await;
    // Evict the bridge's bytes after it has acknowledged the source.
    let hash = on(&first.host, |g| {
        let files = g.workspace_mut().unwrap().blobs();
        let hash = files.list().unwrap().pop().unwrap();
        std::fs::remove_file(files.local_path(&hash).unwrap()).unwrap();
        hash
    })
    .await;
    let links = first.connect(&[&a, &b]).await;
    settled(&[&a, &b], &[&left, &first, &right], total).await;
    assert_eq!(on(&right.host, move |g| g.workspace_mut().unwrap().blobs().get(&hash).unwrap()).await, b"through the bridge");

    // Remove one link, edit, then restart with the registry order reversed.
    assert_eq!(first.connect(&[&b]).await, [links[1]]);
    first.page("Disconnected").await;
    let next = count(&first.db);
    settled(&[&b], &[&first, &right], next).await;
    assert_eq!(count(&a.db), total);
    first.close().await;
    let mut first = Bridge::open(&path("first"), id).await;
    assert_eq!(first.connect(&[&b, &a]).await, [links[1], links[0]]);
    settled(&[&a, &b], &[&left, &first, &right], next).await;

    let mut second = Bridge::open(&path("second"), id).await;
    second.connect(&[&a, &b]).await;
    settled(&[&a, &b], &[&left, &first, &second, &right], next).await;
    left.page("Loop").await;
    let last = count(&left.db);
    settled(&[&a, &b], &[&left, &first, &second, &right], last).await;
    second.close().await;
    first.close().await;
    left.close().await;
    right.close().await;
    a.running.stop().await;
    b.running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_restart() {
    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let path = root.path().join("a");
    let mut a = Site::new(&path, id).await;
    let b = Site::new(&root.path().join("b"), id).await;
    let mut bridge = Bridge::open(&root.path().join("bridge"), id).await;
    bridge.connect(&[&a, &b]).await;
    bridge.page("Before").await;
    settled(&[&a, &b], &[&bridge], count(&bridge.db)).await;
    a.running.stop().await;
    bridge.page("During").await;
    let total = count(&bridge.db);
    eventually("the healthy server to progress", || async { count(&b.db) == total }).await;
    assert!(count(&a.db) < total);
    let listener = TcpListener::bind(a.address.url.strip_prefix("http://").unwrap()).await.unwrap();
    a.running = listen(Config::local(path), listener).await.0;
    settled(&[&a, &b], &[&bridge], total).await;
    bridge.close().await;
    a.running.stop().await;
    b.running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restored_host_and_replaced_file() {
    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let path = root.path().join("a");
    let mut a = Site::new(&path, id).await;
    let b = Site::new(&root.path().join("b"), id).await;
    let mut bridge = Bridge::open(&root.path().join("bridge"), id).await;
    let links = bridge.connect(&[&a, &b]).await;
    bridge.page("Original").await;
    settled(&[&a, &b], &[&bridge], count(&bridge.db)).await;
    let backup = root.path().join("before.db");
    rusqlite::Connection::open(&a.db).unwrap().execute("VACUUM INTO ?1", [backup.to_str().unwrap()]).unwrap();
    let original = Log::open(&a.db).unwrap().generation().unwrap();
    bridge.page("Absent from backup").await;
    settled(&[&a, &b], &[&bridge], count(&bridge.db)).await;

    // Restore an older receipt log under the same generation. The other link
    // stays connected while this one is down, without restarting the bridge.
    a.running.stop().await;
    std::fs::copy(backup, &a.db).unwrap();
    rusqlite::Connection::open(&a.db).unwrap().execute("DELETE FROM meta WHERE key='device_file'", []).unwrap();
    bridge.page("While restoring").await;
    let total = count(&bridge.db);
    eventually("the second link to keep syncing", || async {
        Store::open_read_only(&bridge.db).unwrap().cursor(links[1]).unwrap() == total
    })
    .await;
    assert!(count(&a.db) < total);
    let addr = a.address.url.strip_prefix("http://").unwrap().to_owned();
    a.running = listen(Config::local(&path), TcpListener::bind(&addr).await.unwrap()).await.0;
    settled(&[&a, &b], &[&bridge], total).await;
    assert_eq!(Log::open(&a.db).unwrap().generation().unwrap(), original);

    // The same log now has a different file identity. Exercise both a running
    // replica and a disconnected row reused after adding the account again.
    let mut prior = original;
    for reconnect in [false, true] {
        if reconnect {
            assert_eq!(bridge.connect(&[&b]).await, [links[1]]);
        }
        a.running.stop().await;
        rusqlite::Connection::open(&a.db).unwrap().execute("UPDATE meta SET value='moved' WHERE key='device_file'", []).unwrap();
        a.running = listen(Config::local(&path), TcpListener::bind(&addr).await.unwrap()).await.0;
        if reconnect {
            assert_eq!(bridge.connect(&[&a, &b]).await, links);
        }
        eventually("the new generation to be bound", || async {
            Store::open_read_only(&bridge.db).unwrap().generation(links[0]).unwrap() != prior
        })
        .await;
        prior = Log::open(&a.db).unwrap().generation().unwrap();
        assert_eq!(Store::open_read_only(&bridge.db).unwrap().generation(links[0]).unwrap(), prior);
        settled(&[&a, &b], &[&bridge], total).await;
    }
    bridge.close().await;
    a.running.stop().await;
    b.running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn viewer_and_refusal() {
    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let mut a = Site::new(&root.path().join("a"), id).await;
    let b = Site::new(&root.path().join("b"), id).await;
    let mut writer = Bridge::open(&root.path().join("writer"), id).await;
    writer.connect(&[&a]).await;
    let viewer = a.grant(id, "viewer", "").await.unwrap();
    let owner = a.address.token.clone();
    a.account = viewer.account.unwrap().id;
    a.address.token = viewer.token;
    let mut bridge = Bridge::open(&root.path().join("bridge"), id).await;
    bridge.connect(&[&a, &b]).await;
    writer.page("From A").await;
    let total = count(&writer.db);
    settled(&[&a, &b], &[&bridge, &writer], total).await;
    let source = Store::open_read_only(&a.db).unwrap().changes_since(0).unwrap();
    let relayed = Store::open_read_only(&b.db).unwrap().changes_since(0).unwrap();
    assert!(source[0].actor.starts_with("peer:"));
    assert_eq!(source[0].actor, relayed[0].actor);
    bridge.page("To B").await;
    let next = count(&bridge.db);
    eventually("the writable server to accept changes", || async { count(&b.db) == next }).await;
    assert_eq!(count(&a.db), total);
    assert!(matches!(*bridge.links[0].1.status().borrow(), Status::Online { role: Role::Viewer, .. }));
    accounts(&a.address.url, &owner)
        .remove_member(pb::RemoveMemberRequest {
            graph: id.to_string(),
            account: a.account.clone(),
        })
        .await
        .unwrap();
    let mut state = bridge.links[0].1.status();
    state.wait_for(|s| matches!(s,Status::Refused{reason} if !reason.is_empty())).await.unwrap();
    bridge.page("Still writable").await;
    let last = count(&bridge.db);
    eventually("the second server during refusal", || async { count(&b.db) == last }).await;
    let token = std::mem::replace(&mut a.address.token, owner);
    a.grant(id, "editor", &token).await;
    a.address.token = token;
    settled(&[&a, &b], &[&bridge, &writer], last).await;
    bridge.close().await;
    writer.close().await;
    a.running.stop().await;
    b.running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_files_leave_the_same_link_writable_in_both_directions() {
    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let path = root.path().join("server");
    let mut site = Site::new(&path, id).await;
    let mut writer = Bridge::open(&root.path().join("writer"), id).await;
    writer.connect(&[&site]).await;
    let page = writer.page("Original").await;
    on(&writer.host, move |g| g.attach(page, "in.wav", b"inbound").unwrap()).await;
    settled(&[&site], &[&writer], count(&writer.db)).await;
    writer.links.clear();
    site.running.stop().await;

    // Stall the real server's blob requests while allowing control and log traffic.
    let listener = TcpListener::bind(site.address.url.strip_prefix("http://").unwrap()).await.unwrap();
    let server = tokio::task::spawn_blocking(move || Server::open(Config::local(path)).unwrap()).await.unwrap();
    let (release, gate) = tokio::sync::watch::channel(false);
    let (arrivals, mut waiting) = tokio::sync::mpsc::unbounded_channel();
    let router = server.router().layer(axum::middleware::from_fn(move |request: axum::extract::Request, next: axum::middleware::Next| {
        let mut gate = gate.clone();
        let arrivals = arrivals.clone();
        async move {
            if request.uri().path().ends_with("/GetBlob") && !*gate.borrow() {
                arrivals.send(()).unwrap();
                gate.wait_for(|open| *open).await.unwrap();
            }
            next.run(request).await
        }
    }));
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async move {
                let _ = stopped.await;
            })
            .await
            .unwrap();
        tokio::task::spawn_blocking(move || server.close(Duration::from_secs(10))).await.unwrap();
    });
    site.running = Running {
        url: site.address.url.clone(),
        stop: Some(stop),
        task: Some(task),
    };
    writer.connect(&[&site]).await;
    let mut bridge = Bridge::open(&root.path().join("bridge"), id).await;
    let page = bridge.page("Outgoing").await;
    on(&bridge.host, move |g| g.attach(page, "out.wav", b"outbound").unwrap()).await;
    let before = count(&bridge.db) + count(&writer.db);
    bridge.connect(&[&site]).await;
    // One download and one existence check before upload.
    for _ in 0..2 {
        tokio::time::timeout(Duration::from_secs(12), waiting.recv()).await.unwrap().unwrap();
    }
    let inbound = writer.page("While downloading").await;
    let outbound = bridge.page("While uploading").await;
    eventually("edits to pass the two stalled requests", || async {
        Store::open_read_only(&bridge.db).unwrap().graph().node(inbound).is_some()
            && Store::open_read_only(&writer.db).unwrap().graph().node(outbound).is_some()
    })
    .await;
    let total = count(&site.db) + 1;
    assert!(total > before);
    release.send_replace(true);
    settled(&[&site], &[&bridge, &writer], total).await;
    bridge.close().await;
    writer.close().await;
    site.running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn publish_after_local_purge() {
    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let site = Site::new(&root.path().join("server"), id).await;
    let path = root.path().join("publisher");
    let publisher = Bridge::open(&path, id).await;
    let page = publisher.page("Local").await;
    let file = on(&publisher.host, move |g| {
        let file = g.attach(page, "gone.txt", b"gone").unwrap();
        g.detach(page, file.id).unwrap();
        let blobs = g.workspace_mut().unwrap().blobs();
        let first = blobs.put(b"initial picture").unwrap();
        let second = blobs.put(b"updated picture").unwrap();
        let block = g.insert_block(page, Position::Last, &format!("blob:{first}")).unwrap();
        g.set_content(block, &format!("blob:{second}")).unwrap();
        g.set_content(block, "no picture").unwrap();
        file
    })
    .await;
    publisher.close().await;
    let mut publisher = Bridge::open(&path, id).await;
    on(&publisher.host, |g| {
        let ws = g.workspace_mut().unwrap();
        assert_eq!(ws.collect_blobs().unwrap(), 3);
        assert_eq!(ws.blobs().purge(Duration::ZERO).unwrap(), 3);
        assert!(ws.blobs().list().unwrap().is_empty());
    })
    .await;
    let total = count(&publisher.db);
    let mut live = Bridge::open(&root.path().join("live"), id).await;
    live.connect(&[&site]).await;
    let synced = |bridge: &Bridge| matches!(*bridge.links[0].1.status().borrow(), Status::Online { pending: 0, refusal: None, .. });
    eventually("the receiver to subscribe", || async { synced(&live) }).await;
    publisher.connect(&[&site]).await;
    settled(&[&site], &[&publisher, &live], total).await;
    eventually("the historical references to settle", || async { synced(&publisher) && synced(&live) }).await;
    let joined = join_server(&site.address, id, &root.path().join("joined")).await.unwrap();
    let reader = Store::open_read_only(&joined.database).unwrap();
    let server = Store::open_read_only(&site.db).unwrap();
    assert_eq!(reader.cursor(joined.link).unwrap(), total);
    assert_eq!(reader.graph(), server.graph());
    assert_eq!(reader.merge().ledger(), server.merge().ledger());
    assert!(reader.graph().node(page).unwrap().file(file.id).is_none());
    assert!(reader.changes_since(0).unwrap().iter().any(|e| {
        matches!(&e.op.op,Some(kastalia_protocol::model::v1::op::Op::File(put)) if put.id==file.id.to_string() && put.file.is_none())
    }));
    drop((reader, server));
    live.close().await;
    publisher.close().await;
    site.running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_an_admitted_detach_can_supersede_a_missing_put() {
    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let site = Site::new(&root.path().join("server"), id).await;
    let source = Bridge::open(&root.path().join("source"), id).await;
    let page = source.page("Files").await;
    on(&source.host, move |g| {
        let file = g.attach(page, "missing", b"not uploaded").unwrap();
        g.detach(page, file.id).unwrap();
    })
    .await;
    let rows = Store::open_read_only(&source.db).unwrap().unsent(1, 100).unwrap();
    let mut ops: Vec<_> = rows.iter().map(kastalia_engine::sync::convert::envelope_to_pb).collect();
    let detach = ops.pop().unwrap();
    let put = ops.pop().unwrap();
    let (transport, origin) = server_transport(&site.address).unwrap();
    let mut client = SyncServiceClient::with_origin(transport, origin);
    let request = |ops| PushRequest { graph: id.to_string(), ops };
    client.push(request(ops)).await.unwrap();
    let head = count(&site.db);
    let mut future = detach.clone();
    future.hlc = i64::MAX;
    let mut invalid = detach.clone();
    let Some(kastalia_protocol::model::v1::op::Op::File(write)) = &mut invalid.op.as_mut().unwrap().op else { panic!("expected detach") };
    write.node = "invalid".into();
    for batch in [vec![put.clone()], vec![put.clone(), future], vec![put.clone(), invalid]] {
        let error = client.push(request(batch)).await.unwrap_err();
        assert_eq!(error.code(), tonic::Code::FailedPrecondition);
        assert!(error.message().contains("Missing file"));
        assert_eq!(count(&site.db), head);
    }
    let acks = client.push(request(vec![put, detach])).await.unwrap().into_inner().acks;
    assert_eq!(acks.len(), 2);
    assert_eq!(count(&site.db), head + 2);
    assert!(Store::open_read_only(&site.db).unwrap().graph().node(page).unwrap().files.is_empty());
    source.close().await;
    site.running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn missing_attachment() {
    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let a = Site::new(&root.path().join("a"), id).await;
    let b = Site::new(&root.path().join("b"), id).await;
    let mut bridge = Bridge::open(&root.path().join("bridge"), id).await;
    let page = bridge.page("Attachment").await;
    on(&bridge.host, move |g| {
        g.attach(page, "missing.txt", b"later").unwrap();
        let files = g.workspace_mut().unwrap().blobs();
        let hash = files.list().unwrap().pop().unwrap();
        std::fs::remove_file(files.local_path(&hash).unwrap()).unwrap();
    })
    .await;
    bridge.page("Independent").await;
    let total = count(&bridge.db);
    bridge.connect(&[&a, &b]).await;
    for (_, replica) in &bridge.links {
        replica
            .status()
            .wait_for(|s| matches!(s,Status::Online{pending:1,refusal:Some(reason),..} if reason.contains("Missing file")))
            .await
            .unwrap();
    }
    assert_eq!(count(&a.db), total - 1);
    assert_eq!(count(&b.db), total - 1);
    on(&bridge.host, |g| g.workspace_mut().unwrap().blobs().put(b"later").unwrap()).await;
    settled(&[&a, &b], &[&bridge], total).await;
    bridge.close().await;
    a.running.stop().await;
    b.running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn expired_sign_in() {
    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let mut a = Site::new(&root.path().join("a"), id).await;
    let b = Site::new(&root.path().join("b"), id).await;
    let mut bridge = Bridge::open(&root.path().join("bridge"), id).await;
    a.address.token = "expired".into();
    let links = bridge.connect(&[&a, &b]).await;
    bridge.links[0].1.status().wait_for(|s| matches!(s, Status::SignIn)).await.unwrap();
    bridge.page("Signed out on A").await;
    let total = count(&bridge.db);
    eventually("the valid session to sync", || async { count(&b.db) == total }).await;
    assert_eq!(count(&a.db), 0);
    a.address = a.owner.clone();
    assert_eq!(bridge.connect(&[&a, &b]).await, links);
    settled(&[&a, &b], &[&bridge], total).await;
    bridge.close().await;
    a.running.stop().await;
    b.running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_account_and_conflicting_original_are_isolated() {
    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let mut a = Site::new(&root.path().join("a"), id).await;
    let b = Site::new(&root.path().join("b"), id).await;
    let mut bridge = Bridge::open(&root.path().join("bridge"), id).await;
    bridge.page("Local").await;
    // Seed A over the ordinary push API with an identity reused at another clock.
    let first = Store::open_read_only(&bridge.db).unwrap().changes_since(0).unwrap().remove(0);
    let mut conflict = kastalia_engine::sync::convert::envelope_to_pb(&first.into());
    conflict.hlc -= 1;
    let (transport, origin) = server_transport(&a.owner).unwrap();
    SyncServiceClient::with_origin(transport, origin)
        .push(PushRequest {
            graph: id.to_string(),
            ops: vec![conflict],
        })
        .await
        .unwrap();
    let account = std::mem::replace(&mut a.account, "different".into());
    bridge.connect(&[&a, &b]).await;
    eventually("refusal of a mismatched account", || async {
        matches!(&*bridge.links[0].1.status().borrow(),Status::Refused{reason} if reason.contains("account"))
    })
    .await;
    a.account = account;
    bridge.connect(&[&a, &b]).await;
    eventually("refusal of a conflicting operation", || async {
        matches!(&*bridge.links[0].1.status().borrow(),Status::Refused{reason} if reason.contains("identity conflict"))
    })
    .await;
    bridge.page("Healthy").await;
    let total = count(&bridge.db);
    eventually("the other link to stay writable", || async {
        Store::open_read_only(&bridge.db).unwrap().cursor(bridge.links[1].0).unwrap() == total
    })
    .await;
    assert_eq!(count(&a.db), 1);
    assert_eq!(Store::open_read_only(&b.db).unwrap().merge().ledger(), Store::open_read_only(&bridge.db).unwrap().merge().ledger());
    bridge.close().await;
    a.running.stop().await;
    b.running.stop().await;
}

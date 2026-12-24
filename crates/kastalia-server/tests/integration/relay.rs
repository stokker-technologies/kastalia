/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Two independent gRPC-Web servers and ordinary graph owners on temporary disks. The servers
// relay sealed operations they cannot open, so every graph comparison is between devices.
/* === Imports === */

// Standard Library Imports
use std::path::PathBuf;

// Local Imports
use super::*;
use kastalia_engine::sync::Sealer;
use kastalia_engine::sync::parts::PART;
use kastalia_protocol::sync::v1::{self as sync_pb, PushRequest, sync_service_client::SyncServiceClient};
use kastalia_storage::relay::Relay;
use kastalia_storage::{Log, Store};

/* === Structs === */

struct Site {
    running: Running,

    /// Who owns the graph, and whom the devices under test sign in as.
    owner: User,
    user: User,

    /// The server's sealed log of the graph.
    db: PathBuf,
    id: NodeId,
}

/* === Implementations === */

impl Site {
    async fn new(root: &Path, id: NodeId) -> Self {
        let (running, code) = start(root).await;
        let (owner, _) = sign_up(&running.url, &code, "Owner").await;
        owner.publish(id, "Bridge").await;
        let db = Config::local(root).library.join(id.to_string()).join("relay.db");
        Self {
            running,
            user: owner.clone(),
            owner,
            db,
            id,
        }
    }

    fn url(&self) -> &str {
        &self.owner.server.url
    }

    /// A sealer with the keys this server's graph has, signing as the owner's device.
    async fn sealer(&self) -> Sealer {
        let shared = sharing::read(&self.owner.server, &self.owner.identity, &self.id.to_string(), None, &[]).await.unwrap();
        Sealer::new(self.id, shared.keys.clone(), shared.list.epoch(), &self.owner.identity.device_key).unwrap()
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
        let entries: Vec<_> = sites.iter().map(|s| (s.url().to_owned(), s.user.account.id.clone())).collect();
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
                server: site.user.server.clone(),
                database: self.db.clone(),
                sources: sites.iter().filter(|s| s.url() != site.url()).map(|s| s.user.server.clone()).collect(),
                identity: Some(Arc::clone(&site.user.identity)),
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

/// How many sealed operations a server holds for the graph.
fn head(db: &Path, id: NodeId) -> i64 {
    Relay::open(db, &id.to_string()).unwrap().head().unwrap()
}

fn generation(site: &Site) -> String {
    Relay::open(&site.db, &site.id.to_string()).unwrap().generation().unwrap()
}

/// How many operations a device holds, and up to which one each of its links has read.
fn progress(device: &Bridge) -> (i64, Vec<i64>) {
    let store = Store::open_read_only(&device.db).unwrap();
    (store.last_change().unwrap(), device.links.iter().map(|(link, _)| store.cursor(*link).unwrap()).collect())
}

/// Puts the older log `backup` back under the generation the stopped server's log at `db` has.
/// A stream can hold the log a moment longer than the server runs, and the last connection to close
/// writes its write-ahead log into the file, so this waits until that is gone.
async fn put_back(backup: &Path, db: &Path) {
    let wal = db.with_extension("db-wal");
    eventually("the stopped server to close its log", || async { !wal.exists() }).await;
    std::fs::copy(backup, db).unwrap();
    rusqlite::Connection::open(db).unwrap().execute("DELETE FROM meta WHERE key='file'", []).unwrap();
}

/// Wait for all receipt streams (including echoes), wake each sender again, then
/// compare the persisted projection, ledger and exact set of original operations.
async fn settled(sites: &[&Site], devices: &[&Bridge], expected: i64) {
    let start = Instant::now();
    loop {
        let logs: Vec<_> = sites.iter().map(|s| head(&s.db, s.id)).collect();
        let copies: Vec<_> = devices.iter().map(|b| progress(b)).collect();
        let drained = |(changes, cursors): &(i64, Vec<i64>)| *changes == expected && cursors.iter().all(|cursor| *cursor == expected);
        if logs.iter().all(|head| *head == expected) && copies.iter().all(drained) {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "timed out waiting for {expected} operations everywhere: the servers hold {logs:?}, the devices {copies:?}, whose links say {:?}",
            devices.iter().flat_map(|b| b.links.iter().map(|(_, replica)| replica.status().borrow().describe())).collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    // Explicitly retry a complete acknowledged page as if its reply had been lost.
    // The authenticated uploader may differ from the original writer.
    for site in sites {
        let (transport, origin) = server_transport(&site.owner.server).unwrap();
        let mut client = SyncServiceClient::with_origin(transport, origin);
        let page = Relay::open(&site.db, &site.id.to_string()).unwrap().after(0, 1000).unwrap();
        let ops: Vec<_> = page
            .iter()
            .map(|e| sync_pb::Envelope {
                device: e.device.clone(),
                counter: e.counter,
                hlc: e.hlc,
                epoch: e.epoch,
                sealed: e.sealed.clone(),
                signature: e.signature.clone(),
                signer: e.signer.clone(),
                ..sync_pb::Envelope::default()
            })
            .collect();
        let acks = client.push(PushRequest { graph: devices[0].id.to_string(), ops }).await.unwrap().into_inner().acks;
        assert_eq!(acks.len(), page.len());
        for (ack, e) in acks.iter().zip(&page) {
            assert_eq!((ack.device.as_str(), ack.counter, ack.seq), (e.device.as_str(), e.counter, e.seq));
        }
        assert_eq!(head(&site.db, site.id), expected);
    }
    for device in devices {
        device.host.changed();
    }
    let reference = Store::open_read_only(&devices[0].db).unwrap();
    let originals = |store: &Store| {
        let mut rows = store.changes_since(0).unwrap();
        rows.sort_by_key(|e| (e.device, e.counter));
        rows.into_iter().map(|e| (e.device, e.counter, e.hlc, e.batch, e.at, e.op)).collect::<Vec<_>>()
    };
    for device in devices {
        let store = Store::open_read_only(&device.db).unwrap();
        assert_eq!(store.graph_id(), reference.graph_id());
        assert_eq!(store.graph(), reference.graph());
        assert_eq!(store.merge().ledger(), reference.merge().ledger());
        assert_eq!(store.last_change().unwrap(), expected);
        assert_eq!(originals(&store), originals(&reference));
        assert!(!store.graph_keys().unwrap().is_empty() || device.links.is_empty(), "a syncing device holds the graph's key");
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
    assert_eq!(head(&a.db, a.id), total);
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
    let address = a.url().strip_prefix("http://").unwrap().to_owned();
    a.running.stop().await;
    bridge.page("During").await;
    let total = count(&bridge.db);
    eventually("the healthy server to progress", || async { head(&b.db, b.id) == total }).await;
    assert!(head(&a.db, a.id) < total);
    let listener = TcpListener::bind(&address).await.unwrap();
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
    let original = generation(&a);
    bridge.page("Absent from backup").await;
    settled(&[&a, &b], &[&bridge], count(&bridge.db)).await;

    // Restore an older receipt log under the same generation. The other link
    // stays connected while this one is down, without restarting the bridge.
    let addr = a.url().strip_prefix("http://").unwrap().to_owned();
    a.running.stop().await;
    put_back(&backup, &a.db).await;
    bridge.page("While restoring").await;
    let total = count(&bridge.db);
    eventually("the second link to keep syncing", || async {
        Store::open_read_only(&bridge.db).unwrap().cursor(links[1]).unwrap() == total
    })
    .await;
    assert!(head(&a.db, a.id) < total);
    a.running = listen(Config::local(&path), TcpListener::bind(&addr).await.unwrap()).await.0;
    settled(&[&a, &b], &[&bridge], total).await;
    assert_eq!(generation(&a), original);

    // The same log now has a different file identity. Exercise both a running
    // replica and a disconnected row reused after adding the account again.
    let mut prior = original;
    for reconnect in [false, true] {
        if reconnect {
            assert_eq!(bridge.connect(&[&b]).await, [links[1]]);
        }
        a.running.stop().await;
        rusqlite::Connection::open(&a.db).unwrap().execute("UPDATE meta SET value='moved' WHERE key='file'", []).unwrap();
        a.running = listen(Config::local(&path), TcpListener::bind(&addr).await.unwrap()).await.0;
        if reconnect {
            assert_eq!(bridge.connect(&[&a, &b]).await, links);
        }
        eventually("the new generation to be bound", || async {
            Store::open_read_only(&bridge.db).unwrap().generation(links[0]).unwrap() != prior
        })
        .await;
        prior = generation(&a);
        assert_eq!(Store::open_read_only(&bridge.db).unwrap().generation(links[0]).unwrap(), prior);
        settled(&[&a, &b], &[&bridge], total).await;
    }
    bridge.close().await;
    a.running.stop().await;
    b.running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restored_host_that_others_wrote_to_first() {
    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let path = root.path().join("server");
    let mut site = Site::new(&path, id).await;
    let mut bridge = Bridge::open(&root.path().join("bridge"), id).await;
    bridge.connect(&[&site]).await;
    bridge.page("Original").await;
    settled(&[&site], &[&bridge], count(&bridge.db)).await;
    let backup = root.path().join("before.db");
    rusqlite::Connection::open(&site.db).unwrap().execute("VACUUM INTO ?1", [backup.to_str().unwrap()]).unwrap();
    let original = generation(&site);
    bridge.page("Absent from backup").await;
    let seen = count(&bridge.db);
    settled(&[&site], &[&bridge], seen).await;

    // The older log comes back under the same generation, and another device fills it up to the
    // head this one saw, so the head alone does not tell that the log went back.
    bridge.links.clear();
    let addr = site.url().strip_prefix("http://").unwrap().to_owned();
    site.running.stop().await;
    put_back(&backup, &site.db).await;
    site.running = listen(Config::local(&path), TcpListener::bind(&addr).await.unwrap()).await.0;
    let mut other = Bridge::open(&root.path().join("other"), id).await;
    other.connect(&[&site]).await;
    other.page("From another device").await;
    settled(&[&site], &[&other], seen).await;

    bridge.connect(&[&site]).await;
    settled(&[&site], &[&bridge, &other], seen + 2).await;
    assert_eq!(generation(&site), original);
    bridge.close().await;
    other.close().await;
    site.running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn viewer_and_refusal() {
    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let mut a = Site::new(&root.path().join("a"), id).await;
    let b = Site::new(&root.path().join("b"), id).await;
    let mut writer = Bridge::open(&root.path().join("writer"), id).await;
    writer.connect(&[&a]).await;
    a.user = sign_up_from(a.url(), &a.owner.share(id, Role::Viewer, Some(1)).await, "Sam").await.unwrap();
    let mut bridge = Bridge::open(&root.path().join("bridge"), id).await;
    bridge.connect(&[&a, &b]).await;
    writer.page("From A").await;
    let total = count(&writer.db);
    settled(&[&a, &b], &[&bridge, &writer], total).await;
    let (source, relayed) = (Relay::open(&a.db, &id.to_string()).unwrap(), Relay::open(&b.db, &id.to_string()).unwrap());
    let (first, copy) = (source.after(0, 1).unwrap().remove(0), relayed.after(0, 1).unwrap().remove(0));
    assert_eq!(
        (&first.device, first.counter, first.hlc),
        (&copy.device, copy.counter, copy.hlc),
        "the bridge relays the writer's operation"
    );
    assert_ne!(first.sealed, copy.sealed, "sealed again by the bridge, for now");
    drop((source, relayed));
    bridge.page("To B").await;
    let next = count(&bridge.db);
    eventually("the writable server to accept changes", || async { head(&b.db, b.id) == next }).await;
    assert_eq!(head(&a.db, a.id), total);
    assert!(matches!(*bridge.links[0].1.status().borrow(), Status::Online { role: Role::Viewer, .. }));
    let sam = a.user.account.id.clone();
    a.owner.change(id, Change { remove: vec![sam], ..Change::default() }).await.unwrap();
    let mut state = bridge.links[0].1.status();
    state.wait_for(|s| matches!(s,Status::Refused{reason} if !reason.is_empty())).await.unwrap();
    bridge.page("Still writable").await;
    let last = count(&bridge.db);
    eventually("the second server during refusal", || async { head(&b.db, b.id) == last }).await;
    let link = a.owner.share(id, Role::Editor, Some(1)).await;
    let invitation = Invitation::read(&a.user.server, link).await.unwrap();
    invitation.accept(&a.user.server, &a.user.identity, "Sam").await.unwrap();
    settled(&[&a, &b], &[&bridge, &writer], last).await;
    bridge.close().await;
    writer.close().await;
    a.running.stop().await;
    b.running.stop().await;
}

/// Starts the stopped server at `path` again on `url`, with `wrap` around its routes.
async fn wrapped(path: PathBuf, url: String, wrap: impl FnOnce(axum::Router) -> axum::Router) -> Running {
    let listener = TcpListener::bind(url.strip_prefix("http://").unwrap()).await.unwrap();
    let server = tokio::task::spawn_blocking(move || Server::open(Config::local(path)).unwrap()).await.unwrap();
    let router = wrap(server.router());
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
    Running { url, stop: Some(stop), task: Some(task) }
}

/// A file of `parts` full parts and a bit.
fn large(parts: usize) -> Vec<u8> {
    (0..parts * PART + 5).map(|at| (at % 249) as u8).collect()
}

async fn holds(device: &Bridge, bytes: Vec<u8>) -> bool {
    on(&device.host, move |g| {
        let blobs = g.workspace_mut().unwrap().blobs();
        blobs.list().unwrap().iter().any(|hash| blobs.get(hash).is_ok_and(|found| found == bytes))
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_large_file_goes_on_where_it_stopped() {
    use axum::response::IntoResponse;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let path = root.path().join("server");
    let mut site = Site::new(&path, id).await;
    let url = site.url().to_owned();
    site.running.stop().await;
    let sent = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&sent);
    // The Third Part Is Lost on the Way.
    site.running = wrapped(path, url, |router| {
        router.layer(axum::middleware::from_fn(move |request: axum::extract::Request, next: axum::middleware::Next| {
            let part = request.uri().path().ends_with("/PutBlobPart").then(|| counted.fetch_add(1, Ordering::SeqCst));
            async move {
                match part {
                    Some(2) => http::StatusCode::SERVICE_UNAVAILABLE.into_response(),
                    _ => next.run(request).await,
                }
            }
        }))
    })
    .await;
    let mut left = Bridge::open(&root.path().join("left"), id).await;
    let page = left.page("Film").await;
    let bytes = large(3);
    let film = bytes.clone();
    on(&left.host, move |g| g.attach(page, "film.mp4", &film).unwrap()).await;
    left.connect(&[&site]).await;
    let mut right = Bridge::open(&root.path().join("right"), id).await;
    right.connect(&[&site]).await;
    settled(&[&site], &[&left, &right], count(&left.db)).await;
    assert!(holds(&right, bytes).await);
    assert_eq!(sent.load(Ordering::SeqCst), 5, "four parts, one of them twice");
    left.close().await;
    right.close().await;
    site.running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_knows_no_parts_still_gets_files() {
    use axum::response::IntoResponse;

    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let path = root.path().join("server");
    let mut site = Site::new(&path, id).await;
    let url = site.url().to_owned();
    site.running.stop().await;
    site.running = wrapped(path, url, |router| {
        router.layer(axum::middleware::from_fn(|request: axum::extract::Request, next: axum::middleware::Next| async move {
            let path = request.uri().path();
            if path.ends_with("/BeginBlob") || path.ends_with("/PutBlobPart") {
                return [("content-type", "application/grpc-web+proto"), ("grpc-status", "12")].into_response();
            }
            next.run(request).await
        }))
    })
    .await;
    let mut left = Bridge::open(&root.path().join("left"), id).await;
    let page = left.page("Film").await;
    let bytes = large(1);
    let film = bytes.clone();
    on(&left.host, move |g| g.attach(page, "film.mp4", &film).unwrap()).await;
    left.connect(&[&site]).await;
    let mut right = Bridge::open(&root.path().join("right"), id).await;
    right.connect(&[&site]).await;
    settled(&[&site], &[&left, &right], count(&left.db)).await;
    assert!(holds(&right, bytes).await);
    left.close().await;
    right.close().await;
    site.running.stop().await;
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
    let url = site.url().to_owned();
    site.running.stop().await;

    // Stall the real server's blob requests while allowing control and log traffic.
    let (release, gate) = tokio::sync::watch::channel(false);
    let (arrivals, mut waiting) = tokio::sync::mpsc::unbounded_channel();
    let stall = axum::middleware::from_fn(move |request: axum::extract::Request, next: axum::middleware::Next| {
        let mut gate = gate.clone();
        let arrivals = arrivals.clone();
        async move {
            let path = request.uri().path();
            if (path.ends_with("/GetBlob") || path.ends_with("/BeginBlob")) && !*gate.borrow() {
                arrivals.send(()).unwrap();
                gate.wait_for(|open| *open).await.unwrap();
            }
            next.run(request).await
        }
    });
    site.running = wrapped(path, url, |router| router.layer(stall)).await;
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
    let total = head(&site.db, site.id) + 1;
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
    let owner = &site.owner;
    let joined = join_server(&owner.server, id, &root.path().join("joined"), Some(Arc::clone(&owner.identity))).await.unwrap();
    let reader = Store::open_read_only(&joined.database).unwrap();
    let server = Store::open_read_only(&live.db).unwrap();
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
async fn the_relay_keeps_only_sealed_signed_operations_it_cannot_read() {
    let root = tempfile::tempdir().unwrap();
    let id = NodeId::generate();
    let site = Site::new(&root.path().join("server"), id).await;
    let mut source = Bridge::open(&root.path().join("source"), id).await;
    let page = source.page("Secret plans").await;
    on(&source.host, move |g| drop(g.attach(page, "plan.txt", b"attack at dawn").unwrap())).await;
    source.connect(&[&site]).await;
    let total = count(&source.db);
    settled(&[&site], &[&source], total).await;

    // Neither the Log Nor the Stored File Holds Any Plaintext.
    let mut log = std::fs::read(&site.db).unwrap();
    log.extend(std::fs::read(site.db.with_extension("db-wal")).unwrap_or_default());
    for secret in [b"Secret plans".as_slice(), b"plan.txt", b"attack at dawn"] {
        assert!(!log.windows(secret.len()).any(|window| window == secret));
    }
    let sealed = site.db.parent().unwrap().join("sealed");
    let stored: Vec<_> = std::fs::read_dir(&sealed).unwrap().map(|entry| std::fs::read(entry.unwrap().path()).unwrap()).collect();
    assert_eq!(stored.len(), 1);
    assert!(!stored[0].windows(6).any(|window| window == b"attack"));
    let hash = on(&source.host, |g| g.workspace_mut().unwrap().blobs().list().unwrap().pop().unwrap()).await;
    assert!(std::fs::read_dir(&sealed).unwrap().all(|entry| entry.unwrap().file_name().to_string_lossy() != hash), "files hide their hash");

    // Plain, Unsigned, Tampered or Conflicting Operations Are Refused and Store Nothing.
    let (transport, origin) = server_transport(&site.owner.server).unwrap();
    let mut client = SyncServiceClient::with_origin(transport, origin);
    let request = |ops| PushRequest { graph: id.to_string(), ops };
    let rows: Vec<kastalia_storage::Envelope> =
        Store::open_read_only(&source.db).unwrap().changes_since(0).unwrap().into_iter().map(Into::into).collect();
    let plain = kastalia_engine::sync::convert::envelope_to_pb(&rows[0]);
    let refused = client.push(request(vec![plain])).await.unwrap_err();
    assert_eq!(refused.code(), tonic::Code::InvalidArgument);
    let sealer = site.sealer().await;
    let mut fresh = rows[0].clone();
    fresh.counter = 10_000;
    let mut tampered = sealer.seal(&fresh).unwrap();
    tampered.hlc += 1;
    assert_eq!(client.push(request(vec![tampered])).await.unwrap_err().code(), tonic::Code::InvalidArgument);
    let mut unsigned = sealer.seal(&fresh).unwrap();
    unsigned.signature = vec![0; 64];
    assert_eq!(client.push(request(vec![unsigned])).await.unwrap_err().code(), tonic::Code::InvalidArgument);
    let conflict = sealer.seal(&rows[0]).unwrap();
    let refused = client.push(request(vec![sealer.seal(&fresh).unwrap(), conflict])).await.unwrap_err();
    assert!(refused.message().contains("other content"));
    assert_eq!(head(&site.db, site.id), total, "a refused page lands nothing");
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
    assert_eq!(head(&a.db, a.id), total - 1);
    assert_eq!(head(&b.db, b.id), total - 1);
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
    a.user.server.token = "expired".into();
    let links = bridge.connect(&[&a, &b]).await;
    bridge.links[0].1.status().wait_for(|s| matches!(s, Status::SignIn)).await.unwrap();
    bridge.page("Signed out on A").await;
    let total = count(&bridge.db);
    eventually("the valid session to sync", || async { head(&b.db, b.id) == total }).await;
    assert_eq!(head(&a.db, a.id), 0);
    a.user = a.owner.clone();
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
    // A Is Seeded With the Bridge's First Operation at Another Clock.
    bridge.connect(&[&b]).await;
    settled(&[&b], &[&bridge], count(&bridge.db)).await;
    let first: kastalia_storage::Envelope = Store::open_read_only(&bridge.db).unwrap().changes_since(0).unwrap().remove(0).into();
    let mut conflict = first.clone();
    conflict.hlc -= 1;
    let (transport, origin) = server_transport(&a.owner.server).unwrap();
    SyncServiceClient::with_origin(transport, origin)
        .push(PushRequest {
            graph: id.to_string(),
            ops: vec![a.sealer().await.seal(&conflict).unwrap()],
        })
        .await
        .unwrap();
    let account = std::mem::replace(&mut a.user.account.id, "different".into());
    bridge.connect(&[&a, &b]).await;
    eventually("refusal of a mismatched account", || async {
        matches!(&*bridge.links[0].1.status().borrow(),Status::Refused{reason} if reason.contains("account"))
    })
    .await;
    a.user.account.id = account;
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
    assert_eq!(head(&a.db, a.id), 1);
    assert_eq!(head(&b.db, b.id), total);
    bridge.close().await;
    a.running.stop().await;
    b.running.stop().await;
}

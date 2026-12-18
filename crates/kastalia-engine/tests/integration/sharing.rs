/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Hosting a graph from this PC, end to end over loopback iroh: a guest joins with an invite, both
// sides edit, attached files travel, presence is shared, and edits made while the host is away
// arrive once it is back.

/* === Imports === */

// Standard Library Imports
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

// Third Party Imports

// Local Imports
use kastalia_engine::model::Position;
use kastalia_engine::sync::{
    Device, HostService, Hosted, Invite, Peer, PeerKeys, PeerOptions, Replica, ReplicaOptions, Role, Status, Upstream, join,
};
use kastalia_engine::{Access, Graph, Host, Outcome};
use kastalia_runtime::files_folder;

/* === Private Functions === */

/// Runs `call` off the async threads: a workspace blocks on its own executor.
async fn blocking<R: Send + 'static>(call: impl FnOnce() -> R + Send + 'static) -> R {
    tokio::task::spawn_blocking(call).await.unwrap()
}

async fn on<R: Send + 'static>(host: &Host, call: impl for<'w> FnOnce(&mut Graph<'w>) -> R + Send + 'static) -> R {
    match host.run("local".to_owned(), Access::Write, call).await {
        Some(Outcome::Ran(result)) => result,
        _ => panic!("the graph owner is gone"),
    }
}

/// Waits up to ten seconds for `check` to hold.
async fn eventually<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let start = Instant::now();
    while !check().await {
        assert!(start.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

async fn content(host: &Host, block: kastalia_engine::model::NodeId) -> Option<String> {
    on(host, move |graph| graph.block(block).map(|block| block.content)).await
}

fn options(port: u16) -> PeerOptions {
    PeerOptions {
        bind: Some(SocketAddr::from(([127, 0, 0, 1], port))),
        ..PeerOptions::local()
    }
}

fn free_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Shares the graph at `folder` from a new endpoint on `port`.
async fn serve(device: &Device, port: u16, service: &HostService) -> (Peer, kastalia_transport::Serving) {
    // A Closed Endpoint Can Take a Moment to Release Its Port.
    let mut attempts = 0;
    let peer = loop {
        match Peer::bind(device.key().clone(), &options(port)).await {
            Ok(peer) => break peer,
            Err(error) if attempts < 50 => {
                attempts += 1;
                tracing::debug!(%error, "retrying bind");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => panic!("cannot bind port {port}: {error}"),
        }
    };
    let serving = peer.serve(service.routes());
    (peer, serving)
}

fn hosted(folder: &Path, host: Host, id: kastalia_engine::model::NodeId) -> Hosted {
    let database = folder.join("graph.db");
    Hosted {
        id,
        name: "Notes".into(),
        files: files_folder(&database),
        database,
        host,
    }
}

/* === Tests === */

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_guest_joins_edits_and_keeps_editing_while_the_host_is_away() {
    // The Host Shares a Graph With a Page, a Block and a File.
    let host_folder = tempfile::tempdir().unwrap();
    let path = host_folder.path().to_owned();
    let (host, page, block, file, id) = blocking(move || {
        let mut graph = Graph::create(&path).unwrap();
        let page = graph.create_page("Notes", &["hello".into()]).unwrap();
        let block = graph.tree(page).unwrap().blocks[0].id;
        let file = graph.attach(block, "a.txt", b"attached bytes").unwrap();
        graph.workspace_mut().unwrap().start_hosting().unwrap();
        let id = graph.id();
        (Host::spawn(graph).unwrap().0, page, block, file, id)
    })
    .await;
    let device = Device::ephemeral();
    let port = free_port();
    let service = HostService::new(
        "Dana's PC",
        PeerKeys {
            owner: device.id(),
            owner_name: "Dana's PC".into(),
        },
    );
    let (host_peer, serving) = serve(&device, port, &service).await;
    let invite = Invite::new(host_peer.addr(), id, Role::Editor);
    let (invite_id, hash) = (invite.id.clone(), invite.secret_hash());
    on(&host, move |graph| {
        graph.workspace_mut().unwrap().store_mut().create_invite(&invite_id, &hash, Role::Editor, None, Some(1)).unwrap()
    })
    .await;
    service.share(hosted(host_folder.path(), host.clone(), id)).unwrap();

    // The Guest Joins From the Link and Starts From the Snapshot, File Included.
    let link = invite.to_string();
    let guest_peer = Arc::new(Peer::bind(Device::ephemeral().key().clone(), &PeerOptions::local()).await.unwrap());
    let guest_folder = tempfile::tempdir().unwrap();
    let joined = join(&guest_peer, &link.parse().unwrap(), "Ana", &guest_folder.path().join("Notes")).await.unwrap();
    assert_eq!((joined.role, joined.graph_name.as_str(), joined.host_name.as_str()), (Role::Editor, "Notes", "Dana's PC"));
    assert!(join(&guest_peer, &invite, "Bo", &guest_folder.path().join("Again")).await.is_err(), "a single-use invite is spent");
    let path = guest_folder.path().join("Notes");
    let guest = blocking(move || Host::spawn(Graph::open(path).unwrap()).unwrap().0).await;
    assert_eq!(on(&guest, |graph| graph.id()).await, id);
    let expected = file.clone();
    assert_eq!(on(&guest, move |graph| graph.read_file(&expected).unwrap()).await, b"attached bytes");
    assert_eq!(content(&guest, block).await.as_deref(), Some("hello"));
    let replica = Replica::start(
        guest.clone(),
        ReplicaOptions {
            graph: id,
            upstream: Upstream::Peer {
                peer: Arc::clone(&guest_peer),
                host: invite.host.clone(),
            },
            database: joined.database.clone(),
        },
        "",
    );
    let status = replica.status();
    eventually("the replica to come online", || {
        let status = status.borrow().clone();
        async move { matches!(status, Status::Online { .. }) }
    })
    .await;

    // Edits Travel Both Ways, and the Host Names the Guest.
    on(&host, move |graph| graph.set_content(block, "from the host").unwrap()).await;
    eventually("the host's edit on the guest", || async { content(&guest, block).await.as_deref() == Some("from the host") }).await;
    let added = on(&guest, move |graph| graph.insert_block(page, Position::Last, "from the guest").unwrap()).await;
    eventually("the guest's block on the host", || async { content(&host, added).await.as_deref() == Some("from the guest") }).await;
    let actors = on(&host, |graph| graph.changes_since(0).unwrap().into_iter().map(|change| change.actor).collect::<Vec<_>>()).await;
    assert!(actors.iter().any(|actor| actor == "peer:Ana"), "{actors:?}");

    // A File the Guest Attaches Reaches the Host's Files.
    let sent = on(&guest, move |graph| graph.attach(added, "b.txt", b"guest bytes").unwrap()).await;
    eventually("the guest's file on the host", || {
        let sent = sent.clone();
        let host = host.clone();
        async move { on(&host, move |graph| graph.read_file(&sent).ok()).await.as_deref() == Some(b"guest bytes".as_slice()) }
    })
    .await;

    // Presence Reaches the Host.
    let (_, mut presence) = service.watch_presence(id).unwrap();
    replica.present(Some(page), Some(added));
    let seen = tokio::time::timeout(Duration::from_secs(5), presence.recv()).await.unwrap().unwrap();
    assert_eq!((seen.name.as_str(), seen.block.clone()), ("Ana", added.to_string()));

    // The Host Goes Away; the Guest Keeps Editing, and It Arrives When the Host Is Back.
    drop(serving);
    host_peer.close().await;
    drop(host_peer);
    eventually("the replica to notice", || {
        let status = status.borrow().clone();
        async move { matches!(status, Status::Waiting { .. }) }
    })
    .await;
    assert_eq!(status.borrow().describe(), "Waiting for Dana's PC");
    on(&guest, move |graph| graph.set_content(added, "written offline").unwrap()).await;
    on(&host, move |graph| graph.set_content(block, "host while apart").unwrap()).await;
    let (_host_peer, _serving) = serve(&device, port, &service).await;
    eventually("the offline edit on the host", || async { content(&host, added).await.as_deref() == Some("written offline") }).await;
    eventually("the host's edit on the guest", || async { content(&guest, block).await.as_deref() == Some("host while apart") }).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_viewer_follows_but_cannot_push_and_strangers_are_refused() {
    let host_folder = tempfile::tempdir().unwrap();
    let path = host_folder.path().to_owned();
    let (host, page, id) = blocking(move || {
        let mut graph = Graph::create(&path).unwrap();
        let page = graph.create_page("Notes", &["hello".into()]).unwrap();
        graph.workspace_mut().unwrap().start_hosting().unwrap();
        let id = graph.id();
        (Host::spawn(graph).unwrap().0, page, id)
    })
    .await;
    let device = Device::ephemeral();
    let service = HostService::new(
        "Dana's PC",
        PeerKeys {
            owner: device.id(),
            owner_name: "Dana's PC".into(),
        },
    );
    let (host_peer, _serving) = serve(&device, 0, &service).await;
    let invite = Invite::new(host_peer.addr(), id, Role::Viewer);
    let (invite_id, hash) = (invite.id.clone(), invite.secret_hash());
    on(&host, move |graph| graph.workspace_mut().unwrap().store_mut().create_invite(&invite_id, &hash, Role::Viewer, None, None).unwrap())
        .await;
    service.share(hosted(host_folder.path(), host.clone(), id)).unwrap();

    // A Device With a Wrong Secret Is Refused.
    let stranger = Peer::bind(Device::ephemeral().key().clone(), &PeerOptions::local()).await.unwrap();
    let mut forged = invite.clone();
    forged.secret = "guess".into();
    let folder = tempfile::tempdir().unwrap();
    assert!(join(&stranger, &forged, "Eve", &folder.path().join("x")).await.is_err());

    let guest_peer = Arc::new(Peer::bind(Device::ephemeral().key().clone(), &PeerOptions::local()).await.unwrap());
    let joined = join(&guest_peer, &invite, "Vic", &folder.path().join("Notes")).await.unwrap();
    assert_eq!(joined.role, Role::Viewer);
    let path = folder.path().join("Notes");
    let guest = blocking(move || Host::spawn(Graph::open(path).unwrap()).unwrap().0).await;
    let replica = Replica::start(
        guest.clone(),
        ReplicaOptions {
            graph: id,
            upstream: Upstream::Peer {
                peer: Arc::clone(&guest_peer),
                host: invite.host.clone(),
            },
            database: joined.database,
        },
        "",
    );
    let block = on(&host, move |graph| graph.insert_block(page, Position::Last, "for viewers").unwrap()).await;
    eventually("the host's block on the viewer", || async { content(&guest, block).await.as_deref() == Some("for viewers") }).await;
    on(&guest, move |graph| graph.set_content(block, "viewer edit").unwrap()).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(content(&host, block).await.as_deref(), Some("for viewers"));
    assert!(matches!(&*replica.status().borrow(), Status::Online { role: Role::Viewer, .. }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_streams_wake_on_edits_and_end_when_the_graph_is_unshared() {
    use kastalia_protocol::sync::v1::{self as pb, sync_service_server::SyncService};
    use kastalia_transport::Caller;

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().to_owned();
    let (host, id) = blocking(move || {
        let mut graph = Graph::create(&path).unwrap();
        graph.workspace_mut().unwrap().start_hosting().unwrap();
        let id = graph.id();
        (Host::spawn(graph).unwrap().0, id)
    })
    .await;
    let device = Device::ephemeral();
    let service = HostService::new(
        "Dana's PC",
        PeerKeys {
            owner: device.id(),
            owner_name: "Dana's PC".into(),
        },
    );
    service.share(hosted(folder.path(), host.clone(), id)).unwrap();
    let mut request = tonic::Request::new(pb::SubscribeRequest { graph: id.to_string(), after: 0 });
    request.extensions_mut().insert(Caller(device.id()));
    let mut stream = service.subscribe(request).await.unwrap().into_inner();
    let wait = Duration::from_secs(5);
    // A Write Job Wakes the Stream Without Waiting for a Poll.
    on(&host, |graph| graph.create_page("Woken", &[]).unwrap()).await;
    let event = tokio::time::timeout(wait, tokio_stream::StreamExt::next(&mut stream))
        .await
        .expect("the stream answers in time")
        .unwrap()
        .unwrap()
        .event;
    assert!(matches!(event, Some(pb::subscribe_response::Event::Operations(ops)) if !ops.ops.is_empty()));

    // Unsharing Ends the Stream With a Status, So the Graph's Owner Can Be Released.
    service.unshare(id);
    let status = tokio::time::timeout(wait, tokio_stream::StreamExt::next(&mut stream))
        .await
        .expect("the stream answers in time")
        .unwrap()
        .unwrap_err();
    assert_eq!(status.code(), tonic::Code::NotFound);
    assert!(tokio::time::timeout(wait, tokio_stream::StreamExt::next(&mut stream)).await.expect("the stream answers in time").is_none());
}

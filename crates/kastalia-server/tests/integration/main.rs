/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The server end to end over loopback gRPC-Web: the owner signs in with the setup code, creates a
// graph and follows it from two devices; a second account cannot see it; revoked devices stop.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// Third Party Imports
use kastalia_protocol::server::v1::{self as pb, account_service_client::AccountServiceClient};
use kastalia_transport::web::{ServerAddress, Transport, server_transport};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

// Local Imports
use kastalia_engine::model::{NodeId, Position};
use kastalia_engine::sync::{Identity, Replica, ReplicaOptions, Role, Status, follow_state, join_server, publishable_at, set_follow_state};
use kastalia_engine::{Access, Graph, Host, Outcome};
use kastalia_server::{Config, LibraryGraph, Server};

mod keys;
mod relay;

/* === Structs === */

struct Running {
    url: String,
    stop: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

/* === Implementations === */

impl Running {
    /// Stops the server and waits until it has closed its graphs.
    async fn stop(mut self) {
        let _ = self.stop.take().unwrap().send(());
        tokio::time::timeout(Duration::from_secs(20), self.task.take().unwrap()).await.expect("the server stops").unwrap();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

/* === Private Functions === */

async fn start(data: &Path) -> (Running, String) {
    let (running, code) = start_with(Config::local(data)).await;
    (running, code.expect("a new server has no operator"))
}

/// Starts a server as `kastalia-server serve` does; returns its setup code while it has no operator.
async fn start_with(config: Config) -> (Running, Option<String>) {
    listen(config, TcpListener::bind("127.0.0.1:0").await.unwrap()).await
}

async fn listen(config: Config, listener: TcpListener) -> (Running, Option<String>) {
    let server = tokio::task::spawn_blocking(move || Server::open(config)).await.unwrap().unwrap();
    let code = server.setup_code().unwrap();
    if code.is_none() {
        server.offer_recovery().unwrap();
    }
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(async move {
        server
            .serve_on(listener, async move {
                let _ = stopped.await;
            })
            .await
            .unwrap();
    });
    (Running { url, stop: Some(stop), task: Some(task) }, code)
}

fn accounts(url: &str, token: &str) -> AccountServiceClient<Transport> {
    let (transport, origin) = server_transport(&ServerAddress {
        url: url.to_owned(),
        token: token.to_owned(),
    })
    .unwrap();
    AccountServiceClient::with_origin(transport, origin)
}

async fn redeem(url: &str, code: &str, device: &str) -> pb::SignedIn {
    let request = pb::RedeemCodeRequest {
        code: code.to_owned(),
        device_name: device.to_owned(),
        name: String::new(),
    };
    accounts(url, "").redeem_code(request).await.unwrap().into_inner().signed_in.unwrap()
}

async fn on<R: Send + 'static>(host: &Host, call: impl for<'w> FnOnce(&mut Graph<'w>) -> R + Send + 'static) -> R {
    match host.run("local".to_owned(), Access::Write, call).await {
        Some(Outcome::Ran(result)) => result,
        _ => panic!("the graph owner is gone"),
    }
}

async fn eventually<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let start = Instant::now();
    while !check().await {
        assert!(start.elapsed() < Duration::from_secs(15), "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

/// The keys the device holding `token` uses: its account's key, the same on every device of the
/// account as if approved from the first, and a device key of its own. `None` for a token the
/// server does not know.
async fn identity(url: &str, token: &str) -> Option<Arc<Identity>> {
    static ACCOUNTS: Mutex<Option<HashMap<String, Vec<u8>>>> = Mutex::new(None);
    let account = accounts(url, token).who_am_i(pb::WhoAmIRequest {}).await.ok()?.into_inner().account?.id;
    let mut known = ACCOUNTS.lock().unwrap();
    let seed =
        known.get_or_insert_with(HashMap::new).entry(account).or_insert_with(|| Identity::generate().unwrap().to_bytes()[..32].to_vec());
    let mut bytes = seed.clone();
    bytes.extend_from_slice(&Identity::generate().unwrap().to_bytes()[32..]);
    Some(Arc::new(Identity::from_bytes(&bytes).unwrap()))
}

/// Joins `graph` as the device holding `token` into `folder` and starts following it, as its owner.
async fn follow(url: &str, token: &str, graph: NodeId, folder: &Path) -> (Host, Replica) {
    follow_as(url, token, graph, folder, Role::Owner).await
}

/// Joins `graph` as the device holding `token`, which has `role` on it, and starts following it.
async fn follow_as(url: &str, token: &str, graph: NodeId, folder: &Path, role: Role) -> (Host, Replica) {
    let server = ServerAddress {
        url: url.to_owned(),
        token: token.to_owned(),
    };
    let identity = identity(url, token).await;
    let joined = join_server(&server, graph, folder, identity.clone()).await.unwrap();
    assert_eq!(joined.role, role);
    let path = folder.to_owned();
    let host = tokio::task::spawn_blocking(move || Host::spawn(Graph::open(path).unwrap()).unwrap().0).await.unwrap();
    let replica = Replica::start(
        host.clone(),
        ReplicaOptions {
            check_interval: Some(Duration::from_secs(1)),
            graph,
            server,
            database: joined.database,
            link: joined.link,
            sources: vec![],
            identity,
        },
        &joined.host_name,
    );
    let status = replica.status();
    eventually("the replica to come online", || {
        let online = matches!(*status.borrow(), Status::Online { .. });
        async move { online }
    })
    .await;
    (host, replica)
}

/* === Tests === */

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_owner_syncs_a_graph_between_two_devices_and_others_cannot_see_it() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();

    // The Owner Signs In With the Setup Code, Which Then Stops Working.
    let info = accounts(&url, "").get_server_info(pb::GetServerInfoRequest {}).await.unwrap().into_inner();
    assert_eq!(info.name, "Test Server");
    let owner = redeem(&url, &setup, "Laptop").await;
    assert!(owner.account.as_ref().unwrap().operator);
    let again = pb::RedeemCodeRequest {
        code: setup.clone(),
        device_name: "Other".into(),
        name: String::new(),
    };
    assert!(accounts(&url, "").redeem_code(again).await.is_err(), "a setup code works once");

    // They Create a Graph and Follow It From the Laptop.
    let mut client = accounts(&url, &owner.token);
    let graph =
        client.create_graph(pb::CreateGraphRequest { name: "Notes".into(), id: String::new() }).await.unwrap().into_inner().graph.unwrap();
    let id = NodeId::parse(&graph.id).unwrap();
    let laptop_folder = tempfile::tempdir().unwrap();
    let (laptop, laptop_sync) = follow(&url, &owner.token, id, &laptop_folder.path().join("Notes")).await;
    let page = on(&laptop, |graph| graph.create_page("Plans", &["from the laptop".into()]).unwrap()).await;

    // A Second Device Pairs, Joins and Sees the Page; Its Edit Reaches the Laptop.
    let pairing = client.create_pairing_code(pb::CreatePairingCodeRequest {}).await.unwrap().into_inner().code.unwrap();
    let phone = redeem(&url, &pairing.code.to_lowercase(), "Phone").await;
    assert_eq!(phone.account.as_ref().unwrap().id, owner.account.as_ref().unwrap().id);
    let phone_folder = tempfile::tempdir().unwrap();
    let (phone_graph, _phone_sync) = follow(&url, &phone.token, id, &phone_folder.path().join("Notes")).await;
    eventually("the laptop's page on the phone", || {
        let phone_graph = phone_graph.clone();
        async move { on(&phone_graph, move |graph| graph.tree(page).is_ok()).await }
    })
    .await;
    let block = on(&phone_graph, move |graph| graph.insert_block(page, Position::Last, "from the phone").unwrap()).await;
    eventually("the phone's block on the laptop", || {
        let laptop = laptop.clone();
        async move { on(&laptop, move |graph| graph.block(block).map(|block| block.content)).await.as_deref() == Some("from the phone") }
    })
    .await;

    // Someone Invited Gets Their Own Account and Cannot Reach the Owner's Graph.
    let invite =
        client.create_invite(pb::CreateInviteRequest { name: "Ana".into(), operator: false }).await.unwrap().into_inner().code.unwrap();
    let ana = redeem(&url, &invite.code, "Ana's PC").await;
    assert_eq!(ana.account.as_ref().unwrap().name, "Ana");
    let mut ana_client = accounts(&url, &ana.token);
    assert!(ana_client.list_graphs(pb::ListGraphsRequest::default()).await.unwrap().into_inner().graphs.is_empty());
    assert!(ana_client.create_invite(pb::CreateInviteRequest::default()).await.is_err(), "members cannot invite");
    let ana_server = ServerAddress {
        url: url.clone(),
        token: ana.token.clone(),
    };
    let refused = join_server(&ana_server, id, &tempfile::tempdir().unwrap().path().join("Notes"), identity(&url, &ana.token).await).await;
    assert!(refused.is_err(), "another account cannot join the graph");
    let nobody = ServerAddress { url: url.clone(), token: String::new() };
    assert!(join_server(&nobody, id, &tempfile::tempdir().unwrap().path().join("Notes"), None).await.is_err());

    // A Device Signs In by Showing a Code the Laptop Approves, Which Seals the Account Key to It.
    let account_key = kastalia_crypto::AccountKey::generate().unwrap();
    let (request_secret, request_key) = kastalia_crypto::seal::request_key().unwrap();
    let mut tablet = accounts(&url, "");
    let begun = tablet
        .begin_sign_in(pb::BeginSignInRequest {
            device_name: "Tablet".into(),
            request_key: request_key.to_vec(),
        })
        .await
        .unwrap()
        .into_inner();
    let waiting = tablet.complete_sign_in(pb::CompleteSignInRequest { request: begun.request.clone() }).await.unwrap().into_inner();
    assert_eq!(waiting.state, pb::SignInState::Pending as i32);
    let shown = client.get_sign_in(pb::GetSignInRequest { user_code: begun.user_code.clone() }).await.unwrap().into_inner();
    assert_eq!((shown.device_name.as_str(), shown.request_key.as_slice()), ("Tablet", request_key.as_slice()));
    let sealed = kastalia_crypto::seal::seal_to(&request_key, account_key.seed().as_bytes(), b"sign-in").unwrap();
    let approved = client
        .approve_sign_in(pb::ApproveSignInRequest {
            user_code: begun.user_code.clone(),
            approve: true,
            sealed_account_key: sealed,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(approved.device_name, "Tablet");
    let done = tablet.complete_sign_in(pb::CompleteSignInRequest { request: begun.request.clone() }).await.unwrap().into_inner();
    assert_eq!(done.state, pb::SignInState::Approved as i32);
    let opened = kastalia_crypto::seal::open(&request_secret, &done.sealed_account_key, b"sign-in").unwrap();
    assert_eq!(opened, account_key.seed().as_bytes());
    let tablet_token = done.signed_in.unwrap().token;
    let twice = tablet.complete_sign_in(pb::CompleteSignInRequest { request: begun.request }).await.unwrap().into_inner();
    assert_eq!(twice.state, pb::SignInState::Expired as i32, "an approval is collected once");
    assert!(twice.sealed_account_key.is_empty());

    // Revoking the Phone Stops Its Token.
    let devices = client.list_devices(pb::ListDevicesRequest::default()).await.unwrap().into_inner().devices;
    assert_eq!(devices.len(), 3);
    client.revoke_device(pb::RevokeDeviceRequest { id: phone.device.clone() }).await.unwrap();
    assert!(accounts(&url, &phone.token).who_am_i(pb::WhoAmIRequest {}).await.is_err());
    assert!(accounts(&url, &tablet_token).who_am_i(pb::WhoAmIRequest {}).await.is_ok());

    // The Graph Survives a Restart; Deleting It Takes It Away.
    drop((laptop_sync, _phone_sync));
    running.stop().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let config = Config::local(data.path());
    let reopened = tokio::task::spawn_blocking(move || Server::open(config)).await.unwrap().unwrap();
    assert_eq!(reopened.setup_code().unwrap(), None, "an operator exists");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { reopened.serve_on(listener, std::future::pending()).await.unwrap() });
    let mut client = accounts(&url, &owner.token);
    let graphs = client.list_graphs(pb::ListGraphsRequest::default()).await.unwrap().into_inner().graphs;
    assert_eq!(graphs.iter().map(|graph| graph.name.as_str()).collect::<Vec<_>>(), ["Notes"]);
    let again = tempfile::tempdir().unwrap();
    let rejoined = join_server(
        &ServerAddress {
            url: url.clone(),
            token: owner.token.clone(),
        },
        id,
        &again.path().join("Notes"),
        identity(&url, &owner.token).await,
    )
    .await
    .unwrap();
    let path = rejoined.database.clone();
    let check = tokio::task::spawn_blocking(move || Host::spawn(Graph::open(path).unwrap()).unwrap().0).await.unwrap();
    assert_eq!(on(&check, move |graph| graph.block(block).map(|block| block.content)).await.as_deref(), Some("from the phone"));
    client.delete_graph(pb::DeleteGraphRequest { id: graph.id.clone() }).await.unwrap();
    assert!(client.list_graphs(pb::ListGraphsRequest::default()).await.unwrap().into_inner().graphs.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_local_graph_published_to_a_server_keeps_its_id_and_uploads_its_pages() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let owner = redeem(&url, &setup, "Laptop").await;

    // A Graph Made on This Device, Never Synced.
    let folder = tempfile::tempdir().unwrap();
    let database = folder.path().join("graph.db");
    let made = database.clone();
    let page = tokio::task::spawn_blocking(move || {
        let mut graph = Graph::create(made).unwrap();
        let page = graph.create_page("Plans", &["written offline".into()]).unwrap();
        graph.close().unwrap();
        page
    })
    .await
    .unwrap();

    // Publishing: the Server Adopts the Graph's Id, and the Graph Then Follows It.
    let id = publishable_at(&database).unwrap();
    let mut client = accounts(&url, &owner.token);
    let created =
        client.create_graph(pb::CreateGraphRequest { name: "Plans".into(), id: id.to_string() }).await.unwrap().into_inner().graph.unwrap();
    assert_eq!(created.id, id.to_string(), "the server keeps the local graph's id");
    let server = ServerAddress {
        url: url.clone(),
        token: owner.token.clone(),
    };
    let values = follow_state(&server, id).await.unwrap();
    let target = database.clone();
    let link = tokio::task::spawn_blocking(move || set_follow_state(&target, &values)).await.unwrap().unwrap();
    assert_eq!(publishable_at(&database).unwrap(), id, "another server adopts the same id");

    let path = database.clone();
    let host = tokio::task::spawn_blocking(move || Host::spawn(Graph::open(path).unwrap()).unwrap().0).await.unwrap();
    let replica = Replica::start(
        host.clone(),
        ReplicaOptions {
            check_interval: Some(Duration::from_secs(1)),
            graph: id,
            link,
            sources: vec![],
            server: server.clone(),
            database: database.clone(),
            identity: identity(&url, &owner.token).await,
        },
        "server",
    );
    let status = replica.status();
    eventually("the published graph to upload", || {
        let done = matches!(*status.borrow(), Status::Online { pending: 0, .. });
        async move { done }
    })
    .await;
    let stats = replica.stats().borrow().clone();
    assert!(stats.sent > 0, "the upload counts as sent: {stats:?}");
    assert_eq!(stats.received, 0, "this device's own operations are not counted as received");
    assert!(stats.synced_at.is_some() && stats.connected_at.is_some() && stats.connections == 1, "{stats:?}");

    // Another Device Joins It From the Server and Sees What Was Written Offline.
    let phone = tempfile::tempdir().unwrap();
    let (phone_graph, _phone_sync) = follow(&url, &owner.token, id, &phone.path().join("Plans")).await;
    eventually("the offline page on the phone", || {
        let phone_graph = phone_graph.clone();
        async move { on(&phone_graph, move |graph| graph.tree(page).is_ok()).await }
    })
    .await;
    drop(replica);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn long_lists_come_in_pages() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let owner = redeem(&running.url, &setup, "Laptop").await;
    let mut client = accounts(&running.url, &owner.token);
    for name in ["Delta", "Alpha", "Charlie", "Bravo", "Alpha"] {
        client.create_graph(pb::CreateGraphRequest { name: name.into(), id: String::new() }).await.unwrap();
    }
    let (mut names, mut page_token, mut pages) = (Vec::new(), String::new(), 0);
    loop {
        let page = client.list_graphs(pb::ListGraphsRequest { page_size: 2, page_token }).await.unwrap().into_inner();
        assert!(page.graphs.len() <= 2);
        names.extend(page.graphs.into_iter().map(|graph| graph.name));
        pages += 1;
        if page.next_page_token.is_empty() {
            break;
        }
        page_token = page.next_page_token;
    }
    assert_eq!(names, ["Alpha", "Alpha", "Bravo", "Charlie", "Delta"]);
    assert_eq!(pages, 3);
    let devices = client.list_devices(pb::ListDevicesRequest { page_size: 1, page_token: String::new() }).await.unwrap().into_inner();
    assert_eq!(devices.devices.len(), 1);
    assert!(devices.next_page_token.is_empty(), "one device fits one page");
    let bad = client.list_graphs(pb::ListGraphsRequest { page_size: 0, page_token: "zz".into() }).await.unwrap_err();
    assert_eq!(bad.code(), tonic::Code::InvalidArgument);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sign_in_database_fault_is_unavailable_not_signed_out() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let owner = redeem(&running.url, &setup, "Laptop").await;
    let mut client = accounts(&running.url, &owner.token);
    client.who_am_i(pb::WhoAmIRequest {}).await.unwrap();

    // The Account Database Breaks Under the Server, So Token Checks Fail.
    let operator = rusqlite::Connection::open(data.path().join("control.db")).unwrap();
    operator.execute_batch("ALTER TABLE devices RENAME TO devices_away").unwrap();
    let refused = client.who_am_i(pb::WhoAmIRequest {}).await.unwrap_err();
    assert_eq!(refused.code(), tonic::Code::Unavailable, "{refused:?}");
    let unknown = accounts(&running.url, "not-a-token").who_am_i(pb::WhoAmIRequest {}).await.unwrap_err();
    assert_eq!(unknown.code(), tonic::Code::Unavailable);

    // Once It Is Back, the Same Token Works and a Bad One Is Unauthenticated.
    operator.execute_batch("ALTER TABLE devices_away RENAME TO devices").unwrap();
    client.who_am_i(pb::WhoAmIRequest {}).await.unwrap();
    let bad = accounts(&running.url, "not-a-token").who_am_i(pb::WhoAmIRequest {}).await.unwrap_err();
    assert_eq!(bad.code(), tonic::Code::Unauthenticated);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleting_a_followed_graph_answers_at_once_and_moves_it_aside_once_released() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let owner = redeem(&url, &setup, "Laptop").await;
    let mut client = accounts(&url, &owner.token);
    let graph =
        client.create_graph(pb::CreateGraphRequest { name: "Notes".into(), id: String::new() }).await.unwrap().into_inner().graph.unwrap();
    let id = NodeId::parse(&graph.id).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (_laptop, laptop_sync) = follow(&url, &owner.token, id, &folder.path().join("Notes")).await;

    // The Laptop's Live Stream Still Holds the Graph, Yet the Call Answers Straight Away.
    let started = Instant::now();
    client.delete_graph(pb::DeleteGraphRequest { id: graph.id.clone() }).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(2), "deleting took {:?}", started.elapsed());
    assert!(client.list_graphs(pb::ListGraphsRequest::default()).await.unwrap().into_inner().graphs.is_empty());
    let missing = client.delete_graph(pb::DeleteGraphRequest { id: graph.id.clone() }).await.unwrap_err();
    assert_eq!(missing.code(), tonic::Code::NotFound);

    // Once Nothing Follows It, Its Folder Moves to the Deleted Folder.
    drop(laptop_sync);
    let hosted = data.path().join("graphs").join(&graph.id);
    eventually("the deleted graph's folder to move aside", || {
        let gone = !hosted.exists();
        async move { gone }
    })
    .await;
    let moved: Vec<_> = std::fs::read_dir(data.path().join("deleted")).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(moved.len(), 1);
    assert!(moved[0].to_string_lossy().starts_with(&graph.id));
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_drops_half_made_graphs_and_moves_deleted_ones_aside() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let owner = redeem(&running.url, &setup, "Laptop").await;
    let graph = accounts(&running.url, &owner.token)
        .create_graph(pb::CreateGraphRequest { name: "Notes".into(), id: String::new() })
        .await
        .unwrap()
        .into_inner()
        .graph
        .unwrap();
    running.stop().await;

    // A Crash Left a Graph Half Made and a Deleted Graph's Folder in Place. Beside Them Is a Folder
    // the Server Does Not Own, Such as One of the App's Graphs.
    let graphs = data.path().join("graphs");
    std::fs::create_dir_all(graphs.join(".new-interrupted")).unwrap();
    std::fs::create_dir_all(graphs.join("Someone Else's")).unwrap();
    let control = rusqlite::Connection::open(data.path().join("control.db")).unwrap();
    control.execute("UPDATE graphs SET deleted_at = 1 WHERE id = ?1", [&graph.id]).unwrap();
    drop(control);
    let config = Config::local(data.path());
    let reopened = tokio::task::spawn_blocking(move || Server::open(config)).await.unwrap().unwrap();
    let mut left: Vec<_> = std::fs::read_dir(&graphs).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["Someone Else's"]);
    let moved: Vec<_> =
        std::fs::read_dir(data.path().join("deleted")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(moved.len(), 1);
    assert!(moved[0].starts_with(&graph.id));
    tokio::task::spawn_blocking(move || reopened.close(Duration::from_secs(5))).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_code_lets_someone_open_one_graph_with_its_role() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let owner = redeem(&url, &setup, "Laptop").await;
    let mut client = accounts(&url, &owner.token);
    let graph =
        client.create_graph(pb::CreateGraphRequest { name: "Notes".into(), id: String::new() }).await.unwrap().into_inner().graph.unwrap();
    client.create_graph(pb::CreateGraphRequest { name: "Diary".into(), id: String::new() }).await.unwrap();
    let id = NodeId::parse(&graph.id).unwrap();
    let laptop_folder = tempfile::tempdir().unwrap();
    let (laptop, _laptop_sync) = follow(&url, &owner.token, id, &laptop_folder.path().join("Notes")).await;
    let page = on(&laptop, |graph| graph.create_page("Plans", &["from the owner".into()]).unwrap()).await;

    // Sam Has No Account Here: the Code Makes One, Named as Sam Asks, and Signs Sam In.
    let share = |role: &str, uses: u32| pb::CreateShareCodeRequest {
        graph: graph.id.clone(),
        role: role.to_owned(),
        uses,
        days: 0,
        sealed_keys: Vec::new(),
    };
    let code = client.create_share_code(share("editor", 1)).await.unwrap().into_inner().code.unwrap();
    let request = pb::RedeemCodeRequest {
        code: code.code.clone(),
        device_name: "Sam's PC".into(),
        name: "Sam".into(),
    };
    let sam = accounts(&url, "").redeem_code(request.clone()).await.unwrap().into_inner().signed_in.unwrap();
    assert_eq!(sam.account.as_ref().unwrap().name, "Sam");
    assert!(accounts(&url, "").redeem_code(request).await.is_err(), "a single-use code is spent");
    let mut sam_client = accounts(&url, &sam.token);
    let seen = sam_client.list_graphs(pb::ListGraphsRequest::default()).await.unwrap().into_inner().graphs;
    assert_eq!(seen.iter().map(|graph| (graph.name.as_str(), graph.role.as_str())).collect::<Vec<_>>(), [("Notes", "editor")]);
    assert_eq!(sam_client.create_share_code(share("viewer", 0)).await.unwrap_err().code(), tonic::Code::NotFound, "only the owner shares");

    // Sam Follows the Graph and Edits It; the Owner Sees the Edit.
    let sam_folder = tempfile::tempdir().unwrap();
    let (sam_graph, _sam_sync) = follow_as(&url, &sam.token, id, &sam_folder.path().join("Notes"), Role::Editor).await;
    eventually("the owner's page for Sam", || {
        let sam_graph = sam_graph.clone();
        async move { on(&sam_graph, move |graph| graph.tree(page).is_ok()).await }
    })
    .await;
    let block = on(&sam_graph, move |graph| graph.insert_block(page, Position::Last, "from Sam").unwrap()).await;
    eventually("Sam's block for the owner", || {
        let laptop = laptop.clone();
        async move { on(&laptop, move |graph| graph.block(block).map(|block| block.content)).await.as_deref() == Some("from Sam") }
    })
    .await;

    // Ana, Signed In Already, Redeems a Viewer Code: It Joins Her Account and She Keeps Her Token.
    let invite =
        client.create_invite(pb::CreateInviteRequest { name: "Ana".into(), operator: false }).await.unwrap().into_inner().code.unwrap();
    let ana = redeem(&url, &invite.code, "Ana's PC").await;
    let viewer = client.create_share_code(share("viewer", 0)).await.unwrap().into_inner().code.unwrap();
    let mut ana_client = accounts(&url, &ana.token);
    let request = pb::RedeemCodeRequest {
        code: viewer.code,
        device_name: "Ana's PC".into(),
        name: String::new(),
    };
    assert!(ana_client.redeem_code(request).await.unwrap().into_inner().signed_in.is_none());
    let seen = ana_client.list_graphs(pb::ListGraphsRequest::default()).await.unwrap().into_inner().graphs;
    assert_eq!(seen.iter().map(|graph| graph.role.as_str()).collect::<Vec<_>>(), ["viewer"]);
    let ana_folder = tempfile::tempdir().unwrap();
    let (_ana_graph, _ana_sync) = follow_as(&url, &ana.token, id, &ana_folder.path().join("Notes"), Role::Viewer).await;
    let (transport, origin) = server_transport(&ServerAddress {
        url: url.clone(),
        token: ana.token.clone(),
    })
    .unwrap();
    let mut ana_sync = kastalia_protocol::sync::v1::sync_service_client::SyncServiceClient::with_origin(transport, origin);
    let push = kastalia_protocol::sync::v1::PushRequest { graph: graph.id.clone(), ops: Vec::new() };
    assert_eq!(ana_sync.push(push).await.unwrap_err().code(), tonic::Code::PermissionDenied, "a viewer cannot push");
    assert_eq!(client.create_share_code(share("owner", 0)).await.unwrap_err().code(), tonic::Code::InvalidArgument);

    // The Owner Sees Both and Takes Sam Off; Sam Can No Longer Reach the Graph.
    let members = client.list_members(pb::ListMembersRequest { graph: graph.id.clone() }).await.unwrap().into_inner().members;
    assert_eq!(
        members.iter().map(|member| (member.name.as_str(), member.role.as_str())).collect::<Vec<_>>(),
        [("Ana", "viewer"), ("Sam", "editor")]
    );
    let sam_id = sam.account.unwrap().id;
    let remove = pb::RemoveMemberRequest {
        graph: graph.id.clone(),
        account: sam_id,
        keys: Vec::new(),
    };
    client.remove_member(remove).await.unwrap();
    let sam_server = ServerAddress {
        url: url.clone(),
        token: sam.token.clone(),
    };
    assert!(
        join_server(
            &sam_server,
            id,
            &tempfile::tempdir().unwrap().path().join("Notes"),
            identity(&sam_server.url, &sam_server.token).await
        )
        .await
        .is_err()
    );
    assert!(sam_client.list_graphs(pb::ListGraphsRequest::default()).await.unwrap().into_inner().graphs.is_empty());

    // The Owner Lists Everyone and Every Live Code Across Their Graphs, Withdraws the Code and Removes Ana.
    let people = client.list_people(pb::ListPeopleRequest::default()).await.unwrap().into_inner();
    assert_eq!(
        people.people.iter().map(|person| (person.name.as_str(), person.role.as_str(), person.graphs)).collect::<Vec<_>>(),
        [("Ana", "viewer", 1)]
    );
    assert!(people.next_page_token.is_empty());
    let nobody = pb::ListPeopleRequest {
        query: "sam".into(),
        ..Default::default()
    };
    assert!(client.list_people(nobody).await.unwrap().into_inner().people.is_empty(), "Sam was removed");
    assert!(sam_client.list_people(pb::ListPeopleRequest::default()).await.unwrap().into_inner().people.is_empty(), "Sam shares nothing");
    let codes = client.list_share_codes(pb::ListShareCodesRequest::default()).await.unwrap().into_inner().share_codes;
    assert_eq!(
        codes.iter().map(|code| (code.graph_name.as_str(), code.role.as_str(), code.uses_left)).collect::<Vec<_>>(),
        [("Notes", "viewer", None)],
        "the spent editor code is gone"
    );
    let other = pb::ListShareCodesRequest {
        query: "diary".into(),
        ..Default::default()
    };
    assert!(client.list_share_codes(other).await.unwrap().into_inner().share_codes.is_empty());
    let revoke = pb::RevokeShareCodeRequest { id: codes[0].id.clone() };
    assert_eq!(sam_client.revoke_share_code(revoke.clone()).await.unwrap_err().code(), tonic::Code::NotFound, "only the owner withdraws");
    client.revoke_share_code(revoke.clone()).await.unwrap();
    assert!(client.list_share_codes(pb::ListShareCodesRequest::default()).await.unwrap().into_inner().share_codes.is_empty());
    assert_eq!(client.revoke_share_code(revoke).await.unwrap_err().code(), tonic::Code::NotFound);
    let ana_id = ana.account.unwrap().id;
    let owner_keys = identity(&url, &owner.token).await.unwrap();
    let removed = kastalia_engine::sync::sealed::remove_person(&mut client, Some(&owner_keys), &ana_id).await.unwrap();
    assert!(removed.rekeyed, "every graph they lost moved to a new key");
    assert!(ana_client.list_graphs(pb::ListGraphsRequest::default()).await.unwrap().into_inner().graphs.is_empty());
    let again = client.remove_person(pb::RemovePersonRequest { account: ana_id, rekeys: Vec::new() }).await.unwrap_err();
    assert_eq!(again.code(), tonic::Code::NotFound);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_server_answers_through_an_iroh_tunnel_with_the_same_sign_in() {
    use kastalia_transport::{Options, Peer, SecretKey, web};
    let data = tempfile::tempdir().unwrap();
    let config = Config::local(data.path());
    let server = tokio::task::spawn_blocking(move || Server::open(config)).await.unwrap().unwrap();
    let setup = server.setup_code().unwrap().unwrap();
    let host = Peer::bind(SecretKey::generate(), &Options::local()).await.unwrap();
    let _serving = host.serve(tonic::service::Routes::from(server.router()));
    let guest = std::sync::Arc::new(Peer::bind(SecretKey::generate(), &Options::local()).await.unwrap());
    let client = |token: &str| {
        let guest = std::sync::Arc::clone(&guest);
        let transport = web::tunnel(move || std::future::ready(Ok(std::sync::Arc::clone(&guest))), host.addr(), token).unwrap();
        AccountServiceClient::new(transport)
    };
    let info = client("").get_server_info(pb::GetServerInfoRequest {}).await.unwrap().into_inner();
    assert_eq!(info.name, "Test Server");
    let request = pb::RedeemCodeRequest {
        code: setup,
        device_name: "Far Away".into(),
        name: String::new(),
    };
    let signed_in = client("").redeem_code(request).await.unwrap().into_inner().signed_in.unwrap();
    let me = client(&signed_in.token).who_am_i(pb::WhoAmIRequest {}).await.unwrap().into_inner();
    assert_eq!(me.device, signed_in.device);
    assert_eq!(client("nope").who_am_i(pb::WhoAmIRequest {}).await.unwrap_err().code(), tonic::Code::Unauthenticated);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_graph_shared_from_the_apps_server_syncs_through_a_tunnel_with_a_share_code() {
    use kastalia_transport::{Options, Peer, SecretKey, web};

    // The App's Server Shares the Graph It Has Open, Where the App Keeps It.
    let data = tempfile::tempdir().unwrap();
    let config = Config {
        open_graphs: false,
        ..Config::local(data.path())
    };
    let server = tokio::task::spawn_blocking(move || Server::open(config)).await.unwrap().unwrap();
    let library = tempfile::tempdir().unwrap();
    let folder = library.path().join("Notes");
    let (host, database, id) = tokio::task::spawn_blocking(move || {
        let mut graph = Graph::create(&folder).unwrap();
        graph.workspace_mut().unwrap().start_hosting().unwrap();
        let (database, id) = (graph.path().unwrap().to_owned(), graph.id());
        (Host::spawn(graph).unwrap().0, database, id)
    })
    .await
    .unwrap();
    let page = on(&host, |graph| graph.create_page("Plans", &["from the host".into()]).unwrap()).await;
    let owner = server.local_owner("Dana").unwrap();
    let shared = server.share_graph(&owner, id, "Notes", &database, host.clone()).unwrap();
    let (code, _) = server.share_code(&owner.id, &id.to_string(), Role::Editor, Some(1), None, None).unwrap();

    // Through the Tunnel, the Code Signs Ana In, and She Follows and Edits the Graph.
    let tunnel = Peer::bind(SecretKey::generate(), &Options::local()).await.unwrap();
    let _serving = tunnel.serve(tonic::service::Routes::from(server.router()));
    let url = web::tunnel_url(&tunnel.addr());
    let request = pb::RedeemCodeRequest {
        code,
        device_name: "Ana's PC".into(),
        name: "Ana".into(),
    };
    let ana = accounts(&url, "").redeem_code(request).await.unwrap().into_inner().signed_in.unwrap();
    let ana_folder = tempfile::tempdir().unwrap();
    let (ana_graph, _ana_sync) = follow_as(&url, &ana.token, id, &ana_folder.path().join("Notes"), Role::Editor).await;
    eventually("the host's page at Ana's", || {
        let ana_graph = ana_graph.clone();
        async move { on(&ana_graph, move |graph| graph.tree(page).is_ok()).await }
    })
    .await;
    let block = on(&ana_graph, move |graph| graph.insert_block(page, Position::Last, "from Ana").unwrap()).await;
    eventually("Ana's block at the host", || {
        let host = host.clone();
        async move { on(&host, move |graph| graph.block(block).map(|block| block.content)).await.as_deref() == Some("from Ana") }
    })
    .await;
    let members = server.members(&owner.id, &id.to_string()).unwrap();
    assert_eq!(members.iter().map(|member| member.name.as_str()).collect::<Vec<_>>(), ["Ana"]);

    // The Graph Stays Where It Was; Once It Is No Longer Shared, Ana Is Told So.
    assert!(!data.path().join("graphs").join(id.to_string()).exists(), "the server keeps no copy of its own");
    drop(shared);
    let ana_keys = identity(&url, &ana.token).await;
    let refused =
        join_server(&ServerAddress { url, token: ana.token }, id, &tempfile::tempdir().unwrap().path().join("Notes"), ana_keys).await;
    assert!(refused.is_err(), "nobody reaches a graph its host stopped sharing");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_app_calls_its_own_server_as_it_calls_any_other() {
    let data = tempfile::tempdir().unwrap();
    let config = Config {
        open_graphs: false,
        ..Config::local(data.path())
    };
    let server = tokio::task::spawn_blocking(move || Server::open(config)).await.unwrap().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let serving = server.clone();
    tokio::spawn(async move { serving.serve_on(listener, std::future::pending()).await.unwrap() });

    // Signed In, the App Is the Person Whose Device It Is, and No Device on Their List.
    let token = server.sign_in_app();
    let owner = server.local_owner("Dana").unwrap();
    let mut client = accounts(&url, &token);
    let me = client.who_am_i(pb::WhoAmIRequest {}).await.unwrap().into_inner().account.unwrap();
    assert_eq!((me.id.as_str(), me.name.as_str(), me.owner), (owner.id.as_str(), "Dana", true));
    assert!(client.list_devices(pb::ListDevicesRequest::default()).await.unwrap().into_inner().devices.is_empty());

    // The Graphs on the Device Are Listed Where They Are, a Page at a Time, by Name.
    let library = tempfile::tempdir().unwrap();
    let folder = library.path().to_owned();
    let (mut graphs, ids) = tokio::task::spawn_blocking(move || {
        let made = ["Work", "Notes"].map(|name| {
            let graph = Graph::create(folder.join(name)).unwrap();
            let database = graph.path().unwrap().to_owned();
            (LibraryGraph { name: name.into(), database }, graph.id().to_string())
        });
        made.into_iter().unzip::<_, _, Vec<_>, Vec<_>>()
    })
    .await
    .unwrap();
    graphs.push(LibraryGraph {
        name: "Gone".into(),
        database: library.path().join("Gone").join("graph.db"),
    });
    server.set_library(graphs);
    let first = client.list_graphs(pb::ListGraphsRequest { page_size: 1, page_token: String::new() }).await.unwrap().into_inner();
    let request = pb::ListGraphsRequest {
        page_size: 1,
        page_token: first.next_page_token.clone(),
    };
    let second = client.list_graphs(request).await.unwrap().into_inner();
    let listed: Vec<_> = first.graphs.iter().chain(&second.graphs).map(|graph| (graph.name.as_str(), graph.id.as_str())).collect();
    assert_eq!(listed, [("Notes", ids[1].as_str()), ("Work", ids[0].as_str())]);
    assert!(second.next_page_token.is_empty(), "a graph whose file is gone is not listed");
    assert!(!library.path().join("Gone").exists(), "listing makes no file");

    // Signing In Again Ends the Token Before It, and a Guess Is Nobody.
    let again = server.sign_in_app();
    assert_eq!(client.who_am_i(pb::WhoAmIRequest {}).await.unwrap_err().code(), tonic::Code::Unauthenticated);
    assert!(accounts(&url, &again).who_am_i(pb::WhoAmIRequest {}).await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_owner_code_signs_back_in_and_signs_out_the_lost_devices() {
    let data = tempfile::tempdir().unwrap();
    let config = |code: &str, admins: &[String]| Config {
        owner_code: Some(code.into()),
        admins: admins.to_vec(),
        ..Config::local(data.path())
    };
    let refused = |url: String, code: &'static str| async move {
        let request = pb::RedeemCodeRequest {
            code: code.into(),
            device_name: "Other".into(),
            name: String::new(),
        };
        accounts(&url, "").redeem_code(request).await.is_err()
    };

    // The First Code Makes the Owner, Who Invites Ana.
    let (running, code) = start_with(config("first-owner-code-1", &[])).await;
    assert_eq!(code.as_deref(), Some("first-owner-code-1"));
    let owner = redeem(&running.url, "first-owner-code-1", "Lost Laptop").await;
    let id = owner.account.as_ref().unwrap().id.clone();
    let mut client = accounts(&running.url, &owner.token);
    client.create_graph(pb::CreateGraphRequest { name: "Notes".into(), id: String::new() }).await.unwrap();
    let invite = client.create_invite(pb::CreateInviteRequest::default()).await.unwrap().into_inner().code.unwrap();
    let ana = redeem(&running.url, &invite.code, "Ana's PC").await;
    let ana_id = ana.account.as_ref().unwrap().id.clone();
    running.stop().await;

    // Left in the Settings, the Used Code Does Nothing. Listed, Ana Is an Admin.
    let (running, code) = start_with(config("first-owner-code-1", std::slice::from_ref(&ana_id))).await;
    assert_eq!(code, None);
    assert!(refused(running.url.clone(), "first-owner-code-1").await);
    assert!(accounts(&running.url, &owner.token).who_am_i(pb::WhoAmIRequest {}).await.is_ok());
    assert!(accounts(&running.url, &ana.token).create_invite(pb::CreateInviteRequest::default()).await.is_ok());
    running.stop().await;

    // A New Code Signs Back In to the Same Account, Once; No Longer Listed, Ana Is a Member Again.
    let (running, _) = start_with(config("second-owner-code-2", &[])).await;
    assert!(accounts(&running.url, &owner.token).who_am_i(pb::WhoAmIRequest {}).await.is_ok(), "nothing changes until it is used");
    let back = redeem(&running.url, "SECOND OWNER CODE 2", "New Laptop").await;
    assert_eq!(back.account.as_ref().unwrap().id, id);
    let graphs = accounts(&running.url, &back.token).list_graphs(pb::ListGraphsRequest::default()).await.unwrap().into_inner().graphs;
    assert_eq!(graphs.iter().map(|graph| graph.name.as_str()).collect::<Vec<_>>(), ["Notes"]);
    assert!(accounts(&running.url, &owner.token).who_am_i(pb::WhoAmIRequest {}).await.is_err(), "the lost laptop is out");
    assert!(refused(running.url.clone(), "second-owner-code-2").await);
    assert!(accounts(&running.url, &ana.token).who_am_i(pb::WhoAmIRequest {}).await.is_ok());
    assert!(accounts(&running.url, &ana.token).create_invite(pb::CreateInviteRequest::default()).await.is_err());
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_owner_makes_admins_and_the_settings_have_the_last_word() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let owner = redeem(&running.url, &setup, "Laptop").await;
    assert!(owner.account.as_ref().unwrap().owner);
    let owner_id = owner.account.as_ref().unwrap().id.clone();
    let mut client = accounts(&running.url, &owner.token);
    let invite = client.create_invite(pb::CreateInviteRequest::default()).await.unwrap().into_inner().code.unwrap();
    let ana = redeem(&running.url, &invite.code, "Ana's PC").await;
    let ana_id = ana.account.as_ref().unwrap().id.clone();
    let set = |account: &str, operator| pb::SetOperatorRequest { account: account.into(), operator };

    assert!(accounts(&running.url, &ana.token).set_operator(set(&ana_id, true)).await.is_err(), "nobody promotes themselves");
    client.set_operator(set(&ana_id, true)).await.unwrap();
    let mut ana_client = accounts(&running.url, &ana.token);
    let me = ana_client.who_am_i(pb::WhoAmIRequest {}).await.unwrap().into_inner().account.unwrap();
    assert!(me.operator && !me.owner);
    assert!(ana_client.set_operator(set(&owner_id, false)).await.is_err(), "an admin is not the owner");
    assert!(client.set_operator(set(&owner_id, false)).await.is_err(), "the owner stays an admin");
    assert!(client.set_operator(set("nobody", true)).await.is_err());
    client.set_operator(set(&ana_id, false)).await.unwrap();
    assert!(ana_client.create_invite(pb::CreateInviteRequest::default()).await.is_err());
    running.stop().await;

    let config = Config {
        admins: vec![ana_id.clone()],
        ..Config::local(data.path())
    };
    let (running, _) = start_with(config).await;
    let refused = accounts(&running.url, &owner.token).set_operator(set(&ana_id, false)).await.unwrap_err();
    assert!(refused.message().contains("KASTALIA_ADMINS"));
    running.stop().await;
}

#[tokio::test]
async fn a_server_that_keeps_graphs_encrypted_says_why_it_cannot_export() {
    use kastalia_protocol::graph::v1::{ExportPagesRequest, graph_service_client::GraphServiceClient};
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let owner = redeem(&running.url, &setup, "Laptop").await;
    let export = async |token: &str| {
        let (transport, origin) = server_transport(&ServerAddress {
            url: running.url.clone(),
            token: token.to_owned(),
        })
        .unwrap();
        GraphServiceClient::with_origin(transport, origin).export_pages(ExportPagesRequest::default()).await.map(|_| ()).unwrap_err()
    };
    let refused = export(&owner.token).await;
    assert_eq!(refused.code(), tonic::Code::FailedPrecondition);
    assert!(refused.message().contains("no key to read them"), "{}", refused.message());
    assert_eq!(export("wrong").await.code(), tonic::Code::Unauthenticated);
    running.stop().await;
}

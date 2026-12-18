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
use std::path::Path;
use std::time::{Duration, Instant};

// Third Party Imports
use kastalia_protocol::server::v1::{self as pb, account_service_client::AccountServiceClient};
use kastalia_transport::web::{ServerAddress, Transport, server_transport};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

// Local Imports
use kastalia_engine::model::{NodeId, Position};
use kastalia_engine::sync::{Replica, ReplicaOptions, Role, Status, Upstream, join_server};
use kastalia_engine::{Access, Graph, Host, Outcome};
use kastalia_server::{Config, Server};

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
    let config = Config::local(data);
    let server = tokio::task::spawn_blocking(move || Server::open(config)).await.unwrap().unwrap();
    let code = server.setup_code().unwrap().expect("a new server has no operator");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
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

/// Joins `graph` as the device holding `token` into `folder` and starts following it.
async fn follow(url: &str, token: &str, graph: NodeId, folder: &Path) -> (Host, Replica) {
    let server = ServerAddress {
        url: url.to_owned(),
        token: token.to_owned(),
    };
    let joined = join_server(&server, graph, folder).await.unwrap();
    assert_eq!(joined.role, Role::Owner);
    let path = folder.to_owned();
    let host = tokio::task::spawn_blocking(move || Host::spawn(Graph::open(path).unwrap()).unwrap().0).await.unwrap();
    let replica = Replica::start(
        host.clone(),
        ReplicaOptions {
            graph,
            upstream: Upstream::Server(server),
            database: joined.database,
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
    let refused = join_server(&ana_server, id, &tempfile::tempdir().unwrap().path().join("Notes")).await;
    assert!(refused.is_err(), "another account cannot join the graph");
    let nobody = ServerAddress { url: url.clone(), token: String::new() };
    assert!(join_server(&nobody, id, &tempfile::tempdir().unwrap().path().join("Notes")).await.is_err());

    // A Device Signs In by Showing a Code the Laptop Approves.
    let mut tablet = accounts(&url, "");
    let begun = tablet.begin_sign_in(pb::BeginSignInRequest { device_name: "Tablet".into() }).await.unwrap().into_inner();
    let waiting = tablet.complete_sign_in(pb::CompleteSignInRequest { request: begun.request.clone() }).await.unwrap().into_inner();
    assert_eq!(waiting.state, pb::SignInState::Pending as i32);
    let approved = client
        .approve_sign_in(pb::ApproveSignInRequest {
            user_code: begun.user_code.clone(),
            approve: true,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(approved.device_name, "Tablet");
    let done = tablet.complete_sign_in(pb::CompleteSignInRequest { request: begun.request.clone() }).await.unwrap().into_inner();
    assert_eq!(done.state, pb::SignInState::Approved as i32);
    let tablet_token = done.signed_in.unwrap().token;
    let twice = tablet.complete_sign_in(pb::CompleteSignInRequest { request: begun.request }).await.unwrap().into_inner();
    assert_eq!(twice.state, pb::SignInState::Expired as i32, "an approval is collected once");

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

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
use std::sync::Arc;
use std::time::{Duration, Instant};

// Third Party Imports
use kastalia_protocol::server::v2::{self as pb, account_service_client::AccountServiceClient};
use kastalia_transport::web::{ServerAddress, Transport, server_transport};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

// Local Imports
use kastalia_crypto::link::LinkSecret;
use kastalia_crypto::phrase::RecoveryPhrase;
use kastalia_engine::model::{NodeId, Position};
use kastalia_engine::sync::account::{self, SignedIn};
use kastalia_engine::sync::sharing::{self, Change, Invitation, NewLink, Pins};
use kastalia_engine::sync::{
    Identity, Replica, ReplicaOptions, Role, ServerGraph, Status, follow_state, graphs_on, join_server, publishable_at, put_online,
    set_follow_state,
};
use kastalia_engine::{Access, Graph, Host, Outcome};
use kastalia_server::{Config, LOCAL_OWNER, OWN_DEVICE, Server};
use kastalia_storage::control::Keys;

mod keys;
mod login;
mod machines;
mod relay;

/* === Structs === */

struct Running {
    url: String,
    stop: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

/// A device signed in to a server.
#[derive(Clone)]
struct User {
    server: ServerAddress,
    identity: Arc<Identity>,
    account: pb::Account,
}

/* === Implementations === */

impl User {
    fn new(url: &str, signed_in: SignedIn) -> Self {
        Self {
            server: ServerAddress {
                url: url.to_owned(),
                token: signed_in.token,
            },
            identity: Arc::new(signed_in.identity),
            account: signed_in.account,
        }
    }

    /// The same device calling the server at `url`, such as after a restart.
    fn at(&self, url: &str) -> Self {
        let mut moved = self.clone();
        moved.server.url = url.to_owned();
        moved
    }

    fn client(&self) -> AccountServiceClient<Transport> {
        accounts(&self.server.url, &self.server.token)
    }

    /// A new graph called `name` on the server, which this account owns.
    async fn graph(&self, name: &str) -> NodeId {
        let id = NodeId::generate();
        self.publish(id, name).await;
        id
    }

    async fn publish(&self, id: NodeId, name: &str) {
        let me = self.identity.profile(&self.account).name;
        sharing::publish(&self.server, &self.identity, &id.to_string(), name, &me).await.unwrap();
    }

    async fn graphs(&self) -> Vec<ServerGraph> {
        graphs_on(&self.server, &self.identity).await.unwrap()
    }

    /// The names and roles of the graphs this account is on.
    async fn listed(&self) -> Vec<(String, Role)> {
        self.graphs().await.into_iter().map(|graph| (graph.name, graph.role)).collect()
    }

    /// A share link to `graph` that `uses` people may join with.
    async fn share(&self, graph: NodeId, role: Role, uses: Option<u32>) -> LinkSecret {
        let secret = LinkSecret::generate(self.identity.keys.account).unwrap();
        let link = NewLink {
            secret: secret.clone(),
            role,
            expires_at: kastalia_server::now() + 60_000,
            uses,
        };
        self.change(
            graph,
            Change {
                new_link: Some(link),
                ..Change::default()
            },
        )
        .await
        .unwrap();
        secret
    }

    async fn change(&self, graph: NodeId, change: Change) -> kastalia_engine::Result<usize> {
        sharing::change(&self.server, &self.identity, &graph.to_string(), &Pins::new(), &change).await
    }

    /// The names and roles of everyone on `graph`, as this device checked them.
    async fn people(&self, graph: NodeId) -> Vec<(String, Role)> {
        let shared = sharing::read(&self.server, &self.identity, &graph.to_string(), None, &[]).await.unwrap();
        shared.people.into_iter().map(|person| (person.name, person.role)).collect()
    }

    /// Another device of the account, called `name`: it shows a code, which is typed here.
    async fn add_device(&self, name: &str) -> User {
        let nobody = ServerAddress {
            url: self.server.url.clone(),
            token: String::new(),
        };
        let shown = account::show_code(&nobody).await.unwrap();
        let code = shown.text();
        let waiting = tokio::spawn({
            let name = name.to_owned();
            async move { shown.wait(&name).await }
        });
        let asking = account::approve(&self.server, &code.to_lowercase()).await.unwrap();
        assert_eq!(asking.name, name);
        asking.add(&self.identity).await.unwrap();
        User::new(&self.server.url, waiting.await.unwrap().unwrap().expect("the code was right"))
    }
}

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

fn nobody(url: &str) -> ServerAddress {
    ServerAddress {
        url: url.to_owned(),
        token: String::new(),
    }
}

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
        server.offer_takeover().unwrap();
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

/// Makes an account for `name` with a setup code or an invite; also returns its Recovery Phrase.
async fn sign_up(url: &str, code: &str, name: &str) -> (User, RecoveryPhrase) {
    let phrase = RecoveryPhrase::generate().unwrap();
    let nobody = ServerAddress {
        url: url.to_owned(),
        token: String::new(),
    };
    let signed_in = account::create(&nobody, code, &phrase, name, &format!("{name}'s PC")).await.unwrap();
    (User::new(url, signed_in), phrase)
}

/// Makes an account for `name` with a share link, and joins its graph.
async fn sign_up_from(url: &str, link: &LinkSecret, name: &str) -> kastalia_engine::Result<User> {
    let nobody = ServerAddress {
        url: url.to_owned(),
        token: String::new(),
    };
    let invitation = Invitation::read(&nobody, link.clone()).await?;
    let phrase = RecoveryPhrase::generate().unwrap();
    let signed_in = account::create_from_link(&nobody, &invitation, Some(&phrase), name, &format!("{name}'s PC")).await?;
    Ok(User::new(url, signed_in))
}

/// Lets `name` in to the server with an invite `operator` makes.
async fn invited(operator: &User, name: &str) -> User {
    let invite = operator.client().create_invite(pb::CreateInviteRequest::default()).await.unwrap().into_inner();
    sign_up(&operator.server.url, &invite.code, name).await.0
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

/// Joins `graph` on `user`'s device into `folder` and starts following it, as its owner.
async fn follow(user: &User, graph: NodeId, folder: &Path) -> (Host, Replica) {
    follow_as(user, graph, folder, Role::Owner).await
}

/// Joins `graph` on `user`'s device, which has `role` on it, and starts following it.
async fn follow_as(user: &User, graph: NodeId, folder: &Path, role: Role) -> (Host, Replica) {
    let joined = join_server(&user.server, graph, folder, Some(Arc::clone(&user.identity))).await.unwrap();
    assert_eq!(joined.role, role);
    let path = folder.to_owned();
    let host = tokio::task::spawn_blocking(move || Host::spawn(Graph::open(path).unwrap()).unwrap().0).await.unwrap();
    let options = ReplicaOptions {
        check_interval: Some(Duration::from_secs(1)),
        graph,
        server: user.server.clone(),
        database: joined.database,
        link: joined.link,
        sources: vec![],
        identity: Some(Arc::clone(&user.identity)),
    };
    let replica = Replica::start(host.clone(), options, &joined.host_name);
    let status = replica.status();
    eventually("the replica to come online", || {
        let online = matches!(*status.borrow(), Status::Online { .. });
        async move { online }
    })
    .await;
    (host, replica)
}

/// The person whose device runs `server`, which answers at `url`.
async fn at_home(server: &Server, url: &str) -> User {
    let nobody = ServerAddress {
        url: url.to_owned(),
        token: String::new(),
    };
    let id = account::server_info(&nobody).await.unwrap().id;
    let identity = Identity::of_this_device(&id, LOCAL_OWNER, OWN_DEVICE).unwrap();
    let profile = identity.sealed_profile("Dana").unwrap();
    let keys = Keys {
        account: identity.account.public().to_bytes(),
        phrase: None,
        profile: profile.clone(),
    };
    let account = server.set_owner_keys(&keys).unwrap();
    User {
        server: ServerAddress {
            url: url.to_owned(),
            token: server.sign_in_app(),
        },
        identity: Arc::new(identity),
        account: pb::Account {
            id: account.id,
            sealed_profile: profile,
            ..pb::Account::default()
        },
    }
}

/// Whether the page `page` arrives in `host`'s graph.
async fn arrives(what: &str, host: &Host, page: NodeId) {
    eventually(what, || {
        let host = host.clone();
        async move { on(&host, move |graph| graph.tree(page).is_ok()).await }
    })
    .await;
}

/// Waits until `block` reads `text` in `host`'s graph.
async fn reads(host: &Host, block: NodeId, text: &'static str) {
    eventually(text, || {
        let host = host.clone();
        async move { on(&host, move |graph| graph.block(block).map(|block| block.content)).await.as_deref() == Some(text) }
    })
    .await;
}

/* === Tests === */

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_owner_syncs_a_graph_between_two_devices_and_others_cannot_see_it() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let nobody = ServerAddress { url: url.clone(), token: String::new() };

    // The Setup Code Makes the Owner, and Then Stops Working.
    let info = account::server_info(&nobody).await.unwrap();
    assert_eq!((info.label.as_str(), info.device), ("Test Server", false));
    assert_eq!(account::check_code(&nobody, &setup).await.unwrap(), pb::CodeKind::Setup);
    let (owner, _) = sign_up(&url, &setup.to_lowercase(), "Dana").await;
    assert!(owner.account.operator && owner.account.owner);
    assert_eq!(owner.identity.profile(&owner.account).name, "Dana");
    let phrase = RecoveryPhrase::generate().unwrap();
    assert!(account::create(&nobody, &setup, &phrase, "Other", "Other").await.is_err(), "a setup code works once");

    // They Create a Graph and Follow It From the Laptop.
    let id = owner.graph("Notes").await;
    let laptop_folder = tempfile::tempdir().unwrap();
    let (laptop, laptop_sync) = follow(&owner, id, &laptop_folder.path().join("Notes")).await;
    let page = on(&laptop, |graph| graph.create_page("Plans", &["from the laptop".into()]).unwrap()).await;

    // A Second Device Is Added With a Code, Joins and Sees the Page; Its Edit Reaches the Laptop.
    let phone = owner.add_device("Phone").await;
    assert_eq!(phone.account.id, owner.account.id);
    assert_eq!(phone.identity.account.public(), owner.identity.account.public());
    let phone_folder = tempfile::tempdir().unwrap();
    let (phone_graph, phone_sync) = follow(&phone, id, &phone_folder.path().join("Notes")).await;
    arrives("the laptop's page on the phone", &phone_graph, page).await;
    let block = on(&phone_graph, move |graph| graph.insert_block(page, Position::Last, "from the phone").unwrap()).await;
    reads(&laptop, block, "from the phone").await;

    // Someone Invited Gets Their Own Account and Cannot Reach the Owner's Graph.
    let ana = invited(&owner, "Ana").await;
    assert!(ana.graphs().await.is_empty());
    assert!(ana.client().create_invite(pb::CreateInviteRequest::default()).await.is_err(), "members cannot invite");
    let elsewhere = tempfile::tempdir().unwrap();
    let refused = join_server(&ana.server, id, &elsewhere.path().join("Notes"), Some(Arc::clone(&ana.identity))).await;
    assert!(refused.is_err(), "another account cannot join the graph");
    assert!(join_server(&nobody, id, &elsewhere.path().join("Notes"), None).await.is_err());

    // Revoking the Phone Stops Its Token.
    let devices = account::devices(&owner.server, &owner.identity).await.unwrap();
    let mut names: Vec<_> = devices.iter().map(|device| (device.name.as_str(), device.current)).collect();
    names.sort_unstable();
    assert_eq!(names, [("Dana's PC", true), ("Phone", false)]);
    owner.client().revoke_device(pb::RevokeDeviceRequest { id: phone.identity.device.clone() }).await.unwrap();
    assert!(phone.client().who_am_i(pb::WhoAmIRequest {}).await.is_err());

    // The Graph Survives a Restart; Deleting It Takes It Away.
    drop((laptop_sync, phone_sync));
    running.stop().await;
    let (running, code) = start_with(Config::local(data.path())).await;
    assert_eq!(code, None, "an owner exists");
    let owner = owner.at(&running.url);
    assert_eq!(owner.listed().await, [("Notes".to_owned(), Role::Owner)]);
    let again = tempfile::tempdir().unwrap();
    let rejoined = join_server(&owner.server, id, &again.path().join("Notes"), Some(Arc::clone(&owner.identity))).await.unwrap();
    assert_eq!(rejoined.graph_name, "Notes");
    let path = rejoined.database.clone();
    let check = tokio::task::spawn_blocking(move || Host::spawn(Graph::open(path).unwrap()).unwrap().0).await.unwrap();
    assert_eq!(on(&check, move |graph| graph.block(block).map(|block| block.content)).await.as_deref(), Some("from the phone"));
    owner.client().delete_graph(pb::DeleteGraphRequest { id: id.to_string() }).await.unwrap();
    assert!(owner.graphs().await.is_empty());
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_local_graph_published_to_a_server_keeps_its_id_and_uploads_its_pages() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let (owner, _) = sign_up(&running.url, &setup, "Dana").await;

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
    owner.publish(id, "Plans").await;
    assert_eq!(owner.graphs().await[0].id, id.to_string(), "the server keeps the local graph's id");
    let values = follow_state(&owner.server, id).await.unwrap();
    let (target, url) = (database.clone(), owner.server.url.clone());
    let link = tokio::task::spawn_blocking(move || set_follow_state(&target, &url, &values)).await.unwrap().unwrap();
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
            server: owner.server.clone(),
            database: database.clone(),
            identity: Some(Arc::clone(&owner.identity)),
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
    let (phone_graph, _phone_sync) = follow(&owner, id, &phone.path().join("Plans")).await;
    arrives("the offline page on the phone", &phone_graph, page).await;
    drop(replica);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn long_lists_come_in_pages() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let (owner, _) = sign_up(&running.url, &setup, "Dana").await;
    let mut made = Vec::new();
    for name in ["Delta", "Alpha", "Charlie", "Bravo", "Alpha"] {
        made.push(owner.graph(name).await.to_string());
    }
    let mut client = owner.client();
    let (mut ids, mut page_token, mut pages) = (Vec::new(), String::new(), 0);
    loop {
        let page = client.list_graphs(pb::ListGraphsRequest { page_size: 2, page_token }).await.unwrap().into_inner();
        assert!(page.graphs.len() <= 2);
        ids.extend(page.graphs.into_iter().map(|graph| graph.id));
        pages += 1;
        if page.next_page_token.is_empty() {
            break;
        }
        page_token = page.next_page_token;
    }
    ids.sort();
    made.sort();
    assert_eq!((ids, pages), (made, 3));
    let bad = client.list_graphs(pb::ListGraphsRequest { page_size: 0, page_token: "zz".into() }).await.unwrap_err();
    assert_eq!(bad.code(), tonic::Code::InvalidArgument);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sign_in_database_fault_is_unavailable_not_signed_out() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let (owner, _) = sign_up(&running.url, &setup, "Dana").await;
    let mut client = owner.client();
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
    let (owner, _) = sign_up(&running.url, &setup, "Dana").await;
    let mut client = owner.client();
    let id = owner.graph("Notes").await;
    let folder = tempfile::tempdir().unwrap();
    let (_laptop, laptop_sync) = follow(&owner, id, &folder.path().join("Notes")).await;

    // The Laptop's Live Stream Still Holds the Graph, Yet the Call Answers Straight Away.
    let started = Instant::now();
    client.delete_graph(pb::DeleteGraphRequest { id: id.to_string() }).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(2), "deleting took {:?}", started.elapsed());
    assert!(owner.graphs().await.is_empty());
    let missing = client.delete_graph(pb::DeleteGraphRequest { id: id.to_string() }).await.unwrap_err();
    assert_eq!(missing.code(), tonic::Code::NotFound);

    // Once Nothing Follows It, Its Folder Moves to the Deleted Folder.
    drop(laptop_sync);
    let hosted = data.path().join("graphs").join(id.to_string());
    eventually("the deleted graph's folder to move aside", || {
        let gone = !hosted.exists();
        async move { gone }
    })
    .await;
    let moved: Vec<_> = std::fs::read_dir(data.path().join("deleted")).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(moved.len(), 1);
    assert!(moved[0].to_string_lossy().starts_with(&id.to_string()));
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_drops_half_made_graphs_and_moves_deleted_ones_aside() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let (owner, _) = sign_up(&running.url, &setup, "Dana").await;
    let id = owner.graph("Notes").await;
    running.stop().await;

    // A Crash Left a Graph Half Made and a Deleted Graph's Folder in Place. Beside Them Is a Folder
    // the Server Does Not Own, Such as One of the App's Graphs.
    let graphs = data.path().join("graphs");
    std::fs::create_dir_all(graphs.join(".new-interrupted")).unwrap();
    std::fs::create_dir_all(graphs.join("Someone Else's")).unwrap();
    let control = rusqlite::Connection::open(data.path().join("control.db")).unwrap();
    control.execute("UPDATE graphs SET deleted_at = 1 WHERE id = ?1", [&id.to_string()]).unwrap();
    drop(control);
    let config = Config::local(data.path());
    let reopened = tokio::task::spawn_blocking(move || Server::open(config)).await.unwrap().unwrap();
    let mut left: Vec<_> = std::fs::read_dir(&graphs).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["Someone Else's"]);
    let moved: Vec<_> =
        std::fs::read_dir(data.path().join("deleted")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(moved.len(), 1);
    assert!(moved[0].starts_with(&id.to_string()));
    reopened.stop_serving();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_link_lets_someone_open_one_graph_with_its_role() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (owner, _) = sign_up(&url, &setup, "Dana").await;
    let id = owner.graph("Notes").await;
    let diary = owner.graph("Diary").await;
    let laptop_folder = tempfile::tempdir().unwrap();
    let (laptop, _laptop_sync) = follow(&owner, id, &laptop_folder.path().join("Notes")).await;
    let page = on(&laptop, |graph| graph.create_page("Plans", &["from the owner".into()]).unwrap()).await;

    // Sam Has No Account Here: the Link Says What It Opens, Makes One and Signs Sam In.
    let link = owner.share(id, Role::Editor, Some(1)).await;
    let invitation = Invitation::read(&ServerAddress { url: url.clone(), token: String::new() }, link.clone()).await.unwrap();
    assert_eq!((invitation.name.as_str(), invitation.from.as_str(), invitation.role), ("Notes", "Dana", Role::Editor));
    let sam = sign_up_from(&url, &link, "Sam").await.unwrap();
    assert!(sign_up_from(&url, &link, "Kim").await.is_err(), "a single-use link is spent");
    assert_eq!(sam.listed().await, [("Notes".to_owned(), Role::Editor)]);
    let change = Change { rekey: true, ..Change::default() };
    assert!(sam.change(id, change).await.is_err(), "only the owner decides who may open it");

    // Sam Follows the Graph and Edits It; the Owner Sees the Edit, and Takes Sam in on the List.
    let sam_folder = tempfile::tempdir().unwrap();
    let (sam_graph, _sam_sync) = follow_as(&sam, id, &sam_folder.path().join("Notes"), Role::Editor).await;
    arrives("the owner's page for Sam", &sam_graph, page).await;
    let block = on(&sam_graph, move |graph| graph.insert_block(page, Position::Last, "from Sam").unwrap()).await;
    reads(&laptop, block, "from Sam").await;
    eventually("the owner's device to sign a list with Sam on it", || async {
        let shared = sharing::read(&owner.server, &owner.identity, &id.to_string(), None, &[]).await.unwrap();
        shared.list.member(&sam.account.id).is_some()
    })
    .await;
    assert_eq!(sam.people(id).await, [("Dana".to_owned(), Role::Owner), ("Sam".to_owned(), Role::Editor)]);

    // Ana, Signed In Already, Opens a Viewer Link With the Account She Has.
    let ana = invited(&owner, "Ana").await;
    let link = owner.share(id, Role::Viewer, None).await;
    let invitation = Invitation::read(&ana.server, link.clone()).await.unwrap();
    invitation.accept(&ana.server, &ana.identity, "Ana").await.unwrap();
    assert_eq!(ana.listed().await, [("Notes".to_owned(), Role::Viewer)]);
    let ana_folder = tempfile::tempdir().unwrap();
    let (_ana_graph, _ana_sync) = follow_as(&ana, id, &ana_folder.path().join("Notes"), Role::Viewer).await;
    let (transport, origin) = server_transport(&ana.server).unwrap();
    let mut ana_sync = kastalia_protocol::sync::v1::sync_service_client::SyncServiceClient::with_origin(transport, origin);
    let push = kastalia_protocol::sync::v1::PushRequest { graph: id.to_string(), ops: Vec::new() };
    assert_eq!(ana_sync.push(push).await.unwrap_err().code(), tonic::Code::PermissionDenied, "a viewer cannot push");

    // The Owner Makes Ana an Editor, Then Ends the Open Link: Nobody Else Gets In With It.
    let change = Change {
        roles: vec![(ana.account.id.clone(), Role::Editor)],
        end_links: vec![link.id()],
        ..Change::default()
    };
    owner.change(id, change).await.unwrap();
    assert_eq!(ana.listed().await, [("Notes".to_owned(), Role::Editor)]);
    assert!(sign_up_from(&url, &link, "Kim").await.is_err());

    // Taken Off One Graph, Sam Can No Longer Reach It; Taken Off All, Ana Is on None.
    owner
        .change(
            id,
            Change {
                remove: vec![sam.account.id.clone()],
                ..Change::default()
            },
        )
        .await
        .unwrap();
    assert!(sam.graphs().await.is_empty());
    let elsewhere = tempfile::tempdir().unwrap();
    assert!(join_server(&sam.server, id, &elsewhere.path().join("Notes"), Some(Arc::clone(&sam.identity))).await.is_err());
    let link = owner.share(diary, Role::Viewer, Some(1)).await;
    Invitation::read(&ana.server, link).await.unwrap().accept(&ana.server, &ana.identity, "Ana").await.unwrap();
    assert_eq!(ana.graphs().await.len(), 2);
    sharing::remove_person(&owner.server, &owner.identity, &Pins::new(), &ana.account.id).await.unwrap();
    assert!(ana.graphs().await.is_empty());
    assert_eq!(owner.people(id).await, [("Dana".to_owned(), Role::Owner)]);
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
    assert_eq!(info.label, "Test Server");
    let url = web::tunnel_url(&host.addr());
    let (far, _) = sign_up(&url, &setup, "Far Away").await;
    let me = client(&far.server.token).who_am_i(pb::WhoAmIRequest {}).await.unwrap().into_inner();
    assert_eq!(me.device, far.identity.device);
    assert_eq!(client("nope").who_am_i(pb::WhoAmIRequest {}).await.unwrap_err().code(), tonic::Code::Unauthenticated);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_graph_shared_from_the_apps_server_syncs_through_a_tunnel_with_a_share_link() {
    use kastalia_transport::{Options, Peer, SecretKey, web};

    // A Graph an Older Version of the App Shared From Its Own Database.
    let library = tempfile::tempdir().unwrap();
    let folder = library.path().join("Notes");
    let (database, id, page) = tokio::task::spawn_blocking(move || {
        let mut graph = Graph::create(&folder).unwrap();
        let page = graph.create_page("Plans", &["from the host".into()]).unwrap();
        let made = (graph.path().unwrap().to_owned(), graph.id(), page);
        graph.close().unwrap();
        let shared = "INSERT INTO sync_state(key,value) VALUES('role','host')";
        rusqlite::Connection::open(&made.0).unwrap().execute(shared, []).unwrap();
        made
    })
    .await
    .unwrap();

    // The App Puts It on Its Own Server and Follows It There, As on Any Other.
    let data = tempfile::tempdir().unwrap();
    let config = Config {
        open_graphs: false,
        ..Config::local(data.path())
    };
    let server = tokio::task::spawn_blocking(move || Server::open(config)).await.unwrap().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = format!("http://{}", listener.local_addr().unwrap());
    let serving = server.clone();
    tokio::spawn(async move { serving.serve_on(listener, std::future::pending()).await.unwrap() });
    let owner = at_home(&server, &local).await;
    assert!(!server.open_graph(id).unwrap(), "the server does not have it yet");
    let state = put_online(&owner.server, &owner.identity, id, "Notes", "Dana").await.unwrap();
    let path = database.clone();
    let (host, link) = tokio::task::spawn_blocking(move || {
        let mut graph = Graph::open(path).unwrap();
        let workspace = graph.workspace_mut().unwrap();
        let link = state.install_here(workspace.store_mut()).unwrap();
        assert!(!workspace.store().was_shared_here().unwrap());
        // The List of Servers Says Nothing About This Link, Which Stays.
        workspace.store_mut().reconcile_links(&[]).unwrap();
        assert!(workspace.store().is_shared_here().unwrap());
        (Host::spawn(graph).unwrap().0, link)
    })
    .await
    .unwrap();
    assert!(publishable_at(&database).is_err(), "it is shared from here already");
    let options = ReplicaOptions {
        check_interval: Some(Duration::from_secs(1)),
        graph: id,
        server: owner.server.clone(),
        database,
        link,
        sources: vec![],
        identity: Some(Arc::clone(&owner.identity)),
    };
    let _sync = Replica::start(host.clone(), options, "This Device");
    let link = owner.share(id, Role::Editor, Some(1)).await;

    // Through the Tunnel, the Link Signs Ana In, and She Follows and Edits the Graph.
    let tunnel = Peer::bind(SecretKey::generate(), &Options::local()).await.unwrap();
    let _serving = tunnel.serve(tonic::service::Routes::from(server.router()));
    let url = web::tunnel_url(&tunnel.addr());
    let ana = sign_up_from(&url, &link, "Ana").await.unwrap();
    let ana_folder = tempfile::tempdir().unwrap();
    let (ana_graph, _ana_sync) = follow_as(&ana, id, &ana_folder.path().join("Notes"), Role::Editor).await;
    arrives("the host's page at Ana's", &ana_graph, page).await;
    let block = on(&ana_graph, move |graph| graph.insert_block(page, Position::Last, "from Ana").unwrap()).await;
    reads(&host, block, "from Ana").await;
    let shared_graph = sharing::settle(&owner.server, &owner.identity, &id.to_string(), None, &[]).await.unwrap();
    assert_eq!(shared_graph.names()[&ana.account.id], "Ana");

    // Closed, Nobody Reaches It. Opened Again, It Is Shared With the Same People.
    server.close_graph(id);
    let elsewhere = tempfile::tempdir().unwrap();
    let folder = elsewhere.path().join("Notes");
    assert!(join_server(&ana.server, id, &folder, Some(Arc::clone(&ana.identity))).await.is_err(), "the app has it closed");
    assert!(server.open_graph(id).unwrap());
    put_online(&owner.server, &owner.identity, id, "Notes", "Dana").await.unwrap();
    let joined = join_server(&ana.server, id, &folder, Some(Arc::clone(&ana.identity))).await.unwrap();
    assert_eq!((joined.graph_name.as_str(), joined.role), ("Notes", Role::Editor));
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
    let owner = at_home(&server, &url).await;
    let mut client = owner.client();
    let me = client.who_am_i(pb::WhoAmIRequest {}).await.unwrap().into_inner().account.unwrap();
    assert!(me.owner && me.id == owner.identity.id);
    assert!(client.list_devices(pb::ListDevicesRequest::default()).await.unwrap().into_inner().devices.is_empty());
    assert!(client.create_invite(pb::CreateInviteRequest::default()).await.is_err(), "people come in through share links only");
    let nobody = ServerAddress { url: url.clone(), token: String::new() };
    assert!(account::server_info(&nobody).await.unwrap().device);

    // Signing In Again Ends the Token Before It, and a Guess Is Nobody.
    let again = server.sign_in_app();
    assert_eq!(client.who_am_i(pb::WhoAmIRequest {}).await.unwrap_err().code(), tonic::Code::Unauthenticated);
    assert!(accounts(&url, &again).who_am_i(pb::WhoAmIRequest {}).await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_owner_code_makes_a_new_owner_when_the_first_is_lost() {
    let data = tempfile::tempdir().unwrap();
    let config = |code: &str, admins: &[String]| Config {
        owner_code: Some(code.into()),
        admins: admins.to_vec(),
        ..Config::local(data.path())
    };
    let works = |url: String, code: &'static str| async move {
        account::check_code(&ServerAddress { url, token: String::new() }, code).await.is_ok()
    };

    // The First Code Makes the Owner, Who Invites Ana.
    let (running, code) = start_with(config("first-owner-code-1", &[])).await;
    assert_eq!(code.as_deref(), Some("first-owner-code-1"));
    let (owner, phrase) = sign_up(&running.url, "first-owner-code-1", "Dana").await;
    let ana = invited(&owner, "Ana").await;
    running.stop().await;

    // Left in the Settings, the Used Code Does Nothing. Listed, Ana Is an Admin.
    let (running, code) = start_with(config("first-owner-code-1", std::slice::from_ref(&ana.account.id))).await;
    assert_eq!(code, None);
    assert!(!works(running.url.clone(), "first-owner-code-1").await);
    let ana = ana.at(&running.url);
    assert!(ana.client().create_invite(pb::CreateInviteRequest::default()).await.is_ok());
    running.stop().await;

    // A New Code Makes a New Owner, Once. The Old One Is Signed Out and Can Come Back With
    // Its Phrase, but Decides Nothing Any More.
    let (running, _) = start_with(config("second-owner-code-2", &[])).await;
    let old = owner.at(&running.url);
    let me = |user: User| async move { user.client().who_am_i(pb::WhoAmIRequest {}).await.unwrap().into_inner().account.unwrap() };
    assert!(me(old.clone()).await.owner, "nothing changes until it is used");
    let (new, _) = sign_up(&running.url, "SECOND OWNER CODE 2", "Dana").await;
    assert!(new.account.owner && new.account.id != old.account.id);
    assert_eq!(old.client().who_am_i(pb::WhoAmIRequest {}).await.unwrap_err().code(), tonic::Code::Unauthenticated);
    let proven = account::with_phrase(
        &ServerAddress {
            url: running.url.clone(),
            token: String::new(),
        },
        &phrase,
    )
    .await
    .unwrap();
    let back = me(User::new(&running.url, proven.finish("Dana's PC").await.unwrap())).await;
    assert!(back.id == old.account.id && !back.owner);
    assert!(!works(running.url.clone(), "second-owner-code-2").await);
    assert!(!me(ana.at(&running.url)).await.operator, "no longer listed, Ana is a member again");
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_owner_makes_admins_and_the_settings_have_the_last_word() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let (owner, _) = sign_up(&running.url, &setup, "Dana").await;
    let owner_id = owner.account.id.clone();
    let mut client = owner.client();
    let ana = invited(&owner, "Ana").await;
    let ana_id = ana.account.id.clone();
    let set = |account: &str, operator| pb::SetOperatorRequest { account: account.into(), operator };

    assert!(accounts(&running.url, &ana.server.token).set_operator(set(&ana_id, true)).await.is_err(), "nobody promotes themselves");
    client.set_operator(set(&ana_id, true)).await.unwrap();
    let mut ana_client = accounts(&running.url, &ana.server.token);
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
    let refused = accounts(&running.url, &owner.server.token).set_operator(set(&ana_id, false)).await.unwrap_err();
    assert!(refused.message().contains("KASTALIA_ADMINS"));
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_was_set_aside_goes_after_30_days_and_admins_see_what_takes_up_space() {
    const DAY: i64 = 24 * 60 * 60 * 1000;
    // Beside the Data Folder Lies What a Server That Was Moved to a New One Left Behind.
    let volume = tempfile::tempdir().unwrap();
    let data = volume.path().join("v2");
    let folder = |path: std::path::PathBuf| {
        std::fs::create_dir_all(path.join("sealed")).unwrap();
        std::fs::write(path.join("sealed/file"), [0; 1000]).unwrap();
        path
    };
    let (removed, old) = (data.join("deleted"), data.join("old"));
    let now = kastalia_server::now();
    let id = NodeId::generate();
    let due = [folder(removed.join(format!("{id}-{}", now - 30 * DAY))), folder(old.join(format!("version-6-{}", now - 31 * DAY)))];
    let kept = [
        folder(removed.join(format!("{id}-{}", now - 29 * DAY))),
        folder(old.join(format!("version-6-{}", now - 29 * DAY))),
        folder(removed.join("Keep This")),
        folder(old.join(format!("version-6-{}-keep", now - 31 * DAY))),
        folder(volume.path().join("graphs").join(id.to_string())),
        folder(volume.path().join("deleted").join(format!("{id}-{}", now - 31 * DAY))),
    ];
    let (running, setup) = start(&data).await;
    eventually("what was kept for 30 days to go", || {
        let gone = due.iter().all(|folder| !folder.exists());
        async move { gone }
    })
    .await;
    for folder in &kept {
        assert!(folder.join("sealed/file").exists(), "{} stays", folder.display());
    }

    let (owner, _) = sign_up(&running.url, &setup, "Dana").await;
    let ana = invited(&owner, "Ana").await;
    owner.graph("Notes").await;
    let storage = account::storage(&owner.server).await.unwrap().unwrap();
    assert_eq!((storage.removed, storage.old, storage.backups), (2000, 2000, 0));
    assert!(storage.graphs > 0 && storage.other > 0, "the graph's log and the account database: {storage:?}");
    assert!(account::storage(&ana.server).await.is_err(), "only admins see it");
    running.stop().await;
}

#[tokio::test]
async fn a_server_that_keeps_graphs_encrypted_says_why_it_cannot_export() {
    use kastalia_protocol::graph::v1::{ExportPagesRequest, graph_service_client::GraphServiceClient};
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let (owner, _) = sign_up(&running.url, &setup, "Dana").await;
    let export = async |token: &str| {
        let (transport, origin) = server_transport(&ServerAddress {
            url: running.url.clone(),
            token: token.to_owned(),
        })
        .unwrap();
        GraphServiceClient::with_origin(transport, origin).export_pages(ExportPagesRequest::default()).await.map(|_| ()).unwrap_err()
    };
    let refused = export(&owner.server.token).await;
    assert_eq!(refused.code(), tonic::Code::FailedPrecondition);
    assert!(refused.message().contains("no key to read them"), "{}", refused.message());
    assert_eq!(export("wrong").await.code(), tonic::Code::Unauthenticated);
    running.stop().await;
}

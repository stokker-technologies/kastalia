/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Accounts that come from a login service: a small OpenID Connect provider runs beside the server,
// and a client that follows its redirects stands in for the browser.

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

// Third Party Imports
use axum::Router;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header::AUTHORIZATION};
use axum::response::Redirect;
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Url;
use serde_json::json;
use sha2::{Digest as _, Sha256};

// Local Imports
use super::*;
use kastalia_engine::sync::account::NewAccount;
use kastalia_engine::sync::login::{self, LoggedIn};
use kastalia_protocol::sync::v1::{self as sync_pb, sync_service_client::SyncServiceClient};
use kastalia_server::login::Provider;
use kastalia_server::plans::{Free, Limits, Plan, Plans};

/* === Constants === */

const CLIENT: &str = "kastalia";
const PLANS: &str = "https://plans.example.com/";

/* === Structs === */

/// The login service, as `person` sees it: whoever opens its page is logged in.
#[derive(Default)]
struct Service {
    issuer: String,
    person: String,

    /// By person.
    plans: HashMap<String, String>,

    /// The nonce, the person and the code challenge of every code that is not redeemed yet.
    codes: HashMap<String, (String, String, String)>,

    /// The person of every refresh token that still works.
    refreshes: HashMap<String, String>,
    count: u32,
}

/// The login service and a server that takes its logins.
struct World {
    service: Arc<Mutex<Service>>,
    running: Running,
    setup: String,
    _data: tempfile::TempDir,
}

type Shared = State<Arc<Mutex<Service>>>;

/* === Implementations === */

impl Service {
    fn next(&mut self, kind: &str) -> String {
        self.count += 1;
        format!("{kind}-{}", self.count)
    }

    /// The tokens for `person`; the access token is their name.
    fn tokens(&mut self, person: &str, nonce: Option<&str>) -> String {
        let refresh = self.next("refresh");
        self.refreshes.insert(refresh.clone(), person.to_owned());
        let expires = kastalia_server::now() / 1000 + 60;
        let claims = json!({ "iss": self.issuer, "sub": person, "aud": CLIENT, "exp": expires, "nonce": nonce });
        let id_token = format!("e30.{}.", URL_SAFE_NO_PAD.encode(claims.to_string()));
        json!({ "access_token": person, "token_type": "Bearer", "id_token": id_token, "refresh_token": refresh }).to_string()
    }
}

impl World {
    async fn new(plans: Plans) -> Self {
        let service = Arc::new(Mutex::new(Service::default()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer = format!("http://{}", listener.local_addr().unwrap());
        service.lock().unwrap().issuer.clone_from(&issuer);
        let routes = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/authorize", get(authorize))
            .route("/token", post(token))
            .route("/userinfo", get(userinfo))
            .with_state(Arc::clone(&service));
        tokio::spawn(async move { axum::serve(listener, routes).await });

        let data = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = Provider {
            name: "Test Logins".into(),
            issuer,
            client_id: CLIENT.into(),
            secret: "a secret".into(),
            plans_url: Some(PLANS.into()),
            scopes: vec!["openid".into(), "offline_access".into()],
        };
        let config = Config {
            url: Some(format!("http://{}", listener.local_addr().unwrap())),
            provider: Some(provider),
            plans,
            ..Config::local(data.path())
        };
        let (running, setup) = listen(config, listener).await;
        Self {
            service,
            running,
            setup: setup.expect("a new server has no operator"),
            _data: data,
        }
    }

    fn url(&self) -> &str {
        &self.running.url
    }

    /// Changes the plan `person` has at the login service.
    fn set_plan(&self, person: &str, plan: &str) {
        self.service.lock().unwrap().plans.insert(person.to_owned(), plan.to_owned());
    }

    /// Logs `person` in through the browser, on the device that calls as `server`.
    async fn log_in(&self, server: &ServerAddress, person: &str) -> kastalia_engine::Result<LoggedIn> {
        person.clone_into(&mut self.service.lock().unwrap().person);
        let begun = login::begin(server).await?;
        let page = begun.url().to_owned();
        let browser = tokio::spawn(async move { reqwest::get(page).await.unwrap().text().await.unwrap() });
        let finished = begun.wait().await;
        let page = browser.await.unwrap();
        assert_eq!(page.contains("You Are Logged In"), finished.is_ok(), "{page}");
        finished
    }

    /// Makes an account for `person`, who has none.
    async fn join(&self, person: &str) -> User {
        self.join_with(person, false).await
    }

    async fn join_with(&self, person: &str, start_again: bool) -> User {
        let LoggedIn { login, known } = self.log_in(&nobody(self.url()), person).await.unwrap();
        assert_eq!(known, start_again);
        User::new(self.url(), self.create(&login, person, start_again).await.unwrap())
    }

    async fn create(&self, login: &str, person: &str, start_again: bool) -> kastalia_engine::Result<SignedIn> {
        let phrase = RecoveryPhrase::generate().unwrap();
        let account = NewAccount {
            login: Some(login),
            start_again,
            phrase: Some(&phrase),
            name: person,
            device: "PC",
            ..NewAccount::default()
        };
        account::create_with(&nobody(self.url()), account).await
    }
}

/* === Private Functions === */

async fn discovery(State(service): Shared) -> String {
    let issuer = service.lock().unwrap().issuer.clone();
    json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "userinfo_endpoint": format!("{issuer}/userinfo"),
    })
    .to_string()
}

/// `name=value` pairs of a query or a form.
fn pairs(text: &str) -> HashMap<String, String> {
    Url::parse(&format!("http://form/?{text}")).unwrap().query_pairs().into_owned().collect()
}

async fn authorize(State(service): Shared, RawQuery(query): RawQuery) -> Redirect {
    let asked = pairs(&query.unwrap_or_default());
    assert_eq!((asked["client_id"].as_str(), asked["code_challenge_method"].as_str()), (CLIENT, "S256"));
    assert_eq!((asked["response_type"].as_str(), asked["scope"].as_str()), ("code", "openid offline_access"));
    let mut service = service.lock().unwrap();
    let back = match service.person.clone() {
        nobody if nobody.is_empty() => [("error", "access_denied".to_owned()), ("state", asked["state"].clone())],
        person => {
            let code = service.next("code");
            service.codes.insert(code.clone(), (asked["nonce"].clone(), person, asked["code_challenge"].clone()));
            [("code", code), ("state", asked["state"].clone())]
        }
    };
    Redirect::to(Url::parse_with_params(&asked["redirect_uri"], back).unwrap().as_str())
}

async fn token(State(service): Shared, headers: HeaderMap, body: String) -> Result<String, (StatusCode, String)> {
    let basic = headers[AUTHORIZATION].to_str().unwrap().strip_prefix("Basic ").unwrap();
    let basic = base64::engine::general_purpose::STANDARD.decode(basic).unwrap();
    assert_eq!(basic, b"kastalia:a%20secret", "both halves are encoded first");
    let form = pairs(&body);
    let mut service = service.lock().unwrap();
    let refused = || (StatusCode::BAD_REQUEST, json!({ "error": "invalid_grant" }).to_string());
    match form["grant_type"].as_str() {
        "authorization_code" => {
            let (nonce, person, challenge) = service.codes.remove(&form["code"]).ok_or_else(refused)?;
            assert_eq!(URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes())), challenge);
            Ok(service.tokens(&person, Some(&nonce)))
        }
        _ => {
            let person = service.refreshes.remove(&form["refresh_token"]).ok_or_else(refused)?;
            Ok(service.tokens(&person, None))
        }
    }
}

async fn userinfo(State(service): Shared, headers: HeaderMap) -> String {
    let person = headers[AUTHORIZATION].to_str().unwrap().strip_prefix("Bearer ").unwrap();
    json!({ "sub": person, "plan": service.lock().unwrap().plans.get(person) }).to_string()
}

fn text<T: std::fmt::Debug>(result: kastalia_engine::Result<T>) -> String {
    kastalia_engine::sync::reason(result.unwrap_err())
}

/* === Tests === */

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_login_makes_one_account_and_other_devices_join_it_with_a_code() {
    let world = World::new(Plans::default()).await;
    let anyone = nobody(world.url());
    assert_eq!(account::server_info(&anyone).await.unwrap().provider, "Test Logins");

    // The Setup Code Still Makes the Owner, Who Needs No Login.
    let (owner, _) = sign_up(world.url(), &world.setup, "Dana").await;
    assert!(owner.account.owner);

    // Without a Login or a Code There Is No Account, and a Login Works for One.
    assert!(text(world.create("", "Ana", false).await).contains("Test Logins"));
    let finished = world.log_in(&anyone, "Ana").await.unwrap();
    assert!(!finished.known);
    let ana = User::new(world.url(), world.create(&finished.login, "Ana", false).await.unwrap());
    assert!(!ana.account.operator);
    assert!(world.create(&finished.login, "Ana", false).await.is_err());
    let graph = ana.graph("Notes").await;

    // The Same Person's Second Device Is Known, but Sees Nothing Before the First One Lets It In.
    let finished = world.log_in(&anyone, "Ana").await.unwrap();
    assert!(finished.known);
    assert!(text(world.create(&finished.login, "Ana", false).await).contains("already"));
    let asked = tokio::spawn({
        let server = ana.server.clone();
        async move { account::await_device(&server, false).await.unwrap() }
    });
    let shown = account::show_code_for(&anyone, &finished.login).await.unwrap();
    assert!(asked.await.unwrap(), "the first device hears of it by itself");
    let code = shown.text();
    let waiting = tokio::spawn(shown.wait("Phone"));
    account::approve(&ana.server, &code).await.unwrap().add(&ana.identity).await.unwrap();
    let phone = User::new(world.url(), waiting.await.unwrap().unwrap().unwrap());
    assert_eq!(phone.account.id, ana.account.id);
    assert_eq!(phone.graphs().await[0].id, graph.to_string());

    // A Device That Gives Up Its Code Is Not Announced Until the Code Expires.
    let finished = world.log_in(&anyone, "Ana").await.unwrap();
    let shown = account::show_code_for(&anyone, &finished.login).await.unwrap();
    assert!(account::await_device(&ana.server, false).await.unwrap());
    drop(shown);
    let started = std::time::Instant::now();
    assert!(!account::await_device(&ana.server, true).await.unwrap());
    assert!(started.elapsed() < Duration::from_secs(30), "it ends well before the code does");

    // Someone Who Turns Back at the Login Service Ends the Login.
    assert!(world.log_in(&anyone, "").await.is_err());
    let begun = login::begin(&anyone).await.unwrap();
    assert!(begun.paste("http://127.0.0.1:1/?code=made-up").await.is_err());
    assert!(text(begun.paste("made-up").await).contains("whole address"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn starting_again_keeps_the_old_account_until_it_is_taken_back() {
    let world = World::new(Plans::default()).await;
    let old = world.join("Ana").await;
    old.graph("Notes").await;
    let deleted_at = |user: &User| {
        let user = user.clone();
        async move { user.client().who_am_i(pb::WhoAmIRequest {}).await.unwrap().into_inner().account.unwrap().deleted_at }
    };
    let new = world.join_with("Ana", true).await;
    assert_ne!(new.account.id, old.account.id);
    assert!(new.graphs().await.is_empty());
    assert!(deleted_at(&old).await > kastalia_server::now() && deleted_at(&new).await == 0);

    account::restore(&old.server).await.unwrap();
    assert!(deleted_at(&old).await == 0 && deleted_at(&new).await > kastalia_server::now());
    assert!(world.log_in(&old.server, "Ana").await.unwrap().known, "the login is the old account's again");
    assert!(world.log_in(&new.server, "Ana").await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn plans_limit_what_an_account_keeps_and_follow_the_login_service() {
    let small = Limits {
        graphs: Some(1),
        storage: Some(256 << 10),
        people: Some(2),
    };
    let personal = Plan {
        label: "Personal".into(),
        limits: Limits::default(),
    };
    let world = World::new(Plans {
        free: Free { limits: small, ..Free::default() },
        paid: BTreeMap::from([("personal".to_owned(), personal)]),
    })
    .await;
    let ana = world.join("Ana").await;
    let first = ana.graph("First").await;

    // Without a Plan: One Graph, One More Person, and a Little Space.
    let publish = async |name: &str| sharing::publish(&ana.server, &ana.identity, &NodeId::generate().to_string(), name, "Ana").await;
    assert!(text(publish("Second").await).contains("1 graph"));
    let link = ana.share(first, Role::Editor, None).await;
    let invitation = async || Invitation::read(&nobody(world.url()), link.clone()).await.unwrap();
    let ben = world.join("Ben").await;
    invitation().await.accept(&ben.server, &ben.identity, "Ben").await.unwrap();
    let cleo = world.join("Cleo").await;
    assert!(text(invitation().await.accept(&cleo.server, &cleo.identity, "Cleo").await).contains("1 person"));
    let folder = tempfile::tempdir().unwrap();
    let (notes, sync) = follow(&ana, first, &folder.path().join("First")).await;
    let status = sync.status();
    let pending = |expected: bool| {
        let status = status.borrow().clone();
        async move { matches!(status, Status::Online { pending, refusal, .. } if (pending > 0) == expected && refusal.is_some() == expected) }
    };
    let long: String = (0..50_000_u32).map(|number| format!("{:08x}", number.wrapping_mul(2_654_435_761))).collect();
    let page = on(&notes, move |graph| graph.create_page("Long", &[long.into()]).unwrap()).await;
    eventually("the server to run out of room", || pending(true)).await;
    let plan = account::plan(&ana.server, false).await.unwrap();
    assert_eq!((plan.label.as_str(), plan.storage, plan.url.as_str()), ("", Some(256 << 10), PLANS));
    assert!(plan.used < 256 << 10);

    // A File That Does Not Fit Is Refused Before Any of It Is Sent, and So Is a Part That Does Not.
    let (transport, origin) = server_transport(&ana.server).unwrap();
    let mut files = SyncServiceClient::with_origin(transport, origin);
    let (graph, hash) = (first.to_string(), "ab".repeat(32));
    let begin = |size| sync_pb::BeginBlobRequest {
        graph: graph.clone(),
        hash: hash.clone(),
        size,
    };
    assert_eq!(files.begin_blob(begin(1 << 30)).await.unwrap_err().code(), tonic::Code::ResourceExhausted);
    assert_eq!(files.begin_blob(begin(9)).await.unwrap().into_inner(), sync_pb::BeginBlobResponse::default());
    let part = |offset, data: Vec<u8>| sync_pb::PutBlobPartRequest {
        graph: graph.clone(),
        hash: hash.clone(),
        size: 1 << 30,
        offset,
        data,
    };
    assert_eq!(files.put_blob_part(part(0, vec![0; 256 << 10])).await.unwrap_err().code(), tonic::Code::ResourceExhausted);
    assert_eq!(files.put_blob_part(part(0, vec![0; 9])).await.unwrap().into_inner().received, 9);
    assert_eq!(files.put_blob_part(part(20, vec![0; 9])).await.unwrap().into_inner().received, 9, "a gap is refused");
    assert_eq!(account::plan(&ana.server, false).await.unwrap().used, plan.used + 9, "what arrived so far counts");

    // With One, Everything Waiting Goes Through, Without Another Login.
    world.set_plan("Ana", "personal");
    let plan = account::plan(&ana.server, true).await.unwrap();
    assert_eq!((plan.label.as_str(), plan.storage), ("Personal", None));
    eventually("the page to be sent", || pending(false)).await;
    let ben_folder = tempfile::tempdir().unwrap();
    let (ben_notes, _ben_sync) = follow_as(&ben, first, &ben_folder.path().join("First"), Role::Editor).await;
    arrives("the page at Ben's", &ben_notes, page).await;
    publish("Second").await.unwrap();
    invitation().await.accept(&cleo.server, &cleo.identity, "Cleo").await.unwrap();

    // When It Ends, Nothing Is Lost at Once.
    world.set_plan("Ana", "");
    let plan = account::plan(&ana.server, true).await.unwrap();
    assert!(plan.label.is_empty() && plan.deleted_at > kastalia_server::now());
    assert_eq!((ana.graphs().await.len(), ana.people(first).await.len()), (2, 3));

    // A Login the Service Forgot Has to Be Made Again.
    world.service.lock().unwrap().refreshes.clear();
    assert!(account::plan(&ana.server, true).await.unwrap().login_again);
    assert!(world.log_in(&ana.server, "Dora").await.is_err(), "only as the same person");
    world.log_in(&ana.server, "Ana").await.unwrap();
    assert!(!account::plan(&ana.server, false).await.unwrap().login_again);
}

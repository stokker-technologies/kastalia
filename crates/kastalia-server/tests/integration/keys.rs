/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Who holds which keys: signing in with a Recovery Phrase or a code, losing a device, taking an
// account back, and a server that lies about members. Most of it goes through a real server; the
// lies are written straight into its database.

/* === Imports === */

// Third Party Imports
use kastalia_protocol::sync::v1::{SubscribeRequest, sync_service_client::SyncServiceClient};

// Local Imports
use super::*;
use kastalia_engine::sync::account::NewKeys;
use kastalia_engine::sync::sharing::{Pin, Shared};
use kastalia_storage::relay::Relay;
use kastalia_storage::{LinkState as _, Store};

/* === Implementations === */

impl User {
    /// The same device with `identity`, after the account's keys changed.
    fn with(&self, identity: Identity) -> Self {
        Self {
            identity: Arc::new(identity),
            ..self.clone()
        }
    }

    /// The same device after it picked up the keys another one changed.
    async fn refreshed(&self) -> Self {
        let (_, newer) = account::refresh(&self.server, &self.identity).await.unwrap();
        self.with(newer.expect("the keys changed"))
    }

    async fn shared(&self, graph: NodeId, pin: Option<&Pin>) -> kastalia_engine::Result<Shared> {
        sharing::read(&self.server, &self.identity, &graph.to_string(), pin, &[]).await
    }

    async fn settle(&self, graph: NodeId) -> kastalia_engine::Result<Shared> {
        sharing::settle(&self.server, &self.identity, &graph.to_string(), None, &[]).await
    }

    async fn is_signed_in(&self) -> bool {
        self.client().who_am_i(pb::WhoAmIRequest {}).await.is_ok()
    }
}

/* === Private Functions === */

/// Signs `device` in on `url` with a Recovery Phrase.
async fn sign_in(url: &str, phrase: &RecoveryPhrase, device: &str) -> kastalia_engine::Result<User> {
    let signed_in = account::with_phrase(&nobody(url), phrase).await?.finish(device).await?;
    Ok(User::new(url, signed_in))
}

/// The server's account database, to do what only its operator can.
fn control(data: &Path) -> rusqlite::Connection {
    let control = rusqlite::Connection::open(data.join("control.db")).unwrap();
    control.busy_timeout(Duration::from_secs(5)).unwrap();
    control
}

/// The member list of the server's only graph, with its version.
fn stored_list(control: &rusqlite::Connection) -> (Vec<u8>, i64) {
    control.query_row("SELECT list, version FROM graphs", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap()
}

/// Makes the server answer with `list` from now on.
fn store_list(control: &rusqlite::Connection, list: &(Vec<u8>, i64)) {
    control.execute("UPDATE graphs SET list = ?1, version = ?2", rusqlite::params![list.0, list.1]).unwrap();
}

/// Whether a device refused a graph because it has seen a newer member list.
fn is_older<T>(answer: kastalia_engine::Result<T>) -> bool {
    matches!(answer, Err(kastalia_engine::Error::Denied(reason)) if reason.contains("older member list"))
}

/// `text` with its last letter changed to another one codes use.
fn mistyped(text: &str) -> String {
    let (start, last) = text.split_at(text.len() - 1);
    format!("{start}{}", if last == "K" { "M" } else { "K" })
}

/* === Tests === */

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recovery_phrase_signs_in_without_another_device() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (owner, phrase) = sign_up(&url, &setup, "Dana").await;
    let id = owner.graph("Notes").await;

    // The Words Alone Bring the Account, Its Name and Its Graphs' Keys.
    let words = RecoveryPhrase::parse(&phrase.words().to_uppercase()).unwrap();
    let proven = account::with_phrase(&nobody(&url), &words).await.unwrap();
    assert!(!proven.replaced());
    assert_eq!(proven.name(), "Dana");
    assert_eq!(proven.devices().into_iter().map(|device| device.name).collect::<Vec<_>>(), ["Dana's PC"]);
    let phone = User::new(&url, proven.finish("Phone").await.unwrap());
    assert_eq!(phone.identity.id, owner.identity.id);
    assert_eq!(phone.identity.account.public(), owner.identity.account.public());
    assert_ne!(phone.identity.device_key.public(), owner.identity.device_key.public(), "each device has a key of its own");
    assert_eq!(phone.listed().await, [("Notes".to_owned(), Role::Owner)]);
    assert!(!phone.shared(id, None).await.unwrap().keys.is_empty());

    // Other Words Are Nobody Here.
    assert!(sign_in(&url, &RecoveryPhrase::generate().unwrap(), "Stranger").await.is_err());

    // A New Phrase Replaces the Old One When the Old One Is Typed.
    let next = RecoveryPhrase::generate().unwrap();
    let change = NewKeys {
        proof: Some(&phrase),
        phrase: &next,
        account: false,
        lost: None,
    };
    let changed = owner.with(account::change_keys(&owner.server, &owner.identity, change).await.unwrap());
    assert_eq!(changed.identity.account.public(), owner.identity.account.public(), "the account key stays");
    assert!(sign_in(&url, &phrase, "Old").await.is_err());
    assert!(sign_in(&url, &next, "Tablet").await.is_ok());
    assert!(phone.is_signed_in().await);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_adds_a_device_only_when_it_is_typed_right_and_allowed() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (owner, _) = sign_up(&url, &setup, "Dana").await;

    // A Mistyped Code Finds the Device but Uses the Code Up; the Device Shows a New One.
    let shown = account::show_code(&nobody(&url)).await.unwrap();
    let code = shown.text();
    let waiting = tokio::spawn(shown.wait("Phone"));
    assert!(account::approve(&owner.server, &mistyped(&code)).await.is_err());
    assert!(waiting.await.unwrap().unwrap().is_none());
    assert!(account::approve(&owner.server, &code).await.is_err(), "the right code no longer works");

    // Turned Away, the Device Gets Nothing.
    let shown = account::show_code(&nobody(&url)).await.unwrap();
    let code = shown.text();
    let waiting = tokio::spawn(shown.wait("Not Mine"));
    let asking = account::approve(&owner.server, &code).await.unwrap();
    assert_eq!(asking.name, "Not Mine");
    asking.refuse().await.unwrap();
    assert!(waiting.await.unwrap().unwrap().is_none());

    // A Code That Finds Nobody Is Said to.
    assert!(account::approve(&owner.server, "WDJB-MJHT").await.is_err());
    assert!(account::approve(&owner.server, "short").await.is_err());
    assert_eq!(account::devices(&owner.server, &owner.identity).await.unwrap().len(), 1);

    // Allowed, It Is One More Device of the Account, and Can Add Others Itself.
    let phone = owner.add_device("Phone").await;
    let tablet = phone.add_device("Tablet").await;
    assert_eq!(tablet.identity.account.public(), owner.identity.account.public());
    assert_eq!(account::devices(&owner.server, &owner.identity).await.unwrap().len(), 3);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_device_is_cut_off_and_the_others_stay() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (laptop, phrase) = sign_up(&url, &setup, "Dana").await;
    let phone = laptop.add_device("Phone").await;
    let tablet = laptop.add_device("Tablet").await;
    let id = laptop.graph("Notes").await;
    let sam = sign_up_from(&url, &laptop.share(id, Role::Editor, Some(1)).await, "Sam").await.unwrap();
    let before = laptop.settle(id).await.unwrap();
    let pin = sam.shared(id, None).await.unwrap().pin;

    // The Phone Is Reported as Lost: the Account Gets a New Key, Which the Phone Is Not Sent.
    let next = RecoveryPhrase::generate().unwrap();
    let change = NewKeys {
        proof: Some(&phrase),
        phrase: &next,
        account: true,
        lost: Some(&phone.identity.device),
    };
    let laptop = laptop.with(account::change_keys(&laptop.server, &laptop.identity, change).await.unwrap());
    assert!(!phone.is_signed_in().await);
    assert_ne!(laptop.identity.account.public(), phone.identity.account.public());

    // The Tablet Picks the New Key Up by Itself, and Everything Still Opens.
    let tablet = tablet.refreshed().await;
    assert_eq!(tablet.identity.account.public(), laptop.identity.account.public());
    assert_eq!(tablet.listed().await, [("Notes".to_owned(), Role::Owner)]);
    let mut names: Vec<_> =
        account::devices(&tablet.server, &tablet.identity).await.unwrap().into_iter().map(|device| device.name).collect();
    names.sort();
    assert_eq!(names, ["Dana's PC", "Tablet"]);

    // Sam Reads On While the List Still Has the Old Signature. Signed Again, the Graph Has a New Key.
    assert_eq!(sam.shared(id, Some(&pin)).await.unwrap().list.version, before.list.version);
    let after = laptop.settle(id).await.unwrap();
    assert!(after.list.epoch() > before.list.epoch());
    let seen = sam.shared(id, Some(&pin)).await.unwrap();
    assert_eq!((seen.list.version, seen.list.epoch()), (after.list.version, after.list.epoch()));
    assert_eq!(seen.keys.len(), 2, "the new key reached him");

    // Only the New Words Sign In Now.
    assert!(sign_in(&url, &phrase, "Old").await.is_err());
    assert!(sign_in(&url, &next, "New Phone").await.is_ok());
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_account_taken_with_a_stolen_device_is_taken_back_with_its_phrase() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (laptop, phrase) = sign_up(&url, &setup, "Dana").await;
    let stolen = laptop.add_device("Phone").await;
    let id = laptop.graph("Notes").await;
    let sam = sign_up_from(&url, &laptop.share(id, Role::Editor, Some(1)).await, "Sam").await.unwrap();
    laptop.settle(id).await.unwrap();
    let pin = sam.shared(id, None).await.unwrap().pin;

    // Whoever Has the Phone Changes the Keys Without the Phrase, Which Signs Every Other Device Out.
    let theirs = RecoveryPhrase::generate().unwrap();
    let change = NewKeys {
        proof: None,
        phrase: &theirs,
        account: true,
        lost: None,
    };
    let stolen = stolen.with(account::change_keys(&stolen.server, &stolen.identity, change).await.unwrap());
    assert!(!laptop.is_signed_in().await);

    // While Dana Can Undo That, the Graph Stays As It Is: Everyone Syncs On, and Nobody Changes Who
    // Is on It or Deletes It.
    let version = stolen.settle(id).await.unwrap().list.version;
    assert_eq!(version, pin.version);
    let rekey = Change { rekey: true, ..Change::default() };
    assert!(matches!(stolen.change(id, rekey).await, Err(kastalia_engine::Error::Invalid(reason)) if reason.contains("7 days")));
    assert!(stolen.client().delete_graph(pb::DeleteGraphRequest { id: id.to_string() }).await.is_err());
    assert_eq!(sam.shared(id, Some(&pin)).await.unwrap().list.version, version);

    // Dana's Words Still Open the Account, Say What Happened, and Take It Back.
    let proven = account::with_phrase(&nobody(&url), &phrase).await.unwrap();
    assert!(proven.replaced());
    assert!(account::with_phrase(&nobody(&url), &phrase).await.unwrap().finish("Laptop").await.is_err(), "it is not signed in unasked");
    assert_eq!(proven.name(), "Dana");
    let laptop = User::new(&url, proven.take_back("Laptop").await.unwrap());
    assert!(!stolen.is_signed_in().await);
    assert!(sign_in(&url, &theirs, "Thief").await.is_err());
    assert_eq!(laptop.listed().await, [("Notes".to_owned(), Role::Owner)]);

    // To Sam, the Phrase Vouches for the Keys Dana Has Now.
    laptop.settle(id).await.unwrap();
    let seen = sam.shared(id, Some(&pin)).await.unwrap();
    assert_eq!(seen.pin.keys.account, laptop.identity.keys.account);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_name_reaches_the_graphs_the_person_shares() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (owner, _) = sign_up(&url, &setup, "dana").await;
    let id = owner.graph("Notes").await;
    let sam = sign_up_from(&url, &owner.share(id, Role::Editor, Some(1)).await, "Sam").await.unwrap();
    owner.settle(id).await.unwrap();

    account::rename(&owner.server, &owner.identity, "Dana Miller").await.unwrap();
    sharing::settle_all(&owner.server, &owner.identity, &Pins::new()).await.unwrap();
    assert_eq!(sam.people(id).await, [("Dana Miller".to_owned(), Role::Owner), ("Sam".to_owned(), Role::Editor)]);

    // The Person's Other Devices Read the Name With the Account.
    let (account, _) = account::refresh(&owner.server, &owner.identity).await.unwrap();
    assert_eq!(owner.identity.profile(&account).name, "Dana Miller");
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_whose_keys_changed_without_their_phrase_waits_for_the_owner() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (owner, _) = sign_up(&url, &setup, "Dana").await;
    let id = owner.graph("Notes").await;
    let sam = sign_up_from(&url, &owner.share(id, Role::Editor, Some(1)).await, "Sam").await.unwrap();
    owner.settle(id).await.unwrap();

    // Sam Forgot the Phrase and Makes New Keys. The Owner Sees It, and Sends Them Nothing Yet.
    let phrase = RecoveryPhrase::generate().unwrap();
    let change = NewKeys {
        proof: None,
        phrase: &phrase,
        account: true,
        lost: None,
    };
    let sam = sam.with(account::change_keys(&sam.server, &sam.identity, change).await.unwrap());
    let shared = owner.settle(id).await.unwrap();
    let waiting = shared.people.iter().find(|person| person.account == sam.account.id).unwrap();
    assert_eq!(waiting.unconfirmed, Some(sam.identity.keys.account.to_string()), "both see the same number");
    let rekey = Change { rekey: true, ..Change::default() };
    assert!(matches!(owner.change(id, rekey.clone()).await, Err(kastalia_engine::Error::Unconfirmed(name)) if name == "Sam"));

    // Once the Owner Compared the Number, They Are a Member Like Before.
    let confirm = Change {
        confirm: vec![sam.account.id.clone()],
        ..Change::default()
    };
    owner.change(id, confirm).await.unwrap();
    assert!(owner.shared(id, None).await.unwrap().people.iter().all(|person| person.unconfirmed.is_none()));
    owner.change(id, rekey).await.unwrap();
    assert_eq!(sam.shared(id, None).await.unwrap().list.epoch(), owner.shared(id, None).await.unwrap().list.epoch());
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_can_neither_add_people_nor_swap_keys_nor_bring_back_an_old_list() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (owner, _) = sign_up(&url, &setup, "Dana").await;
    let id = owner.graph("Notes").await;
    let sam = sign_up_from(&url, &owner.share(id, Role::Editor, Some(1)).await, "Sam").await.unwrap();
    owner.settle(id).await.unwrap();
    let eve = invited(&owner, "Eve").await;
    let pin = sam.shared(id, None).await.unwrap().pin;
    let control = control(data.path());
    let old = stored_list(&control);

    // A Member the Server Made Up Is Nobody's: No Link Vouches for Eve, So the Owner's Next Change
    // Moves the Graph On Without Her.
    control
        .execute("INSERT INTO members (graph, account, role, added_at) VALUES (?1, ?2, 'editor', 1)", [&id.to_string(), &eve.account.id])
        .unwrap();
    assert!(owner.people(id).await.iter().all(|(name, _)| name != "Eve" && name != "Someone"));
    let after = owner.settle(id).await.unwrap();
    assert!(after.list.member(&eve.account.id).is_none());
    assert!(eve.shared(id, None).await.is_err());

    // Sam's Keys, Swapped for Eve's, Stop the Owner Instead of Sealing the Graph's Key to Her.
    let swap = "UPDATE accounts SET keys = (SELECT keys FROM accounts WHERE id = ?2) WHERE id = ?1";
    let sams: Vec<u8> = control.query_row("SELECT keys FROM accounts WHERE id = ?1", [&sam.account.id], |row| row.get(0)).unwrap();
    control.execute(swap, [&sam.account.id, &eve.account.id]).unwrap();
    assert!(owner.change(id, Change { rekey: true, ..Change::default() }).await.is_err());
    control.execute("UPDATE accounts SET keys = ?2 WHERE id = ?1", rusqlite::params![sam.account.id, sams]).unwrap();

    // An Older List Is Refused by Whoever Saw a Newer One, and So Is One Someone Else Signed.
    let newest = sam.shared(id, Some(&pin)).await.unwrap().pin;
    let owners = owner.shared(id, None).await.unwrap().pin;
    let current = stored_list(&control);
    assert!(newest.version > pin.version);
    store_list(&control, &old);
    assert!(is_older(sam.shared(id, Some(&newest)).await));

    // The Owner Signed Both, and Their Device Neither Reads the Old One nor Builds on It.
    assert!(is_older(owner.shared(id, Some(&owners)).await));
    let pins = Pins::from([(id.to_string(), owners.clone())]);
    let rekey = Change { rekey: true, ..Change::default() };
    assert!(is_older(sharing::change(&owner.server, &owner.identity, &id.to_string(), &pins, &rekey).await));
    assert!(is_older(sharing::settle(&owner.server, &owner.identity, &id.to_string(), Some(&owners), &[]).await));
    assert_eq!(stored_list(&control), old, "nothing was signed on top of it");
    let mut forged = current.clone();
    let last = forged.0.len() - 1;
    forged.0[last] ^= 1;
    store_list(&control, &forged);
    assert!(sam.shared(id, Some(&newest)).await.is_err());
    assert!(owner.shared(id, None).await.is_err());
    store_list(&control, &current);
    assert!(sam.shared(id, Some(&newest)).await.is_ok());
    assert!(owner.shared(id, Some(&owners)).await.is_ok());

    // Naming Another Owner Changes Nothing Either.
    control.execute("UPDATE graphs SET owner = ?1", [&eve.account.id]).unwrap();
    assert!(sam.shared(id, Some(&newest)).await.is_err());
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_an_account_remembers_of_a_graph_outlives_its_key() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (owner, _) = sign_up(&url, &setup, "Dana").await;
    let id = owner.graph("Notes").await;
    let invite = owner.client().create_invite(pb::CreateInviteRequest::default()).await.unwrap().into_inner();
    let (sam, phrase) = sign_up(&url, &invite.code, "Sam").await;
    let link = owner.share(id, Role::Editor, Some(1)).await;
    Invitation::read(&sam.server, link).await.unwrap().accept(&sam.server, &sam.identity, "Sam").await.unwrap();
    owner.settle(id).await.unwrap();
    let control = control(data.path());
    let old = stored_list(&control);
    owner.change(id, Change { rekey: true, ..Change::default() }).await.unwrap();
    let current = stored_list(&control);
    let newest = sam.shared(id, None).await.unwrap().pin;

    // A Device That Never Opened the Graph Knows What the Account Left for It on the Server, Also
    // After the Account's Key Changed.
    let next = RecoveryPhrase::generate().unwrap();
    let change = NewKeys {
        proof: Some(&phrase),
        phrase: &next,
        account: true,
        lost: None,
    };
    let sam = sam.with(account::change_keys(&sam.server, &sam.identity, change).await.unwrap());
    let phone = sam.add_device("Phone").await;
    assert_eq!(phone.shared(id, None).await.unwrap().pin.version, newest.version);
    store_list(&control, &old);
    assert!(is_older(phone.shared(id, None).await));
    store_list(&control, &current);

    // So Does One That Takes the Account Back From Whoever Changed Its Key Without the Phrase.
    let theirs = RecoveryPhrase::generate().unwrap();
    let change = NewKeys {
        proof: None,
        phrase: &theirs,
        account: true,
        lost: None,
    };
    account::change_keys(&phone.server, &phone.identity, change).await.unwrap();
    let proven = account::with_phrase(&nobody(&url), &next).await.unwrap();
    let laptop = User::new(&url, proven.take_back("Laptop").await.unwrap());
    assert_eq!(laptop.shared(id, None).await.unwrap().pin.version, newest.version);
    store_list(&control, &old);
    assert!(is_older(laptop.shared(id, None).await));
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_member_moves_the_graph_to_a_key_they_never_get() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (owner, _) = sign_up(&url, &setup, "Dana").await;
    let id = owner.graph("Notes").await;
    let laptop_folder = tempfile::tempdir().unwrap();
    let (laptop, _laptop_sync) = follow(&owner, id, &laptop_folder.path().join("Notes")).await;
    let page = on(&laptop, |graph| graph.create_page("Plans", &["from the owner".into()]).unwrap()).await;

    // Sam and Ana Join With Many-Use Links of Their Own.
    let (sams_link, anas_link) = (owner.share(id, Role::Editor, None).await, owner.share(id, Role::Editor, None).await);
    let sam = sign_up_from(&url, &sams_link, "Sam").await.unwrap();
    let ana = sign_up_from(&url, &anas_link, "Ana").await.unwrap();
    let sam_folder = tempfile::tempdir().unwrap();
    let (_sam_graph, _sam_sync) = follow_as(&sam, id, &sam_folder.path().join("Notes"), Role::Editor).await;
    let ana_folder = tempfile::tempdir().unwrap();
    let (ana_graph, _ana_sync) = follow_as(&ana, id, &ana_folder.path().join("Notes"), Role::Editor).await;
    arrives("the owner's page at Ana's", &ana_graph, page).await;
    let first = owner.settle(id).await.unwrap();
    assert_eq!(first.keys.len(), 1);
    assert_eq!(first.people.len(), 3);

    // Sam Holds a Stream Open While the Owner Takes Him Off.
    let (transport, origin) = server_transport(&sam.server).unwrap();
    let mut calls = SyncServiceClient::with_origin(transport, origin);
    let mut stream = calls.subscribe(SubscribeRequest { graph: id.to_string(), after: 0 }).await.unwrap().into_inner();
    let remove = Change {
        remove: vec![sam.account.id.clone()],
        ..Change::default()
    };
    assert_eq!(owner.change(id, remove).await.unwrap(), 1, "the link he came with ended");
    let next = owner.shared(id, None).await.unwrap().list.epoch();
    assert!(next > first.list.epoch());

    // His Stream Ends, and His Link Lets Nobody Back In; Ana's Still Works.
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match stream.message().await {
                Ok(Some(_)) => {}
                Ok(None) => break None,
                Err(status) => break Some(status.code()),
            }
        }
    })
    .await
    .expect("the stream ends when he is removed");
    assert_eq!(ended, Some(tonic::Code::PermissionDenied));
    assert!(sam.shared(id, None).await.is_err());
    assert!(sign_up_from(&url, &sams_link, "Sam").await.is_err());
    assert!(sign_up_from(&url, &anas_link, "Kim").await.is_ok());

    // The Owner's Laptop and Ana's PC Pick the New Key Up Live, and Use It.
    for (who, host) in [("the owner's laptop", &laptop), ("Ana's PC", &ana_graph)] {
        eventually(&format!("{who} to hold the new key"), || {
            let host = host.clone();
            async move {
                on(&host, move |graph| graph.workspace_mut().unwrap().store().graph_keys().unwrap().iter().any(|(held, _)| *held == next))
                    .await
            }
        })
        .await;
    }
    let block = on(&laptop, move |graph| graph.insert_block(page, Position::Last, "after Sam left").unwrap()).await;
    reads(&ana_graph, block, "after Sam left").await;
    let relay = data.path().join("graphs").join(id.to_string()).join("relay.db");
    let newest: u32 = rusqlite::Connection::open(relay)
        .unwrap()
        .query_row("SELECT epoch FROM envelopes ORDER BY seq DESC LIMIT 1", [], |row| row.get(0))
        .unwrap();
    assert_eq!(newest, next, "the write after the removal is sealed with the new key");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_link_carries_the_keys_so_the_owner_need_not_be_online() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (owner, _) = sign_up(&url, &setup, "Dana").await;
    let id = owner.graph("Notes").await;
    let laptop_folder = tempfile::tempdir().unwrap();
    let (laptop, laptop_sync) = follow(&owner, id, &laptop_folder.path().join("Notes")).await;
    let page = on(&laptop, |graph| graph.create_page("Plans", &["from the owner".into()]).unwrap()).await;
    let relay = data.path().join("graphs").join(id.to_string()).join("relay.db");
    eventually("the owner's page on the server", || {
        let relay = relay.clone();
        async move { Relay::open(&relay, &id.to_string()).unwrap().head().unwrap() > 0 }
    })
    .await;

    // The Owner Makes a Link, Then Goes Offline.
    let link = owner.share(id, Role::Viewer, Some(1)).await;
    drop(laptop_sync);
    drop(laptop);

    // Ana Opens It, Joins at Once and Reads the Page; the Server Never Saw the Link's Secret.
    let ana = sign_up_from(&url, &link, "Ana").await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("Notes");
    let started = Instant::now();
    let joined = join_server(&ana.server, id, &path, Some(Arc::clone(&ana.identity))).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(10), "no waiting for the owner");
    assert_eq!((joined.role, joined.graph_name.as_str()), (Role::Viewer, "Notes"));
    let arrived = tokio::task::spawn_blocking(move || Graph::open(path).unwrap().tree(page).is_ok()).await.unwrap();
    assert!(arrived, "the owner's page arrived and opens");
    let secret = link.encode();
    let mut stored = std::fs::read(data.path().join("control.db")).unwrap();
    stored.extend(std::fs::read(data.path().join("control.db-wal")).unwrap_or_default());
    assert!(!stored.windows(secret.len()).any(|window| window == secret.as_bytes()));

    // The Keys Reached Her Account Too, So Her Other Devices Open the Graph With the Owner Still Away.
    let phone = ana.add_device("Phone").await;
    let phone_folder = tempfile::tempdir().unwrap();
    let joined = join_server(&phone.server, id, &phone_folder.path().join("Notes"), Some(Arc::clone(&phone.identity))).await.unwrap();
    assert!(!Store::open_read_only(&joined.database).unwrap().graph_keys().unwrap().is_empty());
    let sam = invited(&owner, "Sam").await;
    let foreign = pb::PutGraphKeysRequest {
        graph: id.to_string(),
        ..pb::PutGraphKeysRequest::default()
    };
    assert_eq!(sam.client().put_graph_keys(foreign).await.unwrap_err().code(), tonic::Code::NotFound, "outsiders cannot tell it exists");
    running.stop().await;
}

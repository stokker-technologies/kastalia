/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Machines, such as CI jobs: a token signs in at every run and opens one graph until it ends.

/* === Imports === */

// Standard Library Imports
use std::collections::HashSet;

// Local Imports
use super::*;
use kastalia_engine::sync::sharing::{NewMachine, Person};

/* === Constants === */

const HOUR: Duration = Duration::from_secs(60 * 60);

/* === Implementations === */

impl User {
    /// A token that lets a machine called `name` in to `graph` for `lasts`.
    async fn token(&self, graph: NodeId, name: &str, role: Role, lasts: Duration) -> LinkSecret {
        let secret = LinkSecret::generate(self.identity.keys.account).unwrap();
        let new_machine = NewMachine {
            secret: secret.clone(),
            name: name.to_owned(),
            role,
            expires_at: kastalia_server::now() + i64::try_from(lasts.as_millis()).unwrap(),
        };
        let change = Change {
            new_machine: Some(new_machine),
            ..Change::default()
        };
        self.change(graph, change).await.unwrap();
        secret
    }

    async fn machine(&self, graph: NodeId) -> Option<Person> {
        let shared = sharing::read(&self.server, &self.identity, &graph.to_string(), None, &[]).await.unwrap();
        shared.people.into_iter().find(|person| person.machine)
    }
}

/* === Private Functions === */

async fn run(url: &str, token: &LinkSecret) -> kastalia_engine::Result<User> {
    account::with_token(&nobody(url), token, "Runner").await.map(|signed_in| User::new(url, signed_in))
}

/* === Tests === */

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_token_opens_its_graph_at_every_run_and_nothing_else() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (owner, _) = sign_up(&url, &setup, "Dana").await;
    let (id, private) = (owner.graph("Test Reports").await, owner.graph("Private").await);
    let token = owner.token(id, "Nightly Tests", Role::Editor, HOUR).await;
    let listed = owner.machine(id).await.unwrap();
    assert_eq!((listed.name.as_str(), listed.role, listed.last_used_at), ("Nightly Tests", Role::Editor, None));
    assert!(listed.expires_at.is_some());

    // Every Run Is a Login of Its Own, for the Same Machine, With the Graph's Key.
    let (first, second) = (run(&url, &token).await.unwrap(), run(&url, &token).await.unwrap());
    assert_eq!(first.identity.id, second.identity.id);
    let devices: HashSet<_> = [&first, &second].iter().map(|user| user.identity.device.clone()).collect();
    assert_eq!(devices.len(), 2);
    assert_eq!(second.listed().await, [("Test Reports".to_owned(), Role::Editor)]);
    assert_eq!(second.people(id).await, [("Dana".to_owned(), Role::Owner), ("Nightly Tests".to_owned(), Role::Editor)]);
    assert!(sharing::read(&first.server, &first.identity, &private.to_string(), None, &[]).await.is_err());
    assert!(owner.machine(id).await.unwrap().last_used_at.is_some(), "the owner sees that it ran");

    // It Is Nobody Beyond That Graph.
    let refused = |status: tonic::Status| assert_eq!(status.code(), tonic::Code::PermissionDenied, "{status}");
    refused(first.client().create_invite(pb::CreateInviteRequest { operator: false }).await.unwrap_err());
    refused(first.client().delete_account(pb::DeleteAccountRequest::default()).await.unwrap_err());
    refused(first.client().set_profile(pb::SetProfileRequest { sealed_profile: vec![1] }).await.unwrap_err());
    refused(first.client().delete_graph(pb::DeleteGraphRequest { id: id.to_string() }).await.unwrap_err());
    let me = "Robot";
    assert!(sharing::publish(&first.server, &first.identity, &NodeId::generate().to_string(), "Mine", me).await.is_err());

    // A Token Made Up for the Same Owner Opens Nothing, and One Is Not a Share Link.
    let made_up = LinkSecret::generate(owner.identity.keys.account).unwrap();
    assert!(run(&url, &made_up).await.is_err());
    assert!(Invitation::read(&nobody(&url), token.clone()).await.is_err());

    // The Graph Moves to a New Key, Which the Next Run Has.
    owner.change(id, Change { rekey: true, ..Change::default() }).await.unwrap();
    let third = run(&url, &token).await.unwrap();
    let shared = sharing::read(&third.server, &third.identity, &id.to_string(), None, &[]).await.unwrap();
    assert_eq!(shared.keys.len(), 2);

    // Removed, It Is Signed Out Everywhere and Its Token Is Worth Nothing.
    let remove = Change {
        remove: vec![third.identity.id.clone()],
        ..Change::default()
    };
    owner.change(id, remove).await.unwrap();
    assert_eq!(owner.machine(id).await, None);
    assert!(third.client().who_am_i(pb::WhoAmIRequest {}).await.is_err());
    let Err(error) = run(&url, &token).await else { panic!("the token still signs in") };
    assert!(matches!(error, kastalia_engine::Error::Denied(reason) if reason.contains("removed")));
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_token_ends_by_itself_and_the_graph_moves_on() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let (owner, _) = sign_up(&url, &setup, "Dana").await;
    let id = owner.graph("Test Reports").await;
    let token = owner.token(id, "Nightly Tests", Role::Viewer, Duration::from_secs(5)).await;
    let machine = run(&url, &token).await.unwrap();
    assert_eq!(machine.listed().await, [("Test Reports".to_owned(), Role::Viewer)]);
    let before = sharing::read(&owner.server, &owner.identity, &id.to_string(), None, &[]).await.unwrap();

    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(machine.listed().await.is_empty(), "a run that is still going ends too");
    assert!(run(&url, &token).await.is_err());

    // A Restart Tidies the Machine Away, and the Owner's Device Then Changes the Key.
    running.stop().await;
    let (running, _) = start_with(Config::local(data.path())).await;
    let owner = owner.at(&running.url);
    let after = sharing::settle(&owner.server, &owner.identity, &id.to_string(), None, &[]).await.unwrap();
    assert!(after.list.members.is_empty());
    assert!(after.list.epoch() > before.list.epoch());
    running.stop().await;
}

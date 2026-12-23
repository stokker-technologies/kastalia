/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// End-to-end encryption keys on the server: it stores public keys, wrapped account keys and
// sealed graph keys, never replaces a key silently, and keeps each to the accounts it belongs to.

/* === Imports === */

// Third Party Imports
use kastalia_crypto::{AccountKey, DeviceKey, GraphKey, Key, seal, unlock};
use kastalia_engine::sync::join_server_with_keys;
use kastalia_engine::sync::sealed::keys_from_store;
use kastalia_storage::Store;
use kastalia_storage::relay::Relay;

// Local Imports
use super::*;

/* === Private Functions === */

fn public_keys(key: &AccountKey) -> pb::AccountPublicKeys {
    let public = key.public();
    pb::AccountPublicKeys {
        exchange: public.exchange.to_vec(),
        signing: public.signing.to_vec(),
    }
}

/* === Tests === */

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_server_keeps_keys_it_cannot_open_and_never_swaps_them() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let owner = redeem(&url, &setup, "Laptop").await;
    let mut client = accounts(&url, &owner.token);

    // The Owner's Account Key Goes Up as Public Keys and a Password-Wrapped Copy.
    let account_key = AccountKey::generate().unwrap();
    let params = unlock::Params { memory_kib: 64, passes: 1, lanes: 1 };
    let wrapped = unlock::wrap_with_password(&account_key, "correct horse", params).unwrap();
    assert_eq!(
        client.set_account_keys(pb::SetAccountKeysRequest::default()).await.unwrap_err().code(),
        tonic::Code::FailedPrecondition,
        "public keys come first"
    );
    client
        .set_account_keys(pb::SetAccountKeysRequest {
            public_keys: Some(public_keys(&account_key)),
            wrapped: vec![pb::WrappedAccountKey {
                method: "password".into(),
                wrapped: wrapped.clone(),
            }],
        })
        .await
        .unwrap();
    let other = AccountKey::generate().unwrap();
    let swapped = client
        .set_account_keys(pb::SetAccountKeysRequest {
            public_keys: Some(public_keys(&other)),
            wrapped: Vec::new(),
        })
        .await
        .unwrap_err();
    assert_eq!(swapped.code(), tonic::Code::FailedPrecondition, "public keys never change");
    let unknown = pb::WrappedAccountKey { method: "sms".into(), wrapped: vec![1] };
    let refused = client
        .set_account_keys(pb::SetAccountKeysRequest {
            public_keys: None,
            wrapped: vec![unknown],
        })
        .await
        .unwrap_err();
    assert_eq!(refused.code(), tonic::Code::InvalidArgument);

    // A New Device Reads the Copy Back and Opens It With the Password.
    let stored = client.get_account_keys(pb::GetAccountKeysRequest {}).await.unwrap().into_inner();
    assert_eq!(stored.public_keys, Some(public_keys(&account_key)));
    assert_eq!(stored.wrapped.len(), 1);
    let opened = unlock::unwrap_with_password(&stored.wrapped[0].wrapped, "correct horse").unwrap();
    assert_eq!(opened.public(), account_key.public());
    client.delete_account_key(pb::DeleteAccountKeyRequest { method: "password".into() }).await.unwrap();
    assert!(client.get_account_keys(pb::GetAccountKeysRequest {}).await.unwrap().into_inner().wrapped.is_empty());

    // The Device Enrolls Its Signing Key With the Account Key's Signature, and Only That.
    let device = DeviceKey::generate().unwrap();
    let wrong = kastalia_crypto::enrollment("another-device", &device.public());
    let bad = client
        .enroll_device(pb::EnrollDeviceRequest {
            signing_key: device.public().0.to_vec(),
            enrollment: account_key.sign(&wrong).0.to_vec(),
        })
        .await
        .unwrap_err();
    assert_eq!(bad.code(), tonic::Code::PermissionDenied);
    let message = kastalia_crypto::enrollment(&owner.device, &device.public());
    client
        .enroll_device(pb::EnrollDeviceRequest {
            signing_key: device.public().0.to_vec(),
            enrollment: account_key.sign(&message).0.to_vec(),
        })
        .await
        .unwrap();

    // The Graph Key Is Sealed to Members Only, Kept From Outsiders and Never Replaced.
    let graph =
        client.create_graph(pb::CreateGraphRequest { name: "Notes".into(), id: String::new() }).await.unwrap().into_inner().graph.unwrap();
    let owner_id = owner.account.as_ref().unwrap().id.clone();
    let members = client.get_member_keys(pb::GetMemberKeysRequest { graph: graph.id.clone() }).await.unwrap().into_inner();
    assert_eq!(members.epoch, 0);
    assert_eq!(members.members.iter().map(|member| member.account.as_str()).collect::<Vec<_>>(), [owner_id.as_str()]);
    let graph_key = GraphKey::generate(1).unwrap();
    let exchange = account_key.public().exchange;
    let sealed = seal::seal_to(&exchange, &graph_key.to_bytes(), graph.id.as_bytes()).unwrap();
    let put = |wrapped: Vec<u8>, account: &str| pb::PutGraphKeysRequest {
        graph: graph.id.clone(),
        keys: vec![pb::WrappedGraphKey {
            account: account.to_owned(),
            epoch: 1,
            wrapped,
        }],
    };
    client.put_graph_keys(put(sealed.clone(), &owner_id)).await.unwrap();
    client.put_graph_keys(put(vec![9; 80], &owner_id)).await.unwrap();
    let keys = client.get_graph_keys(pb::GetGraphKeysRequest { graph: graph.id.clone() }).await.unwrap().into_inner().keys;
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].wrapped, sealed, "the first copy stays");
    let opened = account_key.open(&keys[0].wrapped, graph.id.as_bytes()).unwrap();
    assert_eq!(GraphKey::from_bytes(&opened).unwrap(), graph_key);
    assert_eq!(client.put_graph_keys(put(vec![1; 80], "stranger")).await.unwrap_err().code(), tonic::Code::InvalidArgument);

    // Someone Who Is Not a Member Sees Neither the Keys Nor That the Graph Exists.
    let code = client.create_invite(pb::CreateInviteRequest::default()).await.unwrap().into_inner().code.unwrap().code;
    let ana = redeem(&url, &code, "Ana's PC").await;
    let mut ana_client = accounts(&url, &ana.token);
    let hidden = ana_client.get_graph_keys(pb::GetGraphKeysRequest { graph: graph.id.clone() }).await.unwrap_err();
    assert_eq!(hidden.code(), tonic::Code::NotFound);
    assert_eq!(ana_client.get_member_keys(pb::GetMemberKeysRequest { graph: graph.id }).await.unwrap_err().code(), tonic::Code::NotFound);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_member_moves_the_graph_to_a_key_they_never_get() {
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let owner = redeem(&url, &setup, "Laptop").await;
    let mut client = accounts(&url, &owner.token);
    let graph =
        client.create_graph(pb::CreateGraphRequest { name: "Notes".into(), id: String::new() }).await.unwrap().into_inner().graph.unwrap();
    let id = NodeId::parse(&graph.id).unwrap();
    let laptop_folder = tempfile::tempdir().unwrap();
    let (laptop, _laptop_sync) = follow(&url, &owner.token, id, &laptop_folder.path().join("Notes")).await;
    let page = on(&laptop, |graph| graph.create_page("Plans", &["from the owner".into()]).unwrap()).await;

    // Sam and Ana Join With Many-Use Links of Their Own; Both Get the Graph's First Key.
    let redeem_as = async |name: &str, code: &str| {
        let request = pb::RedeemCodeRequest {
            code: code.to_owned(),
            device_name: format!("{name}'s PC"),
            name: name.to_owned(),
        };
        accounts(&url, "").redeem_code(request).await
    };
    let mut links = Vec::new();
    for _ in 0..2 {
        let share = pb::CreateShareCodeRequest {
            graph: graph.id.clone(),
            role: "editor".into(),
            uses: 0,
            days: 0,
            sealed_keys: Vec::new(),
        };
        links.push(client.create_share_code(share).await.unwrap().into_inner().code.unwrap().code);
    }
    let sam = redeem_as("Sam", &links[0]).await.unwrap().into_inner().signed_in.unwrap();
    let ana = redeem_as("Ana", &links[1]).await.unwrap().into_inner().signed_in.unwrap();
    let sam_folder = tempfile::tempdir().unwrap();
    let (_sam_graph, _sam_sync) = follow_as(&url, &sam.token, id, &sam_folder.path().join("Notes"), Role::Editor).await;
    let ana_folder = tempfile::tempdir().unwrap();
    let (ana_graph, _ana_sync) = follow_as(&url, &ana.token, id, &ana_folder.path().join("Notes"), Role::Editor).await;
    let epochs = async |token: &str| -> Vec<u32> {
        let request = pb::GetGraphKeysRequest { graph: graph.id.clone() };
        match accounts(&url, token).get_graph_keys(request).await {
            Ok(keys) => keys.into_inner().keys.iter().map(|key| key.epoch).collect(),
            Err(_) => Vec::new(),
        }
    };
    let first = epochs(&owner.token).await;
    assert_eq!(first.len(), 1);
    assert_eq!(epochs(&sam.token).await, first);

    // Sam Holds a Stream Open, and a New Key That Would Still Reach Him Changes Nothing.
    let (transport, origin) = server_transport(&ServerAddress {
        url: url.clone(),
        token: sam.token.clone(),
    })
    .unwrap();
    let mut sam_calls = kastalia_protocol::sync::v1::sync_service_client::SyncServiceClient::with_origin(transport, origin);
    let subscribe = kastalia_protocol::sync::v1::SubscribeRequest { graph: graph.id.clone(), after: 0 };
    let mut sam_stream = sam_calls.subscribe(subscribe).await.unwrap().into_inner();
    let sam_id = sam.account.unwrap().id;
    let leaky = pb::RemoveMemberRequest {
        graph: graph.id.clone(),
        account: sam_id.clone(),
        keys: vec![pb::WrappedGraphKey {
            account: sam_id.clone(),
            epoch: u32::MAX,
            wrapped: vec![0; 80],
        }],
    };
    assert_eq!(client.remove_member(leaky).await.unwrap_err().code(), tonic::Code::Aborted);
    assert_eq!(epochs(&sam.token).await, first, "nothing changed");

    // The Owner Takes Sam Off: in the Same Call, Only Those Who Remain Get a New Key.
    let owner_keys = identity(&url, &owner.token).await.unwrap();
    let removed = kastalia_engine::sync::sealed::remove_member(&mut client, Some(&owner_keys), id, &sam_id).await.unwrap();
    assert_eq!((removed.rekeyed, removed.links_ended), (true, 1));
    let held = epochs(&owner.token).await;
    let [_, next] = held[..] else { panic!("the graph has one new key: {held:?}") };
    assert!(next > first[0]);
    assert_eq!(epochs(&ana.token).await, held);

    // His Open Stream Ends, and His Link Lets Nobody Back In; Ana's Still Works.
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match sam_stream.message().await {
                Ok(Some(_)) => {}
                Ok(None) => break None,
                Err(status) => break Some(status.code()),
            }
        }
    })
    .await
    .expect("the stream ends when he is removed");
    assert_eq!(ended, Some(tonic::Code::PermissionDenied));
    assert_eq!(redeem_as("Sam", &links[0]).await.unwrap_err().code(), tonic::Code::PermissionDenied);
    assert!(redeem_as("Kim", &links[1]).await.is_ok());
    assert!(epochs(&sam.token).await.is_empty(), "Sam can no longer read the graph's keys");
    let request = pb::GetMemberKeysRequest { graph: graph.id.clone() };
    let members = client.get_member_keys(request).await.unwrap().into_inner();
    assert_eq!(members.epoch, next);
    assert!(members.members.iter().all(|member| member.account != sam_id));

    // Both Devices Pick Up the New Key Live, and What the Owner Writes Next Still Reaches Ana.
    for (who, host) in [("the owner's laptop", &laptop), ("Ana's PC", &ana_graph)] {
        eventually(&format!("{who} to hold the new key"), || {
            let host = host.clone();
            let epoch = next;
            async move {
                on(&host, move |graph| graph.workspace_mut().unwrap().store().graph_keys().unwrap().iter().any(|(held, _)| *held == epoch))
                    .await
            }
        })
        .await;
    }
    let block = on(&laptop, move |graph| graph.insert_block(page, Position::Last, "after Sam left").unwrap()).await;
    eventually("the owner's block for Ana", || {
        let ana_graph = ana_graph.clone();
        async move { on(&ana_graph, move |graph| graph.block(block).map(|block| block.content)).await.as_deref() == Some("after Sam left") }
    })
    .await;
    let relay = data.path().join("graphs").join(&graph.id).join("relay.db");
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
    let owner = redeem(&url, &setup, "Laptop").await;
    let mut client = accounts(&url, &owner.token);
    let graph =
        client.create_graph(pb::CreateGraphRequest { name: "Notes".into(), id: String::new() }).await.unwrap().into_inner().graph.unwrap();
    let id = NodeId::parse(&graph.id).unwrap();
    let laptop_folder = tempfile::tempdir().unwrap();
    let laptop_db = laptop_folder.path().join("Notes").join("graph.db");
    let (laptop, laptop_sync) = follow(&url, &owner.token, id, &laptop_folder.path().join("Notes")).await;
    let page = on(&laptop, |graph| graph.create_page("Plans", &["from the owner".into()]).unwrap()).await;
    let relay = data.path().join("graphs").join(&graph.id).join("relay.db");
    eventually("the owner's page on the server", || {
        let relay = relay.clone();
        async move { Relay::open(&relay, &id.to_string()).unwrap().head().unwrap() > 0 }
    })
    .await;

    // The Owner Makes a Link Carrying the Keys, Then Goes Offline.
    let held = keys_from_store(Store::open_read_only(&laptop_db).unwrap().graph_keys().unwrap());
    let (secret, sealed) = kastalia_engine::sync::sealed::link_keys(id, &held).unwrap();
    let share = pb::CreateShareCodeRequest {
        graph: graph.id.clone(),
        role: "viewer".into(),
        uses: 1,
        days: 0,
        sealed_keys: sealed.clone(),
    };
    let code = client.create_share_code(share).await.unwrap().into_inner().code.unwrap();
    drop(laptop_sync);
    drop(laptop);

    // Ana Redeems It; the Server Hands Back Bytes Only the Link Opens.
    let request = pb::RedeemCodeRequest {
        code: code.code,
        device_name: "Ana's PC".into(),
        name: "Ana".into(),
    };
    let redeemed = accounts(&url, "").redeem_code(request).await.unwrap().into_inner();
    assert_eq!(redeemed.graph, graph.id);
    assert_eq!(redeemed.sealed_keys, sealed);
    assert!(kastalia_engine::sync::sealed::open_link_keys(&Key::random().unwrap(), id, &redeemed.sealed_keys).is_err());
    let keys = kastalia_engine::sync::sealed::open_link_keys(&secret, id, &redeemed.sealed_keys).unwrap();
    let ana = redeemed.signed_in.unwrap();

    // With the Owner Gone, Ana Still Joins at Once and Reads the Page.
    let server = ServerAddress {
        url: url.clone(),
        token: ana.token.clone(),
    };
    let folder = tempfile::tempdir().unwrap();
    let started = Instant::now();
    let joined = join_server_with_keys(&server, id, &folder.path().join("Notes"), identity(&url, &ana.token).await, keys).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(10), "no waiting for a member to share the key");
    assert_eq!(joined.role, Role::Viewer);
    let path = folder.path().join("Notes");
    let arrived = tokio::task::spawn_blocking(move || Graph::open(path).unwrap().tree(page).is_ok()).await.unwrap();
    assert!(arrived, "the owner's page arrived and opens");

    // The Keys Reach Ana's Account Too, So Her Other Devices Open the Graph; a Viewer Cannot Seal
    // Keys to Anyone Else.
    let mut ana_client = accounts(&url, &ana.token);
    let copies = ana_client.get_graph_keys(pb::GetGraphKeysRequest { graph: graph.id.clone() }).await.unwrap().into_inner().keys;
    assert_eq!(copies.iter().map(|copy| copy.epoch).collect::<Vec<_>>(), held.iter().map(|key| key.epoch).collect::<Vec<_>>());
    let foreign = pb::PutGraphKeysRequest {
        graph: graph.id.clone(),
        keys: vec![pb::WrappedGraphKey {
            account: owner.account.unwrap().id,
            epoch: 7,
            wrapped: vec![0; 80],
        }],
    };
    assert_eq!(ana_client.put_graph_keys(foreign).await.unwrap_err().code(), tonic::Code::PermissionDenied);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_method_brings_the_account_key_to_a_new_device() {
    use kastalia_engine::sync::sealed::{self, Recovery};
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let owner = redeem(&url, &setup, "Laptop").await;
    let server = ServerAddress {
        url: url.clone(),
        token: owner.token.clone(),
    };
    let laptop = identity(&url, &owner.token).await.unwrap();
    let cheap = || unlock::Params { memory_kib: 64, passes: 1, lanes: 1 };

    // The Laptop Adds a Recovery Kit and a Password.
    let words = sealed::new_recovery_kit().unwrap();
    sealed::add_recovery(&server, &laptop, Recovery::Kit(words.clone())).await.unwrap();
    assert!(sealed::remove_recovery(&server, sealed::RECOVERY_KIT).await.unwrap_err().to_string().contains("another"), "the last stays");
    sealed::add_recovery(&server, &laptop, Recovery::Password("long enough secret".into(), cheap())).await.unwrap();
    let mut methods = sealed::recovery_methods(&server).await.unwrap();
    methods.sort();
    assert_eq!(methods, [sealed::RECOVERY_PASSWORD, sealed::RECOVERY_KIT]);

    // Every Device Is Lost; a New One Signs In With a Pairing Code and Recovers.
    let paired = accounts(&url, &owner.token).create_pairing_code(pb::CreatePairingCodeRequest {}).await.unwrap().into_inner();
    let phone = redeem(&url, &paired.code.unwrap().code, "Phone").await;
    let phone_server = ServerAddress {
        url: url.clone(),
        token: phone.token.clone(),
    };
    assert!(sealed::recover(&phone_server, Recovery::Password("wrong".into(), cheap())).await.is_err());
    assert!(sealed::recover(&phone_server, Recovery::Kit("abandon ability able".into())).await.is_err());
    let recovered = sealed::recover(&phone_server, Recovery::Kit(words.to_uppercase())).await.unwrap();
    assert_eq!(recovered.account.public(), laptop.account.public());
    assert_ne!(recovered.device.public().0, laptop.device.public().0, "the new device signs with its own key");
    let by_password = sealed::recover(&phone_server, Recovery::Password("long enough secret".into(), cheap())).await.unwrap();
    assert_eq!(by_password.account.public(), laptop.account.public());
    sealed::register(&phone_server, &recovered).await.unwrap();

    // A New Kit Replaces the Old One, and Removing a Method Leaves the Other.
    let fresh = sealed::new_recovery_kit().unwrap();
    sealed::add_recovery(&phone_server, &recovered, Recovery::Kit(fresh.clone())).await.unwrap();
    assert!(sealed::recover(&phone_server, Recovery::Kit(words)).await.is_err(), "the old kit stopped working");
    sealed::remove_recovery(&phone_server, sealed::RECOVERY_PASSWORD).await.unwrap();
    assert_eq!(sealed::recovery_methods(&phone_server).await.unwrap(), [sealed::RECOVERY_KIT]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_later_device_is_unlocked_and_never_makes_a_second_account_key() {
    use kastalia_engine::sync::sealed::{self, Recovery};
    let data = tempfile::tempdir().unwrap();
    let (running, setup) = start(data.path()).await;
    let url = running.url.clone();
    let address = |token: &str| ServerAddress {
        url: url.clone(),
        token: token.to_owned(),
    };

    // The Account's First Device Makes the Key, and Keeps It Before the Server Learns of It.
    let owner = redeem(&url, &setup, "Laptop").await;
    let laptop_server = address(&owner.token);
    let mut kept = None;
    let laptop = sealed::account_identity(&laptop_server, None, |identity| {
        kept = Some(identity.to_text());
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(kept, Some(laptop.to_text()));
    let words = sealed::new_recovery_kit().unwrap();
    sealed::add_recovery(&laptop_server, &laptop, Recovery::Kit(words.clone())).await.unwrap();

    // One Signed In With a Pairing Code Has to Be Unlocked, and Makes No Key.
    let paired = accounts(&url, &owner.token).create_pairing_code(pb::CreatePairingCodeRequest {}).await.unwrap().into_inner();
    let phone = redeem(&url, &paired.code.unwrap().code, "Phone").await;
    let phone_server = address(&phone.token);
    let locked = |error: kastalia_engine::Error| matches!(error, kastalia_engine::Error::Denied(reason) if reason == sealed::LOCKED);
    assert!(locked(sealed::account_identity(&phone_server, None, |_| panic!("a second key")).await.unwrap_err()));

    // A Phone That Made One Before This Was Refused Holds a Key That Opens Nothing.
    let stray = Arc::new(Identity::generate().unwrap());
    assert!(locked(sealed::account_identity(&phone_server, Some(Arc::clone(&stray)), |_| Ok(())).await.unwrap_err()));
    let status = sealed::recovery_status(&phone_server).await.unwrap();
    assert!(status.locks_out(None) && status.locks_out(Some(&stray)) && !status.locks_out(Some(&laptop)));

    // It Published a Graph That Never Uploaded, and Goes On Writing in It.
    let folder = tempfile::tempdir().unwrap();
    let database = folder.path().join("graph.db");
    let made = database.clone();
    tokio::task::spawn_blocking(move || Graph::create(made).unwrap().close().unwrap()).await.unwrap();
    let id = publishable_at(&database).unwrap();
    let request = pb::CreateGraphRequest { name: "Plans".into(), id: id.to_string() };
    accounts(&url, &phone.token).create_graph(request).await.unwrap();
    let values = follow_state(&phone_server, id).await.unwrap();
    let target = database.clone();
    let link = tokio::task::spawn_blocking(move || set_follow_state(&target, &values)).await.unwrap().unwrap();
    let path = database.clone();
    let host = tokio::task::spawn_blocking(move || Host::spawn(Graph::open(path).unwrap()).unwrap().0).await.unwrap();
    let sync = |identity: Arc<Identity>| {
        let options = ReplicaOptions {
            check_interval: Some(Duration::from_secs(1)),
            graph: id,
            link,
            sources: vec![],
            server: phone_server.clone(),
            database: database.clone(),
            identity: Some(identity),
        };
        Replica::start(host.clone(), options, "server")
    };
    let refused = sync(stray);
    let state = refused.status();
    eventually("the sync to be refused", || {
        let refused = matches!(&*state.borrow(), Status::Refused { reason } if reason == sealed::LOCKED);
        async move { refused }
    })
    .await;
    let page = on(&host, |graph| graph.create_page("Plans", &["only on the phone".into()]).unwrap()).await;
    drop(refused);

    // Unlocked, It Holds the Account's Key, and the Laptop Gets What Was Only on It.
    let recovered = Arc::new(sealed::recover(&phone_server, Recovery::Kit(words)).await.unwrap());
    let recovered = sealed::account_identity(&phone_server, Some(recovered), |_| panic!("a second key")).await.unwrap();
    let synced = sync(recovered);
    let state = synced.status();
    eventually("the phone's graph to upload", || {
        let done = matches!(*state.borrow(), Status::Online { pending: 0, .. });
        async move { done }
    })
    .await;
    let copy = tempfile::tempdir().unwrap();
    let joined = join_server(&laptop_server, id, &copy.path().join("Plans"), Some(laptop)).await.unwrap();
    let arrived = tokio::task::spawn_blocking(move || Graph::open(joined.database).unwrap().tree(page).is_ok()).await.unwrap();
    assert!(arrived, "the page written while locked reached the laptop");
    drop(synced);
    running.stop().await;
}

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
use kastalia_crypto::{AccountKey, DeviceKey, GraphKey, seal, unlock};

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

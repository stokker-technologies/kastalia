/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Signed member lists, and the links and tokens on them.

/* === Imports === */

// Third Party Imports
use kastalia_crypto::identity::Identity;
use kastalia_crypto::link::{self, LinkSecret};
use kastalia_crypto::members::{Kind, Link, ListedKey, Member, MemberList, Role};
use kastalia_crypto::{AccountKey, Error, GraphKey};

/* === Functions === */

fn list(owner: &AccountKey, member: &AccountKey, link: &LinkSecret) -> MemberList {
    let key = GraphKey::generate(7).unwrap();
    MemberList {
        graph: "g1".into(),
        version: 3,
        owner: "margaret".into(),
        owner_keys: Identity::new(&owner.public(), None),
        owner_name: b"sealed".to_vec(),
        keys: vec![ListedKey::from(&key)],
        members: vec![Member {
            account: "ci".into(),
            kind: Kind::Machine,
            role: Role::Editor,
            keys: Identity::new(&member.public(), None),
            name: b"sealed".to_vec(),
            expires_at: Some(5),
        }],
        links: vec![Link {
            id: link.id(),
            key: link.key().public().fingerprint(),
            role: Role::Viewer,
            expires_at: 9,
            uses: Some(1),
        }],
    }
}

/* === Tests === */

#[test]
fn only_the_owners_list_for_the_graph_counts() {
    let (owner, member) = (AccountKey::generate().unwrap(), AccountKey::generate().unwrap());
    let secret = LinkSecret::generate(owner.public().fingerprint()).unwrap();
    let list = list(&owner, &member, &secret);
    let signed = list.sign(&owner).unwrap();
    let opened = MemberList::open(&signed, "g1", &owner.public().fingerprint()).unwrap();
    assert_eq!(opened, list);
    assert_eq!(opened.member("ci").unwrap().role, Role::Editor);
    assert!(opened.link(&secret.id()).is_some());
    assert_eq!(MemberList::open(&signed, "g2", &owner.public().fingerprint()), Err(Error::Signature));
    assert_eq!(MemberList::open(&signed, "g1", &member.public().fingerprint()), Err(Error::Signature));
    assert_eq!(
        MemberList::open(&list.sign(&member).unwrap(), "g1", &member.public().fingerprint()),
        Err(Error::Signature),
        "it names another owner"
    );
    assert_eq!(opened.epoch(), 7);
    assert!(!opened.names(&GraphKey::generate(7).unwrap()), "a key the owner did not name is not the graph's");
    let mut changed = signed;
    changed[30] ^= 1;
    assert!(MemberList::open(&changed, "g1", &owner.public().fingerprint()).is_err());
}

#[test]
fn a_link_keeps_its_secret_through_its_text_and_vouches_for_who_joined() {
    let owner = AccountKey::generate().unwrap().public().fingerprint();
    let link = LinkSecret::generate(owner).unwrap();
    let text = link.encode();
    assert!(text.bytes().all(|byte| byte.is_ascii_alphanumeric()));
    let read = LinkSecret::decode(&format!(" {} ", text.to_uppercase())).unwrap();
    assert_eq!(read.owner, owner);
    assert_eq!(read.key().public(), link.key().public());
    assert_eq!(link::id(&read.code()), link.id());
    assert!(!text.contains(&link.code()), "the server learns the code, never the secret");

    let anna = Identity::new(&AccountKey::generate().unwrap().public(), None);
    let word = link::join(&read.key(), "g1", "anna", &anna).unwrap();
    link::verify_join(&link.key().public(), "g1", "anna", &anna, &word).unwrap();
    let swapped = Identity::new(&AccountKey::generate().unwrap().public(), None);
    assert!(link::verify_join(&link.key().public(), "g1", "anna", &swapped, &word).is_err());
    assert!(link::verify_join(&link.key().public(), "g2", "anna", &anna, &word).is_err());
}

#[test]
fn a_cut_link_is_refused() {
    let text = LinkSecret::generate(AccountKey::generate().unwrap().public().fingerprint()).unwrap().encode();
    for wrong in [&text[..text.len() - 2], "", "not a link!"] {
        assert!(LinkSecret::decode(wrong).is_err());
    }
}

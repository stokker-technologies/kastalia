/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::{
    cell::RefCell,
    collections::BTreeMap,
    task::{Context, Poll, Waker},
};

// Third Party Imports
use serde_json::{Value, json};

// Local Imports
use crate::{BridgeHost, command, harmos_register, notes::Card};
use kastalia_plugin::*;

/* === Constants === */

const MANIFEST: &str = include_str!("../plugin.toml");

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

#[derive(Default)]
struct Log {
    requests: Vec<Value>,
    badges: Vec<SetBadgeRequest>,
    messages: Vec<ShowMessageRequest>,
    writes: Vec<SetOwnPropertiesRequest>,
    batches: Vec<Vec<String>>,
    reads: usize,
}

struct Fake {
    log: RefCell<Log>,
    cards: Vec<Card>,
    results: BTreeMap<&'static str, Value>,
    malformed: Option<(&'static str, Vec<u8>)>,
    props: Vec<Property>,
    reevaluated: Option<Vec<Card>>,
    second_search: Option<Value>,
    refreshed_note: Option<Value>,
    missing: Option<String>,
    children: BTreeMap<String, Vec<graph::BlockInfo>>,
    offline: bool,
    stale: bool,
    sync: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Default for Fake {
    fn default() -> Self {
        Self {
            log: Default::default(),
            cards: vec![card()],
            props: vec![],
            reevaluated: None,
            second_search: None,
            refreshed_note: None,
            missing: None,
            children: Default::default(),
            offline: false,
            stale: false,
            sync: false,
            malformed: None,
            results: [
                ("version", json!(6)),
                ("modelNames", json!(["Basic"])),
                ("deckNames", json!(["Default"])),
                ("modelFieldNames", json!(["Front", "Back"])),
                ("findNotes", json!([])),
                ("notesInfo", remote("answer")),
                ("canAddNotesWithErrorDetail", json!([{"canAdd":true,"error":null}])),
                ("addNotes", json!([123])),
                ("updateNoteFields", Value::Null),
                ("addTags", Value::Null),
                ("sync", Value::Null),
                ("storeMediaFile", json!("kastalia-one.mp3")),
            ]
            .into(),
        }
    }
}

impl Fake {
    fn run(&self) {
        self.invoke(InvokeCommandRequest {
            block: Some("b".into()),
            ..Default::default()
        });
    }

    fn invoke(&self, request: InvokeCommandRequest) {
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(std::pin::pin!(command::send(self, request)).poll(&mut cx).map(|result| result.unwrap()), Poll::Ready(()));
        let log = self.log.borrow();
        assert_eq!(log.requests[0]["action"], "version");
        assert_eq!(log.messages.len(), 1);
    }

    fn calls(&self, action: &str) -> Vec<Value> {
        self.log.borrow().requests.iter().filter(|r| r["action"] == action).map(|r| r["params"].clone()).collect()
    }

    fn badge(&self) -> SetBadgeRequest {
        self.log.borrow().badges.last().unwrap().clone()
    }

    fn message(&self) -> ShowMessageRequest {
        self.log.borrow().messages[0].clone()
    }

    fn receipt(&self) -> Property {
        self.log.borrow().writes.last().unwrap().changes[0].clone()
    }
}

impl BridgeHost for Fake {}

impl Host<HttpPostJsonRequest> for Fake {
    async fn call(&self, req: HttpPostJsonRequest) -> Result<HttpPostJsonResponse> {
        assert_eq!((req.scheme.as_str(), req.host.as_str(), req.port), ("http", "127.0.0.1", 8765));
        let body: Value = serde_json::from_slice(&req.json).unwrap();
        assert_eq!(body["version"], 6);
        let action = body["action"].as_str().unwrap();
        let manifest = kastalia_plugins::Manifest::parse(MANIFEST).unwrap();
        assert_ne!(action, "multi");
        assert!(manifest.permissions.network[0].restriction().unwrap().1.iter().any(|a| a == action));
        self.log.borrow_mut().requests.push(body.clone());
        if self.offline {
            return Err(Error::Invalid("offline".into()));
        }
        let json = match &self.malformed {
            Some((name, data)) if *name == action => data.clone(),
            _ if action == "findNotes" && self.calls(action).len() == 2 && self.second_search.is_some() => {
                serde_json::to_vec(&json!({"result":self.second_search,"error":null})).unwrap()
            }
            _ if action == "notesInfo" && self.calls(action).len() > 1 && self.refreshed_note.is_some() => {
                serde_json::to_vec(&json!({"result":self.refreshed_note,"error":null})).unwrap()
            }
            _ => serde_json::to_vec(&json!({"result":self.results[action],"error":null})).unwrap(),
        };
        Ok(HttpPostJsonResponse { status: 200, json })
    }
}

impl Host<QueryTypstRequest> for Fake {
    async fn call(&self, req: QueryTypstRequest) -> Result<QueryTypstResponse> {
        assert!(req.blocks.len() <= 100);
        assert_eq!(req.label, "anki-note");
        let mut log = self.log.borrow_mut();
        let cards = if log.batches.is_empty() { &self.cards } else { self.reevaluated.as_ref().unwrap_or(&self.cards) };
        let blocks = req.blocks.iter().map(|block| {
            let own = || cards.iter().filter(|card| card.block == *block);
            TypstValues {
                block: block.clone(),
                values: own()
                    .map(|card| json!({"model":card.model,"deck":card.deck,"fields":card.fields,"tags":card.tags}).to_string())
                    .collect(),
                error: own().find_map(|card| card.error.clone()),
            }
        });
        let blocks = blocks.collect();
        log.batches.push(req.blocks);
        Ok(QueryTypstResponse {
            revision: log.batches.len() as u64,
            blocks,
        })
    }
}

impl Host<GetOwnPropertiesRequest> for Fake {
    async fn call(&self, req: GetOwnPropertiesRequest) -> Result<GetOwnPropertiesResponse> {
        assert_eq!(req.blocks.len(), 1);
        let mut log = self.log.borrow_mut();
        log.reads += 1;
        Ok(GetOwnPropertiesResponse {
            device_key: "local".into(),
            entries: self.props.clone(),
            revision: log.reads as u64 + u64::from(self.stale),
        })
    }
}

impl Host<SetOwnPropertiesRequest> for Fake {
    async fn call(&self, req: SetOwnPropertiesRequest) -> Result<SetOwnPropertiesResponse> {
        let mut log = self.log.borrow_mut();
        log.writes.push(req);
        if self.stale && log.writes.len() == 1 {
            return Err(Error::failure(harmos::Classification::Refused, "stale", "Stale input", ""));
        }
        Ok(SetOwnPropertiesResponse { revision: 3 })
    }
}

impl Host<GetSettingsRequest> for Fake {
    async fn call(&self, _: GetSettingsRequest) -> Result<GetSettingsResponse> {
        Ok(GetSettingsResponse {
            schema: 1,
            values: vec![TypedSetting {
                id: "sync".into(),
                value: Some(typed_setting::Value::Flag(self.sync)),
            }],
        })
    }
}

impl Host<SetBadgeRequest> for Fake {
    async fn call(&self, req: SetBadgeRequest) -> Result<SetBadgeResponse> {
        assert_eq!(req.badge, "sync");
        assert!(req.hover.len() <= 512 && !req.hover.contains(char::is_control));
        if Some(&req.block) == self.missing.as_ref() {
            return Err(Error::failure(harmos::Classification::Refused, "stale", "Stale input", ""));
        }
        self.log.borrow_mut().badges.push(req);
        Ok(SetBadgeResponse {})
    }
}

impl Host<ShowMessageRequest> for Fake {
    async fn call(&self, req: ShowMessageRequest) -> Result<ShowMessageResponse> {
        self.log.borrow_mut().messages.push(req);
        Ok(ShowMessageResponse {})
    }
}

impl Host<graph::GetBlockRequest> for Fake {
    async fn call(&self, req: graph::GetBlockRequest) -> Result<graph::GetBlockResponse> {
        Ok(graph::GetBlockResponse {
            block: Some(graph::BlockInfo {
                child_count: self.children.get(&req.block).map_or(0, |v| v.len() as u32),
                id: req.block,
                ..Default::default()
            }),
        })
    }
}

impl Host<graph::ListChildrenRequest> for Fake {
    async fn call(&self, req: graph::ListChildrenRequest) -> Result<graph::ListChildrenResponse> {
        Ok(graph::ListChildrenResponse {
            blocks: self.children[&req.parent].clone(),
        })
    }
}

impl Host<ReadAttachmentRequest> for Fake {
    async fn call(&self, req: ReadAttachmentRequest) -> Result<ReadAttachmentResponse> {
        assert_eq!((req.block.as_str(), req.file_id.as_str()), ("child", "recording"));
        Ok(ReadAttachmentResponse {
            name: "kastalia-one.mp3".into(),
            data: vec![1, 2, 3],
            media_type: "audio/mpeg".into(),
            sha256: "hash".into(),
        })
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn card() -> Card {
    Card {
        block: "b".into(),
        key: "0".into(),
        model: "Basic".into(),
        deck: "Default".into(),
        fields: [("Front".into(), "question".into()), ("Back".into(), "answer".into())].into(),
        tags: vec!["learn".into()],
        ..Default::default()
    }
}

fn remote(back: &str) -> Value {
    json!([{"noteId":123,"modelName":"Basic","fields":{"Front":{"order":0,"value":"question"},"Back":{"order":1,"value":back}},"tags":["learn"]}])
}

/* === Tests === */

#[test]
fn registered_permissions_match_fake() {
    let manifest = kastalia_plugins::Manifest::parse(MANIFEST).unwrap();
    let metadata = harmos_register().metadata().unwrap();
    assert_eq!(manifest.guest, metadata.id);
    assert_eq!(manifest.version.to_string(), metadata.version);
    let declarations = metadata.declarations.unwrap();
    assert_eq!(declarations.sections.len(), 1);
    assert_eq!(declarations.sections[0].r#type, "harmos.model.v1.SettingsDeclarations");
    let settings: harmos::SettingsDeclarations = harmos::encoding::Message::decode(declarations.sections[0].payload.as_slice()).unwrap();
    let schema = manifest.contributes.settings.unwrap();
    assert_eq!(schema.schema, 1);
    assert_eq!(schema.fields.len(), 1);
    assert_eq!(settings.values.len(), 1);
    assert_eq!(settings.values[0].name, schema.fields[0].id);
    assert_eq!(settings.values[0].title, schema.fields[0].title);
    assert_eq!(settings.values[0].default.as_ref().unwrap().value, Some(harmos::setting_value::Value::Flag(false)));
    assert_eq!(metadata.requirements.len(), 10);
    let mut actions = manifest.permissions.network[0].restriction().unwrap().1.to_vec();
    actions.sort();
    assert_eq!(actions, Fake::default().results.keys().copied().collect::<Vec<_>>());
    assert!(!actions.iter().any(|s| s == "multi"));
}

#[test]
fn creates_new_note_and_receipt() {
    let fake = Fake::default();
    fake.run();
    assert_eq!(fake.calls("canAddNotesWithErrorDetail"), fake.calls("addNotes"));
    assert_eq!(fake.calls("addNotes")[0]["notes"][0]["fields"], json!(card().fields));
    assert_eq!(fake.log.borrow().badges[0].state(), BadgeState::New);
    assert_eq!(fake.badge().state(), BadgeState::Sent);
    assert_eq!(fake.badge().hover, "Sent to Anki");
    let receipt = fake.receipt();
    assert_eq!((receipt.device_key.as_str(), receipt.card_key.as_str()), ("local", "0"));
    let data: Value = serde_json::from_str(receipt.value.as_ref().unwrap()).unwrap();
    assert_eq!(data["note"], 123);
    assert_eq!(data["hash"].as_str().unwrap().len(), 64);
    assert!(fake.calls("sync").is_empty());
    assert!(fake.message().text.contains("1 new"));
}

#[test]
fn updates_only_changed_fields_and_adds_only_missing_tags() {
    let mut fake = Fake::default();
    fake.results.insert("findNotes", json!([123]));
    let mut note = remote("old");
    note[0]["fields"]["Private"] = json!({"order":2,"value":"leave me"});
    note[0]["tags"] = json!(["learn", "private"]);
    fake.results.insert("notesInfo", note);
    fake.cards[0].tags.push("extra".into());
    fake.run();
    assert_eq!(fake.calls("updateNoteFields"), [json!({"note":{"id":123,"fields":{"Back":"answer"}}})]);
    assert_eq!(fake.calls("addTags"), [json!({"notes":[123],"tags":"extra"})]);
    assert!(fake.message().text.contains("1 updated"));
}

#[test]
fn unchanged_local_id_needs_no_write() {
    let first = Fake::default();
    first.run();
    let fake = Fake {
        props: vec![first.receipt()],
        ..Default::default()
    };
    fake.run();
    assert!(fake.calls("findNotes").is_empty());
    assert!(fake.calls("updateNoteFields").is_empty());
    assert!(fake.calls("addTags").is_empty());
    assert!(fake.log.borrow().writes.is_empty());
    assert_eq!(fake.badge().state(), BadgeState::Sent);
    assert!(fake.message().text.contains("1 unchanged"));
}

#[test]
fn changed_on_both_sides_is_reported() {
    let first = Fake::default();
    first.run();
    let mut fake = Fake {
        props: vec![first.receipt()],
        ..Default::default()
    };
    fake.cards[0].fields.insert("Back".into(), "local".into());
    fake.results.insert("notesInfo", remote("remote"));
    fake.run();
    assert_eq!(fake.calls("updateNoteFields")[0]["note"]["fields"], json!({"Back":"local"}));
    assert!(fake.message().text.contains("overwriting edits made in Anki"));
    assert_eq!(fake.message().severity(), Severity::Warning);
}

#[test]
fn local_and_peer_receipts_require_a_matching_snapshot_or_first_field() {
    let first = Fake::default();
    first.run();
    let mut peer = first.receipt();
    for device in ["local", "other"] {
        peer.device_key = device.into();
        for (front, model, accepted) in [("question", "Basic", true), ("other", "Basic", false), ("question", "Cloze", false)] {
            let mut fake = Fake {
                props: vec![peer.clone()],
                ..Default::default()
            };
            let mut note = remote("remote change");
            note[0]["fields"]["Front"]["value"] = json!(front);
            note[0]["modelName"] = json!(model);
            fake.results.insert("notesInfo", note);
            fake.cards[0].fields.insert("Back".into(), "edited".into());
            fake.run();
            assert_eq!(fake.calls("notesInfo"), [json!({"notes":[123]})]);
            assert_eq!(fake.calls("findNotes").is_empty(), accepted);
            assert_eq!(fake.calls("updateNoteFields").len(), usize::from(accepted));
            assert_eq!(fake.receipt().device_key, "local");
        }
    }
}

#[test]
fn local_missing_then_search() {
    let first = Fake::default();
    first.run();
    let mut fake = Fake {
        props: vec![first.receipt()],
        ..Default::default()
    };
    fake.results.insert("notesInfo", json!([{}]));
    fake.run();
    assert_eq!(fake.calls("findNotes").len(), 1);
    assert_eq!(fake.calls("addNotes").len(), 1);
}

#[test]
fn escapes_search_terms() {
    assert_eq!(
        crate::anki::query("My_Type", "A::B", "F*oo", r#"a" \*_:b"#),
        r#""note:My\_Type" "deck:A\:\:B" -"deck:A\:\:B::*" "F\*oo:a\" \\\*\_\:b""#
    );
    let fake = Fake::default();
    fake.run();
    assert_eq!(fake.calls("findNotes")[0]["query"], r#""note:Basic" "deck:Default" -"deck:Default::*" "Front:question""#);
}

#[test]
fn ambiguous_search_cannot_mutate_anki() {
    let mut fake = Fake::default();
    fake.results.insert("findNotes", json!([123, 124]));
    fake.run();
    assert!(fake.badge().hover.contains("Several Anki notes match"));
    assert_eq!(fake.badge().state(), BadgeState::Error);
    assert!(fake.calls("addNotes").is_empty());
    assert!(fake.calls("updateNoteFields").is_empty());
    assert!(fake.log.borrow().writes.is_empty());
}

#[test]
fn missing_field_deck_or_model() {
    for (action, value, name) in
        [("modelNames", json!([]), "Basic"), ("deckNames", json!([]), "Default"), ("modelFieldNames", json!(["Front"]), "Back")]
    {
        let mut fake = Fake::default();
        fake.results.insert(action, value);
        fake.run();
        assert_eq!(fake.badge().state(), BadgeState::Error);
        assert!(fake.badge().hover.contains(name));
        assert!(fake.calls("findNotes").is_empty());
    }
}

#[test]
fn offline_waits_and_old_version_refuses() {
    let fake = Fake {
        offline: true,
        sync: true,
        ..Default::default()
    };
    fake.run();
    assert_eq!(fake.badge().state(), BadgeState::Waiting);
    assert!(fake.message().text.contains("Open Anki with AnkiConnect, then run Send to Anki again."));
    assert!(fake.message().text.contains("API keys"));
    assert_eq!(fake.log.borrow().requests.len(), 1);
    let mut old = Fake::default();
    old.results.insert("version", json!(5));
    old.run();
    assert_eq!(old.badge().state(), BadgeState::Error);
    assert!(old.message().text.contains("version 6"));
    assert_eq!(old.log.borrow().requests.len(), 1);
}

#[test]
fn errors_are_bounded_and_skipped() {
    let mut fake = Fake::default();
    fake.cards[0].error = Some(format!("unknown function\n{}", "漢".repeat(300)));
    fake.run();
    assert_eq!(fake.badge().state(), BadgeState::Error);
    assert!(fake.badge().hover.starts_with("unknown function "));
    assert_eq!(fake.log.borrow().requests.len(), 1);
}

#[test]
fn retries_only_bookkeeping_and_syncs_once() {
    let fake = Fake {
        stale: true,
        sync: true,
        ..Default::default()
    };
    fake.run();
    let log = fake.log.borrow();
    assert_eq!(log.reads, 2);
    assert_eq!(log.batches, [vec!["b"], vec!["b"]]);
    assert_eq!(log.writes[0].expected_revision, 1);
    assert_eq!(log.writes[1].expected_revision, 2);
    assert_eq!(fake.calls("addNotes").len(), 1);
    assert_eq!(fake.calls("sync").len(), 1);
    assert_eq!(log.requests.last().unwrap()["action"], "sync");
}

#[test]
fn protects_audio_even_when_card_names_it() {
    let mut fake = Fake::default();
    fake.results.insert("modelFieldNames", json!(["Front", "Back", "aUdIo"]));
    fake.results.insert("findNotes", json!([123]));
    let mut note = remote("answer");
    note[0]["fields"]["aUdIo"] = json!({"order":2,"value":"[sound:old.mp3]"});
    fake.results.insert("notesInfo", note);
    fake.cards[0].fields.insert("aUdIo".into(), "replacement".into());
    fake.run();
    assert!(fake.calls("updateNoteFields").is_empty());
    assert!(fake.calls("storeMediaFile").is_empty());
    assert!(fake.message().text.contains("1 unchanged"));
}

fn with_recording() -> Fake {
    let mut fake = Fake::default();
    fake.results.insert("modelFieldNames", json!(["Front", "Back", "Audio"]));
    fake.children.insert(
        "b".into(),
        vec![graph::BlockInfo {
            id: "child".into(),
            files: vec![graph::File {
                id: "recording".into(),
                name: "kastalia-one.mp3".into(),
                mime: "audio/mpeg".into(),
                size: 3,
                hash: "hash".into(),
            }],
            ..Default::default()
        }],
    );
    fake
}

#[test]
fn uploads_direct_child_recording() {
    let mut fake = with_recording();
    fake.results.insert("storeMediaFile", json!("kastalia-one-1.mp3"));
    fake.run();
    assert_eq!(fake.calls("storeMediaFile"), [json!({"filename":"kastalia-one.mp3","data":"AQID","deleteExisting":false})]);
    assert_eq!(fake.calls("addNotes")[0]["notes"][0]["fields"]["Audio"], "[sound:kastalia-one-1.mp3]");
    assert!(fake.calls("canAddNotesWithErrorDetail")[0]["notes"][0]["fields"].get("Audio").is_none());
}

#[test]
fn rejected_add_never_uploads() {
    let mut fake = with_recording();
    fake.results.insert("canAddNotesWithErrorDetail", json!([{"canAdd":false}]));
    fake.run();
    assert_eq!(fake.badge().state(), BadgeState::Error);
    assert!(fake.calls("storeMediaFile").is_empty());
}

#[test]
fn page_walk_batches_and_keeps_outline_order() {
    let mut fake = Fake::default();
    fake.children.insert(
        "page".into(),
        vec![graph::BlockInfo {
            id: "parent".into(),
            child_count: 100,
            ..Default::default()
        }],
    );
    fake.children.insert("parent".into(), (0..100).map(|i| graph::BlockInfo { id: i.to_string(), ..Default::default() }).collect());
    fake.invoke(InvokeCommandRequest {
        page: Some("page".into()),
        surface: Surface::Page as i32,
        ..Default::default()
    });
    let log = fake.log.borrow();
    assert_eq!(log.batches.len(), 2);
    assert_eq!(log.batches[0][0], "parent");
    assert_eq!(log.batches[1], ["99"]);
}

#[test]
fn selection_wins_and_later_success_does_not_clear_error() {
    let mut fake = Fake::default();
    fake.cards[0].fields.insert("Unknown".into(), "x".into());
    fake.cards.push(Card { key: "1".into(), ..card() });
    fake.invoke(InvokeCommandRequest {
        selection: vec!["b".into()],
        block: Some("focus".into()),
        page: Some("page".into()),
        surface: Surface::Page as i32,
        ..Default::default()
    });
    assert_eq!(fake.receipt().card_key, "1");
    assert_eq!(fake.badge().state(), BadgeState::Error);
    for action in ["modelNames", "deckNames", "modelFieldNames"] {
        assert_eq!(fake.calls(action).len(), 1);
    }
}

#[test]
fn bad_responses_never_create_a_link() {
    for (action, data) in [
        ("findNotes", b"invalid".to_vec()),
        ("findNotes", br#"{"result":[]}"#.to_vec()),
        ("findNotes", br#"{"result":[],"error":"denied"}"#.to_vec()),
        ("findNotes", vec![b' '; 4 * 1024 * 1024 + 1]),
        ("canAddNotesWithErrorDetail", br#"{"result":[{"canAdd":false}],"error":null}"#.to_vec()),
        ("addNotes", br#"{"result":[null],"error":null}"#.to_vec()),
    ] {
        let fake = Fake {
            malformed: Some((action, data)),
            ..Default::default()
        };
        fake.run();
        assert_eq!(fake.badge().state(), BadgeState::Error);
        assert!(fake.log.borrow().writes.is_empty());
        if action != "addNotes" {
            assert!(fake.calls("addNotes").is_empty());
        }
    }
}

#[test]
fn mismatched_search_result_cannot_overwrite_another_note() {
    let mut fake = Fake::default();
    fake.results.insert("findNotes", json!([123]));
    let mut unrelated = remote("unrelated");
    unrelated[0]["fields"]["Front"]["value"] = json!("another question");
    fake.results.insert("notesInfo", unrelated);
    fake.run();
    assert_eq!(fake.badge().state(), BadgeState::Error);
    assert!(fake.calls("updateNoteFields").is_empty());
    assert!(fake.log.borrow().writes.is_empty());
}

#[test]
fn malformed_note_cannot_mask_audio_or_trigger_a_fallback_add() {
    let first = Fake::default();
    first.run();
    for body in [
        r#"{"result":[],"error":null}"#,
        r#"{"result":[{"noteId":456,"modelName":"Basic","tags":[],"fields":{"Front":{"order":0,"value":"a"},"Back":{"order":1,"value":"b"}}}],"error":null}"#,
        r#"{"result":[{"noteId":123,"modelName":"Basic","tags":[],"fields":{"Front":{"order":0,"value":"a"},"Back":{"order":1,"value":"b"},"Audio":{"order":2,"value":"music"},"Audio":{"order":2,"value":""}}}],"error":null}"#,
    ] {
        let fake = Fake {
            props: vec![first.receipt()],
            malformed: Some(("notesInfo", body.as_bytes().to_vec())),
            ..Default::default()
        };
        fake.run();
        assert_eq!(fake.badge().state(), BadgeState::Error);
        assert!(fake.calls("findNotes").is_empty());
        assert!(fake.calls("addNotes").is_empty());
        assert!(fake.calls("updateNoteFields").is_empty());
    }
}

#[test]
fn empty_existing_audio_gets_a_recording_only_once() {
    let mut fake = with_recording();
    fake.results.insert("findNotes", json!([123]));
    let mut note = remote("answer");
    note[0]["fields"]["Audio"] = json!({"order":2,"value":""});
    fake.results.insert("notesInfo", note);
    fake.run();
    assert_eq!(fake.calls("updateNoteFields")[0]["note"]["fields"], json!({"Audio":"[sound:kastalia-one.mp3]"}));
    let mut peer = fake.receipt();
    peer.device_key = "peer".into();
    fake.props.push(peer);
    fake.log = RefCell::default();
    fake.results.get_mut("notesInfo").unwrap()[0]["fields"]["Audio"]["value"] = json!("[sound:kastalia-one.mp3]");
    fake.run();
    assert!(fake.calls("findNotes").is_empty());
    assert!(fake.calls("storeMediaFile").is_empty());
    assert!(fake.calls("updateNoteFields").is_empty());
    assert!(fake.message().text.contains("1 unchanged"));
}

#[test]
fn concurrent_audio_is_preserved_after_upload() {
    let mut fake = with_recording();
    fake.results.insert("findNotes", json!([123]));
    let mut note = remote("old");
    note[0]["fields"]["Audio"] = json!({"order":2,"value":""});
    fake.results.insert("notesInfo", note.clone());
    note[0]["fields"]["Audio"]["value"] = json!("new recording");
    fake.refreshed_note = Some(note);
    fake.run();
    assert_eq!(fake.calls("storeMediaFile").len(), 1);
    assert_eq!(fake.calls("notesInfo").len(), 2);
    assert_eq!(fake.calls("updateNoteFields")[0]["note"]["fields"], json!({"Back":"answer"}));
}

#[test]
fn malformed_field_objects_are_rejected() {
    for field in [json!(["", 2]), json!([""]), json!({"value":""}), json!({"value":42,"order":2}), json!({"value":"","order":"2"})] {
        let mut fake = with_recording();
        fake.results.insert("findNotes", json!([123]));
        fake.results.get_mut("notesInfo").unwrap()[0]["fields"]["Audio"] = field;
        fake.run();
        assert_eq!(fake.badge().state(), BadgeState::Error);
        assert!(fake.calls("storeMediaFile").is_empty());
        assert!(fake.log.borrow().writes.is_empty());
    }
}

#[test]
fn a_single_card_can_change_deck_and_first_field_on_a_peer() {
    let first = Fake::default();
    first.run();
    let mut peer = first.receipt();
    peer.device_key = "peer".into();
    let mut fake = Fake { props: vec![peer], ..Default::default() };
    fake.cards[0].deck = "New".into();
    fake.cards[0].fields.insert("Front".into(), "edited".into());
    fake.results.insert("deckNames", json!(["New"]));
    fake.run();
    assert!(fake.calls("findNotes").is_empty());
    assert_eq!(fake.calls("updateNoteFields")[0]["note"]["fields"], json!({"Front":"edited"}));
    assert!(!fake.message().text.contains("overwriting"));
}

#[test]
fn inserted_card_cannot_inherit_the_previous_position() {
    let first = Fake::default();
    first.run();
    let mut fake = Fake {
        props: vec![first.receipt()],
        second_search: Some(json!([123])),
        ..Default::default()
    };
    fake.results.insert("addNotes", json!([456]));
    fake.cards[0].fields.insert("Front".into(), "inserted".into());
    fake.cards.push(Card { key: "1".into(), ..card() });
    fake.run();
    assert_eq!(fake.calls("findNotes").len(), 2);
    assert_eq!(fake.calls("notesInfo"), [json!({"notes":[123]})]);
    assert!(fake.calls("updateNoteFields").is_empty());
    let log = fake.log.borrow();
    assert_eq!(log.writes.len(), 2);
    for (write, key, id) in [(&log.writes[0], "0", 456), (&log.writes[1], "1", 123)] {
        assert_eq!(write.changes[0].card_key, key);
        assert_eq!(crate::properties::Receipt::parse(&write.changes[0]).unwrap().note, id);
    }
    assert_eq!(fake.badge().state(), BadgeState::Sent);
}

#[test]
fn a_new_note_can_only_be_claimed_once_across_blocks() {
    let mut fake = Fake {
        second_search: Some(json!([123])),
        ..Default::default()
    };
    let mut second = Card { block: "second".into(), ..card() };
    second.fields.insert("Back".into(), "replacement".into());
    fake.cards.push(second);
    fake.invoke(InvokeCommandRequest {
        selection: vec!["b".into(), "second".into()],
        ..Default::default()
    });
    assert!(fake.calls("updateNoteFields").is_empty());
    assert_eq!(fake.log.borrow().writes.len(), 1);
    assert_eq!(fake.badge().state(), BadgeState::Error);
    assert_eq!(fake.badge().hover, "Another card in this send matches the same Anki note");
}

#[test]
fn edited_or_removed_card_does_not_receive_a_retried_receipt() {
    for notes in [vec![], vec![Card { deck: "Other".into(), ..card() }]] {
        let fake = Fake {
            stale: true,
            reevaluated: Some(notes),
            ..Default::default()
        };
        fake.run();
        assert_eq!(fake.calls("addNotes").len(), 1);
        assert_eq!(fake.log.borrow().writes.len(), 1);
        assert_eq!(fake.log.borrow().writes[0].expected_revision, 1);
        assert_eq!(fake.badge().state(), BadgeState::Changed);
        assert_eq!(fake.badge().hover, "Edited while sending; send again");
    }
}

#[test]
fn missing_block_does_not_stop_the_next_card_or_sync() {
    let mut fake = Fake {
        missing: Some("gone".into()),
        sync: true,
        ..Default::default()
    };
    fake.cards.insert(
        0,
        Card {
            block: "gone".into(),
            error: Some("block not found".into()),
            ..Default::default()
        },
    );
    fake.invoke(InvokeCommandRequest {
        selection: vec!["gone".into(), "b".into()],
        ..Default::default()
    });
    assert_eq!(fake.badge().state(), BadgeState::Sent);
    assert_eq!(fake.calls("sync").len(), 1);
    assert_eq!(fake.receipt().block, "b");
}

#[test]
fn prose_clears_a_previous_badge() {
    let fake = Fake { cards: vec![], ..Default::default() };
    fake.run();
    assert_eq!(fake.badge().state(), BadgeState::Clear);
}

#[test]
fn responses_up_to_the_host_limit_are_accepted() {
    for extra in [0, 1] {
        let mut body = serde_json::to_vec(&json!({"result":remote(&"x".repeat(600_000)),"error":null})).unwrap();
        body.resize(4 * 1024 * 1024 + extra, b' ');
        let mut fake = Fake {
            malformed: Some(("notesInfo", body)),
            ..Default::default()
        };
        fake.results.insert("findNotes", json!([123]));
        fake.run();
        assert_eq!(fake.calls("updateNoteFields").len(), usize::from(extra == 0));
    }
}

#[test]
fn legacy_receipts_require_a_new_search() {
    let mut fake = Fake::default();
    fake.props.push(Property {
        block: "b".into(),
        card_key: "0".into(),
        device_key: "local".into(),
        value: Some(json!({"v":1, "note":123, "hash":"0".repeat(64)}).to_string()),
    });
    fake.run();
    assert!(fake.calls("notesInfo").is_empty());
    assert_eq!(fake.calls("findNotes").len(), 1);
    assert!(crate::properties::Receipt::parse(&fake.receipt()).is_some());
}

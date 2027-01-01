/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Package, authorization and guest lifecycle tests.

/* === Imports === */

use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use kastalia_domain::{NodeId, plugin::SettingKey};
use kastalia_engine::{Graph, Host, Outline, model::BlockInfo};
use kastalia_protocol::plugin::v1::{BadgeState, InvokeCommandRequest, Severity, Surface};
use kastalia_runtime::{LinkState as _, Workspace};
use tempfile::TempDir;
use zip::write::SimpleFileOptions;

use crate::grants::{Plugin, Registry, Release};
use crate::host;
use crate::package::{COMPONENT, MIB, Package};
use crate::runtime::{Diagnostic, Error, EvaluationContext, Manager, TypstEvaluator};
use crate::{Manifest, Value};

/* === Constants === */

// Exercise a package name that would collide with the manager's own registry.
const ID: &str = "registry.json";
const SOURCE: &str = r#"
id="registry.json"
guest="fixture"
name="Fixture"
version="1.0.0"
module="test.wasm"
api=1
[[contributes.commands]]
id="say"
title="Message"
surfaces=["palette"]
[[contributes.commands]]
id="settings"
title="Settings"
surfaces=["palette"]
[[contributes.commands]]
id="spin"
title="Loop"
surfaces=["palette"]
[contributes.settings]
schema=1
fields=[{id="deck", title="Deck", type="text", default="Default"}]
"#;

/* === Private Functions === */

fn temp() -> TempDir {
    tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target")).unwrap()
}

fn archive(source: &str, component: &[u8], extra: &[&str], link: bool) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("plugin.toml", options).unwrap();
    zip.write_all(source.as_bytes()).unwrap();
    zip.start_file("test.wasm", options).unwrap();
    zip.write_all(component).unwrap();
    for name in extra {
        zip.start_file(*name, options).unwrap();
    }
    if link {
        zip.add_symlink("link", "../target", options).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn command(name: &str) -> InvokeCommandRequest {
    InvokeCommandRequest {
        command: name.into(),
        surface: Surface::Palette as i32,
        block: Some("plugin:spoof".into()),
        ..Default::default()
    }
}

/* === Tests === */

#[test]
fn archive_attacks() {
    let dir = temp();
    let path = dir.path().join("dev.kastalia-plugin");
    let read = |bytes: Vec<u8>| {
        fs::write(&path, bytes).unwrap();
        Package::read(&path)
    };
    assert_eq!(read(archive(SOURCE, b"module", &[], false)).unwrap().component, b"module");
    for attack in ["../escape", "a/../escape", "/absolute", "C:ads", r"..\escape", "PLUGIN.toml", "Test.wasm", "nul.txt", "file."] {
        assert!(read(archive(SOURCE, b"", &[attack], false)).is_err(), "{attack}");
    }
    let mut duplicate = archive(SOURCE, b"", &["tEst.wasm"], false);
    for start in 0..duplicate.len() - 9 {
        if &duplicate[start..start + 9] == b"tEst.wasm" {
            duplicate[start + 1] = b'e';
        }
    }
    assert!(read(duplicate).is_err());
    assert!(read(archive(SOURCE, b"", &[], true)).is_err());
    let mut bomb = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let deflated = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    bomb.start_file("plugin.toml", deflated).unwrap();
    bomb.write_all(SOURCE.as_bytes()).unwrap();
    bomb.start_file("test.wasm", deflated).unwrap();
    bomb.write_all(&vec![0; MIB]).unwrap();
    assert!(matches!(read(bomb.finish().unwrap().into_inner()), Err(Error::Invalid("zip expansion limit"))));
    assert!(!dir.path().join("escape").exists());
}

#[test]
fn typst_library() {
    let dir = temp();
    let path = dir.path().join("dev.kastalia-plugin");
    let source = format!("{SOURCE}\n[contributes.typst]\ntitle='Cards'\nfile='cards.typ'");
    fs::write(&path, archive(&source, b"module", &[], false)).unwrap();
    assert!(matches!(Package::read(&path), Err(Error::Invalid("missing Typst library"))));
    fs::write(&path, archive(&source, b"module", &["cards.typ"], false)).unwrap();
    let empty = Package::read(&path).unwrap();
    assert_eq!(empty.library.as_deref(), Some(""));
    empty.stage(dir.path()).unwrap();
    let staged = dir.path().join(empty.digest());
    assert_eq!(Package::read(&staged).unwrap().digest(), empty.digest());
    fs::write(staged.join("cards.typ"), "#let card(body) = body").unwrap();
    assert_ne!(Package::read(&staged).unwrap().digest(), empty.digest(), "approval covers the library");
}

#[test]
fn records_of_older_versions() {
    let root = temp();
    let mut registry = Registry::open(root.path(), "local", "graph").unwrap();
    for id in ["org.kept", "org.changed"] {
        let mut manifest = preferences();
        manifest.id = id.into();
        manifest.guest = id.replace('.', "_");
        let release = Release {
            manifest,
            digest: "a".repeat(64),
            incompatible: None,
        };
        registry.save(id, Some(Plugin::new(release).unwrap())).unwrap();
    }
    let path = registry.packages().with_file_name("registry.json");
    drop(registry);
    let mut stored: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    stored["org.kept"]["current"]["manifest"]["permissions"]["evaluated_anki_notes"] = false.into();
    stored["org.changed"]["current"]["manifest"]["permissions"]["evaluated_anki_notes"] = true.into();
    fs::write(&path, stored.to_string()).unwrap();
    let registry = Registry::open(root.path(), "local", "graph").unwrap();
    assert!(registry.get("org.kept").is_ok() && registry.get("org.changed").is_err());
    assert!(matches!(registry.unreadable.as_slice(), [(id, _)] if id == "org.changed"));
}

#[test]
fn directory_limits() {
    let dir = temp();
    let path = dir.path().join("dev.kastalia-plugin");
    for zip64 in [false, true] {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        if zip64 {
            zip.set_raw_zip64_extensible_data_sector(Box::default());
        }
        for n in 0..257 {
            zip.start_file(n.to_string(), SimpleFileOptions::default()).unwrap();
        }
        let mut bytes = zip.finish().unwrap().into_inner();
        // A corrupt entry would fail parsing if the limit were applied too late.
        let second = bytes.windows(4).enumerate().filter(|(_, sig)| *sig == b"PK\x01\x02").nth(1).unwrap().0;
        bytes[second] = 0;
        if zip64 {
            assert!(bytes.windows(4).any(|sig| sig == b"PK\x06\x06"));
            let end = bytes.len() - 22;
            bytes[end + 8..end + 12].fill(0xff);
        }
        fs::write(&path, bytes).unwrap();
        assert!(matches!(Package::read(&path), Err(Error::Invalid("too many zip entries"))));
    }
}

#[test]
fn size_limits() {
    let dir = temp();
    fs::write(dir.path().join("plugin.toml"), SOURCE).unwrap();
    fs::File::create(dir.path().join("test.wasm")).unwrap().set_len(COMPONENT as u64 + 1).unwrap();
    assert!(Package::read(dir.path()).is_err());
    let archive = dir.path().join("dev.kastalia-plugin");
    fs::File::create(&archive).unwrap().set_len(32 * MIB as u64 + 1).unwrap();
    assert!(Package::read(&archive).is_err());
    let limits = host::limits();
    assert_eq!(limits.component_bytes.get(), 16 * MIB);
    assert_eq!(limits.memory_bytes.get(), 64 * MIB);
    assert_eq!(limits.memories.get(), 1);
    assert_eq!(limits.fuel.get(), 100_000_000);
}

#[test]
fn local_authority() {
    let root = temp();
    let source = temp();
    let manifest = source.path().join("plugin.toml");
    fs::write(&manifest, SOURCE).unwrap();
    fs::write(source.path().join("test.wasm"), b"module").unwrap();
    let package = Package::read(source.path()).unwrap();
    let mut registry = Registry::open(root.path(), "local", "graph").unwrap();
    let mut plugin = Plugin::new(Release::new(&package)).unwrap();
    let key = plugin.device_key.clone();
    assert_eq!(key.len(), 32);
    let digest = package.digest();
    assert!(!plugin.approved());
    plugin.approve(&digest).unwrap();
    plugin.grant.as_mut().unwrap().publisher = Some("signed".into());
    assert!(!plugin.approved());
    plugin.grant.as_mut().unwrap().publisher = None;
    assert!(plugin.approved());
    fs::write(manifest, format!("{SOURCE}\n[permissions]\ngraph='write'")).unwrap();
    let wider = Package::read(source.path()).unwrap();
    plugin.pending = Some(Release::new(&wider));
    assert!(plugin.approve(&digest).is_err());
    assert_eq!(plugin.current.manifest.permissions.graph, None);
    plugin.approve(&wider.digest()).unwrap();
    assert_eq!(plugin.previous.as_ref().unwrap().digest, digest);
    plugin.current.manifest.permissions.attachments = Some(crate::Attachments::Read);
    assert!(!plugin.approved());
    plugin.current.manifest.permissions.attachments = None;
    registry.save(ID, Some(plugin)).unwrap();
    drop(registry);
    let reopened = Registry::open(root.path(), "local", "graph").unwrap();
    assert_eq!(reopened.get(ID).unwrap().device_key, key);
    assert!(reopened.get(ID).unwrap().approved());
    for (local, graph) in [("copy", "graph"), ("local", "other")] {
        assert!(Registry::open(root.path(), local, graph).unwrap().plugins.is_empty());
    }
}

async fn open_missing_snapshot(root: &Path, workspace: &Workspace) -> Manager {
    let source = temp();
    fs::write(source.path().join("plugin.toml"), SOURCE).unwrap();
    fs::write(source.path().join("test.wasm"), b"module").unwrap();
    let package = Package::read(source.path()).unwrap();
    let mut plugin = Plugin::new(Release::new(&package)).unwrap();
    plugin.approve(&package.digest()).unwrap();
    plugin.enabled = true;
    let graph_id = workspace.store().graph_id().to_string();
    let mut registry = Registry::open(root, "here", &graph_id).unwrap();
    registry.save(ID, Some(plugin)).unwrap();
    drop(registry);

    let (manager, _) = Manager::open_with_secrets(
        root.into(),
        "here".into(),
        workspace.plugin_settings(),
        kastalia_engine::Host::channel().0,
        unrestricted(true),
        std::sync::Arc::new(kastalia_registry::Session::default()),
        std::sync::Arc::new(crate::runtime::UnavailableEvaluator),
    )
    .await
    .unwrap();
    manager
}

#[test]
fn running_requires_host() {
    let root = temp();
    let workspace = Workspace::open_in_memory().unwrap();
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        let manager = open_missing_snapshot(root.path(), &workspace).await;
        assert!(manager.list().await[0].enabled);
        assert!(manager.running().await.is_empty());
        manager.close().await.unwrap();
    });
}

#[test]
fn broken_startup() {
    let root = temp();
    let workspace = Workspace::open_in_memory().unwrap();
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        let manager = open_missing_snapshot(root.path(), &workspace).await;
        assert!(matches!(manager.take_diagnostics().await.as_slice(),
            [Diagnostic::Startup { package, error: Error::Io(_) }] if package == ID));
        assert!(matches!(manager.invoke(ID, command("say")).await, Err(Error::Denied(_))));
        // Pruning a missing directory fails after commit. The change still succeeded.
        manager.disable(ID).await.unwrap();
        assert!(matches!(manager.take_diagnostics().await.as_slice(),
            [Diagnostic::Files { package, .. }] if package == ID));
        assert!(!manager.list().await[0].enabled);
        manager.uninstall(ID).await.unwrap();
        manager.close().await.unwrap();
    });
}

#[test]
fn incompatible_releases() {
    let root = temp();
    let workspace = Workspace::open_in_memory().unwrap();
    let mut registry = Registry::open(root.path(), "here", &workspace.store().graph_id().to_string()).unwrap();
    let release = |manifest, digit: &str| Release {
        manifest,
        digest: digit.repeat(64),
        incompatible: None,
    };
    let mut old = preferences();
    old.contributes.settings.as_mut().unwrap().fields[0].default = Value::Text("x".repeat(4095));
    let mut installed = Plugin::new(release(old, "a")).unwrap();
    installed.approve(&"a".repeat(64)).unwrap();
    installed.enabled = true;
    registry.save(ID, Some(installed)).unwrap();
    let package = registry.packages().join(ID);
    fs::create_dir_all(&package).unwrap();

    let mut valid = preferences();
    valid.id = "other.plugin".into();
    valid.guest = "other".into();
    let mut other = Plugin::new(release(valid.clone(), "b")).unwrap();
    other.approve(&"b".repeat(64)).unwrap();
    other.enabled = true;
    let fields = &mut valid.contributes.settings.as_mut().unwrap().fields;
    while fields.len() < 33 {
        fields.push(crate::Setting {
            id: format!("field_{}", fields.len()),
            ..fields[0].clone()
        });
    }
    other.pending = Some(release(valid.clone(), "c"));
    other.previous = Some(release(valid, "d"));
    registry.save("other.plugin", Some(other)).unwrap();
    drop(registry);

    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        let (manager, _) = Manager::open_with_secrets(
            root.path().into(),
            "here".into(),
            workspace.plugin_settings(),
            kastalia_engine::Host::channel().0,
            unrestricted(true),
            std::sync::Arc::new(kastalia_registry::Session::default()),
            std::sync::Arc::new(crate::runtime::UnavailableEvaluator),
        )
        .await
        .unwrap();
        let diagnostics = manager.take_diagnostics().await;
        assert_eq!(diagnostics.iter().filter(|d| matches!(d, Diagnostic::Incompatible { .. })).count(), 3);
        // Only the compatible current release tries to load its (missing) snapshot.
        assert!(diagnostics.iter().any(|d| matches!(d, Diagnostic::Startup { package, .. } if package == "other.plugin")));
        assert_eq!(diagnostics.len(), 4);
        let plugins = manager.list().await;
        let old = plugins.iter().find(|p| p.current.manifest.id == ID).unwrap();
        assert!(!old.enabled && old.current.incompatible.is_some());
        assert!(diagnostics.iter().any(|d| matches!(d, Diagnostic::Incompatible { package, digest, reason }
            if package == ID && digest == &old.current.digest && !reason.is_empty())));
        assert!(matches!(manager.enable(ID).await, Err(Error::Denied(_))));
        assert!(matches!(manager.approve("other.plugin", &"c".repeat(64)).await, Err(Error::Denied(_))));
        manager.uninstall(ID).await.unwrap();
        assert!(!package.exists());
        let remaining = manager.list().await;
        assert_eq!(remaining.len(), 1);
        assert!(remaining[0].enabled && remaining[0].current.incompatible.is_none());
        manager.uninstall("other.plugin").await.unwrap();
        manager.close().await.unwrap();
    });
}

#[test]
fn disabled_development() {
    let workspace = Workspace::open_in_memory().unwrap();
    let root = temp();
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        let (manager, _) = Manager::open(
            root.path().into(),
            "here".into(),
            workspace.plugin_settings(),
            kastalia_engine::Host::channel().0,
            unrestricted(false),
        )
        .await
        .unwrap();
        assert!(matches!(manager.install_local(root.path().into()).await, Err(Error::Denied(_))));
        assert!(manager.uninstall("../escape").await.is_err());
        manager.close().await.unwrap();
    });
}

pub(crate) fn preferences() -> Manifest {
    Manifest::parse(&SOURCE.replace(
        "default=\"Default\"}]",
        r#"default="Default"},
        {id="sync", title="Sync", type="flag", default=false},
        {id="limit", title="Limit", type="integer", default=10}]"#,
    ))
    .unwrap()
}

#[test]
fn personal_settings() {
    let manifest = preferences();
    let mut ws = Workspace::open_in_memory().unwrap();
    let defaults = manifest.list_settings(&ws).unwrap();
    assert!(defaults.iter().all(|p| p.value == p.field.default && !p.overridden && p.diagnostic.is_none()));
    assert!(manifest.set_setting(&mut ws, "sync", Value::Text("true".into())).is_err());
    assert!(manifest.set_setting(&mut ws, "deck", Value::Text("x".repeat(4095))).is_err());
    for id in ["grant", "module", "endpoint", "anki_key", "deck/other"] {
        assert!(manifest.set_setting(&mut ws, id, Value::Text("x".into())).is_err());
        assert!(manifest.reset_setting(&mut ws, id).is_err());
    }
    assert_eq!(ws.revision(), 0);
    manifest.set_setting(&mut ws, "sync", Value::Flag(true)).unwrap();
    assert!(ws.read(|g| g.pages().is_empty()));
    let log = ws.store().changes_since(0).unwrap();
    assert_eq!(log.len(), 2);
    assert!(log.iter().all(|r| r.actor == "local" && r.batch == log[0].batch));
    assert!(!ws.undo_as("plugin:registry.json").unwrap());
    assert!(ws.undo().unwrap());
    assert_eq!(manifest.list_settings(&ws).unwrap(), defaults);
    assert!(ws.read(|g| g.node(NodeId::project(ws.store().graph_id())).is_some()));
    assert!(!ws.undo().unwrap());
    assert!(ws.redo().unwrap());
    manifest.reset_setting(&mut ws, "sync").unwrap();
    assert_eq!(manifest.list_settings(&ws).unwrap(), defaults);
    assert!(ws.undo().unwrap());
    assert_eq!(manifest.list_settings(&ws).unwrap()[1].value, Value::Flag(true));
    assert!(ws.redo().unwrap());
    assert_eq!(manifest.list_settings(&ws).unwrap(), defaults);
}

#[test]
fn viewer_settings() {
    let manifest = preferences();
    let mut ws = Workspace::open_in_memory().unwrap();
    let link = ws.store_mut().add_link("host", "account").unwrap();
    let role = |ws: &mut Workspace, role| ws.store_mut().connected(link, "one", 0, role, "graph").unwrap();
    role(&mut ws, "viewer");
    assert!(matches!(manifest.set_setting(&mut ws, "sync", Value::Flag(true)), Err(Error::Workspace(kastalia_runtime::Error::ReadOnly))));
    assert!(manifest.reset_setting(&mut ws, "sync").is_err());
    assert_eq!(ws.revision(), 0);
    assert!(ws.store().unsent(link, 10).unwrap().is_empty());

    role(&mut ws, "editor");
    manifest.set_setting(&mut ws, "sync", Value::Flag(true)).unwrap();
    let before = ws.store().last_change().unwrap();
    role(&mut ws, "viewer");
    assert!(matches!(ws.undo(), Err(kastalia_runtime::Error::ReadOnly)));
    assert_eq!(ws.store().last_change().unwrap(), before);
    role(&mut ws, "editor");
    assert!(ws.undo().unwrap());
    let before = ws.store().last_change().unwrap();
    role(&mut ws, "viewer");
    assert!(matches!(ws.redo(), Err(kastalia_runtime::Error::ReadOnly)));
    assert_eq!(ws.store().last_change().unwrap(), before);
    role(&mut ws, "editor");
    assert!(ws.redo().unwrap());
    assert_eq!(manifest.list_settings(&ws).unwrap()[1].value, Value::Flag(true));
}

#[test]
fn late_carrier() {
    let manifest = preferences();
    let mut a = Workspace::open_in_memory().unwrap();
    let mut b = Workspace::open_in_memory().unwrap();
    b.store_mut().adopt_graph_id(a.store().graph_id()).unwrap();
    manifest.set_setting(&mut a, "deck", Value::Text("Remote".into())).unwrap();
    let remote = a.store().unsent(1, 10).unwrap();
    b.apply_remote(None, &remote[1..]).unwrap();
    assert!(!manifest.list_settings(&b).unwrap()[0].overridden);
    manifest.set_setting(&mut b, "deck", Value::Text("Local".into())).unwrap();
    assert!(b.undo().unwrap());
    b.apply_remote(None, &remote[..1]).unwrap();
    a.apply_remote(None, &b.store().unsent(1, 10).unwrap()).unwrap();
    assert_eq!(manifest.list_settings(&b).unwrap()[0].value, Value::Text("Remote".into()));
    assert_eq!(manifest.list_settings(&a).unwrap(), manifest.list_settings(&b).unwrap());
}

#[test]
fn malformed_properties() {
    use kastalia_protocol::model::v1::{Date, op::Op, property_value::Value as Wire};

    let manifest = preferences();
    let dir = temp();
    let path = dir.path().join("graph.db");
    let mut sender = Workspace::open_in_memory().unwrap();
    let mut ws = Workspace::open(&path).unwrap();
    ws.store_mut().adopt_graph_id(sender.store().graph_id()).unwrap();
    manifest.set_setting(&mut sender, "sync", Value::Flag(true)).unwrap();
    manifest.set_setting(&mut sender, "deck", Value::Text("Cards".into())).unwrap();
    let mut remote = sender.store().unsent(1, 10).unwrap();
    let invalid = [Wire::Node("b:true".into()), Wire::Date(Date { year: -1, month: 13, day: 0 })];
    for (envelope, value) in remote[1..].iter_mut().zip(invalid) {
        let Some(Op::Value(write)) = &mut envelope.op.op else { panic!("expected a setting") };
        write.value.as_mut().unwrap().value = Some(value);
    }
    ws.apply_remote(None, &remote).unwrap();
    let fallback = manifest.list_settings(&ws).unwrap();
    assert!(fallback[..2].iter().all(|p| p.diagnostic.is_some() && p.value == p.field.default));
    ws.close().unwrap();
    let mut ws = Workspace::open(&path).unwrap();
    assert_eq!(manifest.list_settings(&ws).unwrap(), fallback);
    for (field, original) in ["sync", "deck"].into_iter().zip(&remote[1..]) {
        manifest.reset_setting(&mut ws, field).unwrap();
        assert!(ws.undo().unwrap());
        assert_eq!(ws.store().unsent(1, 10).unwrap().last().unwrap().op, original.op);
    }
    let mut peer = Workspace::open_in_memory().unwrap();
    peer.store_mut().adopt_graph_id(ws.store().graph_id()).unwrap();
    peer.apply_remote(None, &ws.store().unsent(1, 10).unwrap()).unwrap();
    assert_eq!(manifest.list_settings(&peer).unwrap(), fallback);
}

#[test]
fn existing_project() {
    let dir = temp();
    let project = dir.path().join("typst");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("lib.typ"), "hello").unwrap();
    let db = dir.path().join("graph.db");
    let user = dir.path().join("user");
    let mut ws = Workspace::open(&db).unwrap();
    ws.sync_project(&user, false).unwrap();
    let owner = NodeId::project(ws.store().graph_id());
    let files = ws.read(|g| g.node(owner).unwrap().files.clone());
    assert!(!files.is_empty());
    ws.close().unwrap();

    let mut ws = Workspace::open(&db).unwrap();
    let before = ws.store().last_change().unwrap();
    let manifest = preferences();
    let defaults = manifest.list_settings(&ws).unwrap();
    assert!(defaults.iter().all(|p| !p.overridden));
    manifest.set_setting(&mut ws, "deck", Value::Text("Cards".into())).unwrap();
    assert_eq!(ws.store().changes_since(before).unwrap().len(), 1);
    assert!(ws.undo().unwrap());
    assert_eq!(manifest.list_settings(&ws).unwrap(), defaults);
    assert_eq!(ws.read(|g| g.node(owner).unwrap().files.clone()), files);
}

#[test]
fn concurrent_settings() {
    let dir = temp();
    let path = dir.path().join("graph.db");
    let manifest = preferences();
    let mut a = Workspace::open(&path).unwrap();
    let mut b = Workspace::open_in_memory().unwrap();
    b.store_mut().adopt_graph_id(a.store().graph_id()).unwrap();
    manifest.set_setting(&mut a, "sync", Value::Flag(true)).unwrap();
    manifest.set_setting(&mut b, "limit", Value::Integer(i64::MIN)).unwrap();
    manifest.set_setting(&mut a, "deck", Value::Text("A".into())).unwrap();
    manifest.set_setting(&mut b, "deck", Value::Text("B".into())).unwrap();
    let mut left = a.store().unsent(1, 10).unwrap();
    let right = b.store().unsent(1, 10).unwrap();
    let x = left.last().unwrap();
    let y = right.last().unwrap();
    let a_wins = (x.hlc, x.device, x.counter) > (y.hlc, y.device, y.counter);
    left.reverse();
    a.apply_remote(None, &right).unwrap();
    b.apply_remote(None, &left).unwrap();
    b.apply_remote(None, &left).unwrap();
    let merged = manifest.list_settings(&a).unwrap();
    assert_eq!(merged, manifest.list_settings(&b).unwrap());
    assert_eq!(merged[0].value, Value::Text(if a_wins { "A" } else { "B" }.into()));
    assert_eq!(merged[1].value, Value::Flag(true));
    assert_eq!(merged[2].value, Value::Integer(i64::MIN));
    let loser = if a_wins { &mut b } else { &mut a };
    assert!(loser.undo().unwrap());
    assert_eq!(manifest.list_settings(loser).unwrap(), merged);
    a.close().unwrap();
    let mut reopened = Workspace::open(&path).unwrap();
    assert_eq!(manifest.list_settings(&reopened).unwrap(), merged);
    assert!(!reopened.undo().unwrap());
    manifest.reset_setting(&mut reopened, "deck").unwrap();
    b.apply_remote(None, &reopened.store().unsent(1, 20).unwrap()).unwrap();
    assert!(!manifest.list_settings(&b).unwrap()[0].overridden);
}

#[test]
fn invalid_peer_settings() {
    let manifest = preferences();
    let mut a = Workspace::open_in_memory().unwrap();
    let mut b = Workspace::open_in_memory().unwrap();
    b.store_mut().adopt_graph_id(a.store().graph_id()).unwrap();
    let defaults = manifest.list_settings(&b).unwrap();
    for (field, raw) in [("sync", "t:true"), ("limit", "i:9223372036854775808"), ("deck", "malformed")] {
        a.set_plugin_setting(&SettingKey::new(ID, 1, field).unwrap(), Some(raw.into())).unwrap();
    }
    b.apply_remote(None, &a.store().unsent(1, 10).unwrap()).unwrap();
    let count = b.store().last_change().unwrap();
    let current = manifest.list_settings(&b).unwrap();
    assert!(current.iter().all(|p| p.overridden && p.diagnostic.is_some() && p.value == p.field.default));
    assert_eq!(b.store().last_change().unwrap(), count);
    assert!(!b.undo().unwrap());
    let mut newer = manifest.clone();
    newer.contributes.settings.as_mut().unwrap().schema = 2;
    assert_eq!(newer.list_settings(&b).unwrap(), defaults);
    let mut sibling = manifest.clone();
    sibling.id.push_str(".child");
    assert_eq!(sibling.list_settings(&b).unwrap(), defaults);
    manifest.reset_setting(&mut b, "deck").unwrap();
    assert_eq!(manifest.list_settings(&b).unwrap()[0], defaults[0]);
    assert!(b.undo().unwrap());
    assert_eq!(manifest.list_settings(&b).unwrap(), current);
}

#[test]
fn local_secrets() {
    use kastalia_registry::{Saved, Secrets, Session};
    use std::sync::Arc;
    let root = temp();
    let path = root.path().join("graph.db");
    let mut ws = Workspace::open(&path).unwrap();
    let other = Workspace::open_in_memory().unwrap();
    let manifest = preferences();
    manifest.set_setting(&mut ws, "deck", Value::Text("Biology".into())).unwrap();
    let count = ws.store().last_change().unwrap();
    let session = Arc::new(Session::default());
    let plugin = Plugin::new(Release {
        manifest,
        digest: "a".repeat(64),
        incompatible: None,
    })
    .unwrap();
    let install = |workspace: &Workspace| {
        let mut registry = Registry::open(root.path(), "here", &workspace.store().graph_id().to_string()).unwrap();
        registry.save(ID, Some(plugin.clone())).unwrap();
        let mut sibling = plugin.clone();
        sibling.current.manifest.id = "org.other".into();
        sibling.current.manifest.guest = "other".into();
        registry.save("org.other", Some(sibling)).unwrap();
        registry.secret_key(ID).unwrap()
    };
    let key = install(&ws);
    assert_ne!(key, install(&other));
    let credential = "secret-test-unique-19853";
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        let open = |ws: &Workspace| {
            Manager::open_with_secrets(
                root.path().into(),
                "here".into(),
                ws.plugin_settings(),
                kastalia_engine::Host::channel().0,
                unrestricted(false),
                session.clone(),
                std::sync::Arc::new(crate::runtime::UnavailableEvaluator),
            )
        };
        let (manager, _) = open(&ws).await.unwrap();
        assert_eq!(manager.set_secret(ID, credential.into()).await.unwrap(), Saved::Session);
        assert_eq!(session.get(&key).as_deref(), Some(credential));
        assert!(manager.has_secret(ID).await.unwrap());
        assert!(!manager.has_secret("org.other").await.unwrap());
        let (other, _) = open(&other).await.unwrap();
        assert!(!other.has_secret(ID).await.unwrap());
        other.close().await.unwrap();
        manager.clear_secret(ID).await.unwrap();
        assert!(!manager.has_secret(ID).await.unwrap());
        manager.set_secret(ID, credential.into()).await.unwrap();
        manager.uninstall(ID).await.unwrap();
        assert!(session.get(&key).is_none());
        manager.close().await.unwrap();
    });
    assert_eq!(ws.store().last_change().unwrap(), count);
    for change in ws.store().changes_since(0).unwrap() {
        assert!(!format!("{change:?}").contains(credential));
    }
    ws.close().unwrap();
    assert!(!fs::read(path).unwrap().windows(credential.len()).any(|s| s == credential.as_bytes()));
}

#[test]
#[ignore = "requires KASTALIA_ANKI_PLUGIN from mise run plugin:anki (docs/plugins.md)"]
fn real_anki_bridge() {
    const BRIDGE: &str = "com.stokker.kastalia.anki";
    const BLOCKS: [&str; 2] = ["Ordinary text", "More plain text"];
    const EMPTY: &str = "Sent 0 cards to Anki: 0 new, 0 updated, 0 unchanged.";
    const OFFLINE: &str = "Open Anki with AnkiConnect, then run Send to Anki again. Anki Bridge v1 does not support API keys.";

    // The desktop evaluator lives in the GUI binary. Record the blocks the guest actually evaluates.
    #[derive(Default)]
    struct PlainText(Mutex<Vec<String>>);

    impl TypstEvaluator for PlainText {
        fn evaluate(&self, blocks: &[BlockInfo], label: &str, context: &EvaluationContext<'_>) -> Vec<Result<Vec<String>, String>> {
            assert_eq!(label, "anki-note");
            context.check().unwrap();
            self.0.lock().unwrap().extend(blocks.iter().map(|b| b.content.clone()));
            vec![Ok(Vec::new()); blocks.len()]
        }
    }

    let Some(path) = std::env::var_os("KASTALIA_ANKI_PLUGIN") else {
        eprintln!("Skipping real_anki_bridge because KASTALIA_ANKI_PLUGIN is unset");
        return;
    };
    let live = std::env::var("KASTALIA_ANKI_LIVE").as_deref() == Ok("1");
    let root = temp();
    let mut graph = Graph::in_memory().unwrap();
    let page = graph.create_page("Study", &BLOCKS.map(Outline::new)).unwrap();
    let blocks = graph.children(page).unwrap();
    let settings = graph.workspace_mut().unwrap().plugin_settings();
    let (queue, owner) = Host::spawn(graph).unwrap();
    let message = tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        let evaluator = Arc::new(PlainText::default());
        let (manager, mut notices) =
            Manager::open_with_evaluator(root.path().into(), "local".into(), settings, queue, unrestricted(true), evaluator.clone())
                .await
                .unwrap();

        // Fail closed before network I/O even if a future guest tries to write or sync.
        let posts = Arc::new(Mutex::new(Vec::new()));
        let observed = posts.clone();
        manager
            .check_posts(Box::new(move |request| {
                let version = request.scheme == "http"
                    && request.host == "127.0.0.1"
                    && request.port == 8765
                    && serde_json::from_slice::<serde_json::Value>(&request.json).ok()
                        == Some(serde_json::json!({"action":"version", "version":6, "params":{}}));
                let mut posts = observed.lock().unwrap();
                posts.push(version);
                if posts.len() != 1 || !version {
                    return Err(Error::Denied("expected one AnkiConnect version request"));
                }
                Ok(())
            }))
            .await;
        let plugin = manager.install_local(path.into()).await.unwrap();
        assert_eq!(plugin.current.manifest.id, BRIDGE);
        manager.approve(BRIDGE, &plugin.current.digest).await.unwrap();
        manager.enable(BRIDGE).await.unwrap();
        let listed = manager.list().await;
        assert!(matches!(listed.as_slice(), [p] if p.current.manifest.id == BRIDGE && p.enabled && p.approved()));
        assert!(manager.running().await.contains(BRIDGE));
        assert!(manager.library(BRIDGE).await.unwrap().contains("#let basic("));

        let request = InvokeCommandRequest {
            command: "send".into(),
            surface: Surface::Page as i32,
            page: Some(page.to_string()),
            ..Default::default()
        };
        manager.invoke(BRIDGE, request).await.unwrap();
        assert_eq!(*evaluator.0.lock().unwrap(), BLOCKS);
        for block in blocks {
            let badge = notices.try_recv().unwrap().badge.unwrap();
            assert_eq!(badge.block, block.id.to_string());
            assert_eq!(badge.badge, "sync");
            assert_eq!(badge.state(), BadgeState::Clear);
        }
        let notice = notices.try_recv().unwrap();
        assert!(manager.is_current(&notice).await);
        assert_eq!(notice.package, BRIDGE);
        assert!(notices.is_empty());
        let message = notice.message;
        println!("Anki Bridge: {}", message.text);
        manager.close().await.unwrap();
        assert_eq!(*posts.lock().unwrap(), [true], "expected exactly one version POST");
        message
    });
    owner.join().unwrap().close().unwrap();
    if !live && message.severity() == Severity::Warning {
        assert_eq!(message.text, format!("{EMPTY} {OFFLINE}"));
    } else {
        assert_eq!(message.text, EMPTY);
        assert_eq!(message.severity(), Severity::Info);
    }
}

#[test]
#[ignore = "requires KASTALIA_TEST_COMPONENT built from examples/guest_fixture.rs (docs/plugins.md)"]
fn real_guest_lifecycle() {
    let bytes = fs::read(std::env::var_os("KASTALIA_TEST_COMPONENT").expect("component path")).unwrap();
    let root = temp();
    let folder = temp();
    let source = folder.path().join("plugin.toml");
    fs::write(folder.path().join("test.wasm"), &bytes).unwrap();
    let mut workspace = Workspace::open_in_memory().unwrap();
    let initial = format!("{SOURCE}\n[[contributes.commands]]\nid='read'\ntitle='Read'\nsurfaces=['palette']\n[permissions]\ngraph='read'");
    let manifest = crate::Manifest::parse(&initial).unwrap();
    let block = {
        let mut graph = kastalia_engine::Graph::borrowed(&mut workspace, "local");
        let page = graph.create_page("Study", &[kastalia_engine::Outline::new("from the workspace")]).unwrap();
        graph.children(page).unwrap()[0].id
    };
    manifest.set_setting(&mut workspace, "deck", crate::Value::Text("Biology".into())).unwrap();
    let graph_id = workspace.store().graph_id().to_string();
    let (queue, mut jobs) = kastalia_engine::Host::channel();
    let settings = std::sync::Arc::new(std::sync::Mutex::new(workspace));
    let owner = settings.clone();
    let thread = std::thread::spawn(move || {
        while let Some(job) = jobs.blocking_next() {
            job.run(&mut kastalia_engine::Graph::borrowed(&mut owner.lock().unwrap(), "local"));
        }
    });
    let open = || {
        Manager::open_with_secrets(
            root.path().into(),
            "here".into(),
            settings.lock().unwrap().plugin_settings(),
            queue.clone(),
            unrestricted(true),
            std::sync::Arc::new(kastalia_registry::Session::default()),
            std::sync::Arc::new(crate::runtime::UnavailableEvaluator),
        )
    };
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        let (manager, mut notices) = open().await.unwrap();
        fs::write(&source, initial.replace("fixture", "spoof")).unwrap();
        assert!(manager.install_local(folder.path().into()).await.is_err());
        fs::write(&source, &initial).unwrap();
        let plugin = manager.install_local(folder.path().into()).await.unwrap();
        assert!(manager.enable(ID).await.is_err());
        manager.approve(ID, &plugin.current.digest).await.unwrap();
        manager.enable(ID).await.unwrap();
        assert_eq!(manager.running().await, std::collections::BTreeSet::from([ID.to_owned()]));
        manager.invoke(ID, command("say")).await.unwrap();
        let notice = notices.try_recv().unwrap();
        assert_eq!(notice.guest, "fixture");
        assert_eq!(notice.package, ID);
        assert_eq!(notice.message.text, "plugin:spoof");
        assert!(manager.is_current(&notice).await);
        let mut read = command("read");
        read.block = Some(block.to_string());
        manager.invoke(ID, read).await.unwrap();
        assert_eq!(notices.try_recv().unwrap().message.text, "from the workspace");
        manager.invoke(ID, command("settings")).await.unwrap();
        assert_eq!(notices.try_recv().unwrap().message.text, r#"1:deck:Some(Text("Biology"))"#);
        let mut too_many = command("say");
        too_many.selection = vec!["b".into(); 101];
        assert!(manager.invoke(ID, too_many).await.is_err());
        let path = folder.path().join("update.kastalia-plugin");
        fs::write(&path, archive(&initial.replace("graph='read'", "graph='write'"), &bytes, &[], false)).unwrap();
        manager.install_local(path).await.unwrap();
        let update = manager.pending_approval(ID).await.unwrap().unwrap();
        assert!(manager.approve(ID, &plugin.current.digest).await.is_err());
        assert!(manager.is_current(&notice).await);
        // A changed staged executable must not displace the old activation or its grant.
        let graph = fs::read_dir(root.path().join("plugins")).unwrap().next().unwrap().unwrap().path();
        let candidate = graph.join("packages").join(ID).join(&update.digest).join("test.wasm");
        fs::write(&candidate, b"tampered").unwrap();
        assert!(matches!(manager.approve(ID, &update.digest).await, Err(Error::Denied(_))));
        assert!(manager.is_current(&notice).await);
        assert_eq!(manager.list().await[0].grant.as_ref().unwrap().digest, plugin.current.digest);
        manager.disable(ID).await.unwrap();
        assert!(matches!(manager.approve(ID, &update.digest).await, Err(Error::Denied(_))));
        let disabled = &manager.list().await[0];
        assert!(!disabled.enabled && disabled.approved());
        assert_eq!(disabled.current.digest, plugin.current.digest);
        assert_eq!(disabled.pending.as_ref().unwrap().digest, update.digest);
        manager.enable(ID).await.unwrap();
        fs::write(candidate, &bytes).unwrap();
        // Block the atomic rename after candidate startup. Keep the old grant and host.
        let registry = graph.join("registry.json");
        let backup = graph.join("backup");
        fs::rename(&registry, &backup).unwrap();
        fs::create_dir(&registry).unwrap();
        assert!(matches!(manager.approve(ID, &update.digest).await, Err(Error::Io(_))));
        assert_eq!(manager.list().await[0].grant.as_ref().unwrap().digest, plugin.current.digest);
        manager.invoke(ID, command("say")).await.unwrap();
        let notice = notices.try_recv().unwrap();
        assert!(manager.is_current(&notice).await);
        fs::remove_dir(&registry).unwrap();
        fs::rename(&backup, &registry).unwrap();
        manager.approve(ID, &update.digest).await.unwrap();
        assert!(!manager.is_current(&notice).await);
        assert_eq!(manager.list().await[0].previous.as_ref().unwrap().digest, plugin.current.digest);
        manager.close().await.unwrap();
        // A missing snapshot sorted before the healthy guest must not prevent its startup.
        {
            let mut registry = Registry::open(root.path(), "here", &graph_id).unwrap();
            let mut missing = plugin.clone();
            missing.current.manifest.id = "broken.guest".into();
            missing.current.manifest.guest = "missing".into();
            missing.approve(&plugin.current.digest).unwrap();
            missing.enabled = true;
            registry.save("broken.guest", Some(missing)).unwrap();
        }
        let (manager, mut notices) = open().await.unwrap();
        assert!(matches!(manager.take_diagnostics().await.as_slice(),
            [Diagnostic::Startup { package, .. }] if package == "broken.guest"));
        manager.uninstall("broken.guest").await.unwrap();
        assert_eq!(manager.list().await[0].device_key, plugin.device_key);
        manager.invoke(ID, command("say")).await.unwrap();
        let notice = notices.try_recv().unwrap();
        manager.reload(ID).await.unwrap();
        assert!(!manager.is_current(&notice).await);
        manager.disable(ID).await.unwrap();
        assert!(manager.invoke(ID, command("say")).await.is_err());
        manager.enable(ID).await.unwrap();
        assert!(manager.invoke(ID, command("spin")).await.is_err());
        let trapped = notices.try_recv().unwrap();
        assert!(!manager.is_current(&trapped).await);
        assert!(manager.running().await.is_empty());
        manager.reload(ID).await.unwrap();
        fs::rename(&registry, &backup).unwrap();
        fs::create_dir(&registry).unwrap();
        {
            let mut invocation = std::pin::pin!(manager.invoke(ID, command("spin")));
            let started = tokio::select! {
                notice = notices.recv() => notice.unwrap(),
                result = &mut invocation => panic!("command ended before signalling startup: {result:?}"),
            };
            assert!(matches!(manager.revoke(ID).await, Err(Error::Persistence(_))));
            assert!(!manager.is_current(&started).await);
            let result = invocation.await;
            assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
        }
        assert!(matches!(manager.invoke(ID, command("say")).await, Err(Error::Denied(_))));
        assert!(!manager.list().await[0].approved());
        fs::remove_dir(&registry).unwrap();
        fs::rename(&backup, &registry).unwrap();
        assert!(manager.enable(ID).await.is_err());
        manager.revoke(ID).await.unwrap();
        manager.uninstall(ID).await.unwrap();
        assert!(manager.list().await.is_empty());
        manager.close().await.unwrap();
        let registry = Registry::open(root.path(), "here", &graph_id).unwrap();
        assert!(!registry.packages().join(ID).exists());
        assert!(registry.plugins.is_empty());
    });
    drop(queue);
    thread.join().unwrap();
}

fn unrestricted(developer_mode: bool) -> crate::runtime::Policy {
    crate::runtime::Policy {
        developer_mode,
        install: true,
        allows: Box::new(|_, _, _| true),
    }
}

#[test]
fn policy_blocks_an_installed_release_without_revoking_it() {
    let root = temp();
    let workspace = Workspace::open_in_memory().unwrap();
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        let manager = open_missing_snapshot(root.path(), &workspace).await;
        let original = manager.list().await.remove(0);
        manager.close().await.unwrap();
        let digest = original.current.digest.clone();
        let policy = crate::runtime::Policy {
            developer_mode: true,
            install: false,
            allows: Box::new(move |id, publisher, hash| !(id == ID && publisher.is_none() && hash == digest)),
        };
        let (manager, _) =
            Manager::open(root.path().into(), "here".into(), workspace.plugin_settings(), kastalia_engine::Host::channel().0, policy)
                .await
                .unwrap();
        let blocked = manager.list().await.remove(0);
        assert!(blocked.blocked && !blocked.enabled && blocked.approved());
        assert_eq!(blocked.device_key, original.device_key);
        let source = temp();
        fs::write(source.path().join("plugin.toml"), SOURCE).unwrap();
        fs::write(source.path().join("test.wasm"), b"module").unwrap();
        assert!(matches!(manager.install_bundled(source.path().into()).await, Err(Error::Denied("blocked by your organization"))));
        assert!(manager.running().await.is_empty());
        assert!(manager.take_diagnostics().await.is_empty(), "no attempt to start the missing component");
        assert!(matches!(manager.enable(ID).await, Err(Error::Denied(_))));
        assert!(matches!(manager.reload(ID).await, Err(Error::Denied(_))));
        assert!(matches!(manager.install_local(root.path().into()).await, Err(Error::Denied(_))));
        manager.close().await.unwrap();
        let registry = Registry::open(root.path(), "here", &workspace.store().graph_id().to_string()).unwrap();
        let saved = registry.get(ID).unwrap();
        assert!(saved.enabled && saved.approved());
        assert!(!registry.packages().join(ID).exists());
    });
}

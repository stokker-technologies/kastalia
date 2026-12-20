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

use kastalia_protocol::plugin::v1::{InvokeCommandRequest, Surface};
use tempfile::TempDir;
use zip::write::SimpleFileOptions;

use crate::grants::{Plugin, Registry, Release};
use crate::host;
use crate::package::{COMPONENT, MIB, Package};
use crate::runtime::{Error, Manager};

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
    let names: Vec<_> = (0..255).map(|n| n.to_string()).collect();
    assert!(read(archive(SOURCE, b"", &names.iter().map(String::as_str).collect::<Vec<_>>(), false)).is_err());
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

#[test]
fn disabled_development() {
    let root = temp();
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        let (manager, _) = Manager::open(root.path().into(), "here".into(), "g".into(), false).await.unwrap();
        assert!(matches!(manager.install_local(root.path().into()).await, Err(Error::Denied(_))));
        assert!(manager.uninstall("../escape").await.is_err());
        manager.close().await.unwrap();
    });
}

#[test]
#[ignore = "requires KASTALIA_TEST_COMPONENT built from examples/guest_fixture.rs (docs/plugins.md)"]
fn real_guest_lifecycle() {
    let bytes = fs::read(std::env::var_os("KASTALIA_TEST_COMPONENT").expect("component path")).unwrap();
    let root = temp();
    let folder = temp();
    let source = folder.path().join("plugin.toml");
    fs::write(folder.path().join("test.wasm"), &bytes).unwrap();
    let open = || Manager::open(root.path().into(), "here".into(), "g".into(), true);
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
        let (manager, mut notices) = open().await.unwrap();
        fs::write(&source, SOURCE.replace("fixture", "spoof")).unwrap();
        assert!(manager.install_local(folder.path().into()).await.is_err());
        fs::write(&source, SOURCE).unwrap();
        let plugin = manager.install_local(folder.path().into()).await.unwrap();
        assert!(manager.enable(ID).await.is_err());
        manager.approve(ID, &plugin.current.digest).await.unwrap();
        manager.enable(ID).await.unwrap();
        manager.invoke(ID, command("say")).await.unwrap();
        let notice = notices.try_recv().unwrap();
        assert_eq!(notice.guest, "fixture");
        assert_eq!(notice.package, ID);
        assert_eq!(notice.message.text, "plugin:spoof");
        assert!(manager.is_current(&notice).await);
        let refused = manager.invoke(ID, command("settings")).await.unwrap_err();
        assert!(refused.to_string().contains("not available yet"), "{refused:?}");
        let mut too_many = command("say");
        too_many.selection = vec!["b".into(); 101];
        assert!(manager.invoke(ID, too_many).await.is_err());
        let path = folder.path().join("update.kastalia-plugin");
        fs::write(&path, archive(&format!("{SOURCE}\n[permissions]\ngraph='read'"), &bytes, &[], false)).unwrap();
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
        fs::write(candidate, &bytes).unwrap();
        manager.approve(ID, &update.digest).await.unwrap();
        assert!(!manager.is_current(&notice).await);
        assert_eq!(manager.list().await[0].previous.as_ref().unwrap().digest, plugin.current.digest);
        manager.close().await.unwrap();
        let (manager, mut notices) = open().await.unwrap();
        assert_eq!(manager.list().await[0].device_key, plugin.device_key);
        manager.invoke(ID, command("say")).await.unwrap();
        let notice = notices.try_recv().unwrap();
        manager.reload(ID).await.unwrap();
        assert!(!manager.is_current(&notice).await);
        manager.disable(ID).await.unwrap();
        assert!(manager.invoke(ID, command("say")).await.is_err());
        manager.enable(ID).await.unwrap();
        assert!(manager.invoke(ID, command("spin")).await.is_err());
        manager.revoke(ID).await.unwrap();
        assert!(manager.enable(ID).await.is_err());
        manager.uninstall(ID).await.unwrap();
        assert!(manager.list().await.is_empty());
        manager.close().await.unwrap();
        let registry = Registry::open(root.path(), "here", "g").unwrap();
        assert!(!registry.packages().join(ID).exists());
        assert!(registry.plugins.is_empty());
    });
}

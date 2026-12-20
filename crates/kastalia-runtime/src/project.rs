/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Reconcile only the graph's own folder. The user overlay never enters the graph.

/* === Imports === */

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use kastalia_domain::{CreateNode, File, FileId, Kind, NodeId, Op, Patch, SetFile};
use kastalia_typst::{self as project, MAX_BYTES, MAX_FILES};

use crate::{Error, Result, Workspace, mime};

/* === Constants === */

pub const PRINCIPAL: &str = "typst";

/* === Type Aliases === */

type Base = BTreeMap<String, String>;

/// Path, common ancestor, local bytes and graph bytes. None means absence on that side.
/// Return merged bytes to publish, or None for the normal conflict-copy policy.
pub type Merge<'a> = dyn Fn(&str, Option<&[u8]>, Option<&[u8]>, Option<&[u8]>) -> Option<Vec<u8>> + 'a;

/* === Structs === */

#[derive(Debug, Default)]
pub struct Report {
    pub published: Vec<String>,
    pub restored: Vec<String>,
    pub conflicts: Vec<String>,
    pub pending: Vec<String>,
    pub local_only: Vec<String>,
    pub skipped: Vec<String>,
}

/* === Implementations === */

impl Workspace {
    /// Reconciles a saved graph. Pass the window's read-only flag as an additional restriction.
    pub fn sync_project(&mut self, read_only: bool) -> Result<Report> {
        self.sync_project_with(read_only, None)
    }

    /// A merge hook may resolve simultaneous edits, for example to bibliography.yml.
    pub fn sync_project_with(&mut self, read_only: bool, merge: Option<&Merge<'_>>) -> Result<Report> {
        self.save_pending()?;
        let database = self.path().ok_or_else(|| Error::Project("an in-memory graph has no project folder".into()))?;
        let root = project::folder_for(database);
        let state = project::state_for(database);
        let owner = NodeId::project(self.store().graph_id());
        let device = self.store().device_id();
        let writable = !read_only && self.store().can_edit_project()?;
        let (exists, files) = self.read(|graph| {
            if graph.tombstone(owner).is_some() {
                return Err(Error::Project("the project carrier was deleted".into()));
            }
            match graph.node(owner) {
                None => Ok((false, Vec::new())),
                Some(node) if node.is_project(owner) => Ok((true, node.files.clone())),
                Some(_) => Err(Error::Project("the project id is occupied".into())),
            }
        })?;
        let disk = project::scan(&root)?;
        let mut report = Report {
            skipped: disk.skipped,
            ..Report::default()
        };
        let mut base = read_base(&state, owner, device)?;
        // A Partial Restore Must Never Turn an Outstanding Download Into a Detach.
        if !disk.exists && !base.is_empty() {
            base.clear();
            save_base(&state, owner, device, &base)?;
        }
        let previous = base.clone();
        let mut remote = BTreeMap::new();
        let mut invalid = BTreeSet::new();
        let mut budget = MAX_BYTES as u64;
        for file in files {
            if !project::allowed(&file.name) || file.id != file_id(owner, &file.name) || kastalia_blobs::check(&file.hash).is_err() {
                // A Malformed Replacement Is Not a Detach of the Previous Path.
                invalid.insert(file.id);
                report.skipped.push(file.name);
                continue;
            }
            budget = budget.checked_sub(file.size).ok_or(project::Error::Limit)?;
            remote.insert(file.name.clone(), file);
        }
        if remote.len() > MAX_FILES {
            return Err(project::Error::Limit.into());
        }
        let names: BTreeSet<_> = disk.files.keys().chain(remote.keys()).chain(base.keys()).cloned().collect();
        let mut bad = project::collisions(names.iter().map(String::as_str));
        for skipped in &report.skipped {
            let lower = skipped.to_lowercase();
            for name in &names {
                let path = name.to_lowercase();
                if path == lower || path.starts_with(&format!("{lower}/")) {
                    bad.insert(name.clone());
                }
            }
        }
        let mut ops = Vec::new();
        let mut final_sizes: BTreeMap<_, _> = remote.iter().map(|(name, f)| (name.clone(), f.size)).collect();
        for name in names {
            if bad.contains(&name) || !project::allowed(&name) || invalid.contains(&file_id(owner, &name)) {
                report.skipped.push(name);
                continue;
            }
            let ours = disk.files.get(&name).map(Vec::as_slice);
            let local = ours.map(kastalia_blobs::hash);
            let theirs = remote.get(&name);
            let hash = theirs.map(|file| &file.hash);
            let old = base.get(&name);
            let changed = local.as_ref() != old;
            if let Some(file) = theirs
                && !self.blobs().has(&file.hash)?
            {
                if changed && !writable && local.as_ref() != hash {
                    report.local_only.push(name.clone());
                }
                report.pending.push(name);
                continue;
            }
            let mut next = hash.cloned();
            if local.as_ref() != hash {
                if changed && !writable {
                    report.local_only.push(name);
                    continue;
                }
                let merged;
                let publish = if hash == old {
                    Some(ours)
                } else {
                    let bytes = theirs.map(|file| self.blobs().get(&file.hash)).transpose()?;
                    if let (Some(file), Some(bytes)) = (theirs, &bytes)
                        && (bytes.len() as u64 != file.size || kastalia_blobs::hash(bytes) != file.hash)
                    {
                        report.skipped.push(name);
                        continue;
                    }
                    let ancestor =
                        if changed && merge.is_some() { old.map(|key| self.blobs().get(key)).transpose().ok().flatten() } else { None };
                    merged = merge
                        .filter(|_| changed && (old.is_none() || ancestor.is_some()))
                        .and_then(|hook| hook(&name, ancestor.as_deref(), ours, bytes.as_deref()));
                    let path = project::destination(&root, &name)?;
                    // A Save During the Scan Belongs to the Next Reconciliation.
                    if !unchanged(&path, ours)? {
                        report.pending.push(name);
                        continue;
                    }
                    if changed
                        && merged.is_none()
                        && let Some(content) = ours
                    {
                        report.conflicts.push(conflict(&root, &name, content)?);
                    }
                    if let Some(content) = merged.as_ref().or(bytes.as_ref()) {
                        if content.len() > MAX_BYTES {
                            return Err(project::Error::Limit.into());
                        }
                        project::atomic(&path, content, ours.is_some())?;
                    } else if ours.is_some() {
                        trash::delete(&path).map_err(|error| Error::Project(error.to_string()))?;
                    }
                    report.restored.push(name.clone());
                    merged.as_deref().map(Some)
                };
                if let Some(content) = publish {
                    let entry = content.map(|bytes| self.project_file(owner, &name, bytes)).transpose()?;
                    next = entry.as_ref().map(|file| file.hash.clone());
                    final_sizes.remove(&name);
                    if let Some(file) = &entry {
                        final_sizes.insert(name.clone(), file.size);
                    }
                    ops.push(Op::File(SetFile {
                        node: owner,
                        file: file_id(owner, &name),
                        entry,
                    }));
                    report.published.push(name.clone());
                }
            }
            if let Some(hash) = next {
                base.insert(name, hash);
            } else {
                base.remove(&name);
            }
        }
        if !ops.is_empty() {
            if final_sizes.len() > MAX_FILES || final_sizes.values().sum::<u64>() > MAX_BYTES as u64 {
                return Err(project::Error::Limit.into());
            }
            if !exists {
                ops.insert(
                    0,
                    Op::Create(CreateNode {
                        id: owner,
                        kind: Kind::Page,
                        parent: None,
                        order: String::new(),
                        title: NodeId::project_title(self.store().graph_id()),
                        content: String::new(),
                        journal: None,
                    }),
                );
            }
            self.apply_as(PRINCIPAL, Patch { ops })?;
        }
        if base != previous {
            save_base(&state, owner, device, &base)?;
        }
        Ok(report)
    }

    fn project_file(&self, owner: NodeId, name: &str, bytes: &[u8]) -> Result<File> {
        Ok(File {
            id: file_id(owner, name),
            name: name.into(),
            hash: self.blobs().put(bytes)?,
            mime: mime(name).into(),
            size: bytes.len() as u64,
        })
    }
}

/* === Public Functions === */

/// A path has the same file register after a detach and a later re-attachment.
pub fn file_id(owner: NodeId, name: &str) -> FileId {
    FileId(NodeId::derive(owner, name).0)
}

/* === Private Functions === */

fn read_base(path: &Path, owner: NodeId, device: NodeId) -> Result<Base> {
    let bytes = match project::read_file(path, MAX_BYTES) {
        Ok(bytes) => bytes,
        Err(project::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Base::new()),
        Err(e) => return Err(e.into()),
    };
    let (page, replica, base): (NodeId, NodeId, Base) = serde_json::from_slice(&bytes).map_err(|e| Error::Project(e.to_string()))?;
    Ok(if (page, replica) == (owner, device) { base } else { Base::new() })
}

fn save_base(path: &Path, owner: NodeId, device: NodeId, base: &Base) -> Result<()> {
    let bytes = serde_json::to_vec(&(owner, device, base)).map_err(|e| Error::Project(e.to_string()))?;
    Ok(project::atomic(path, &bytes, true)?)
}

fn unchanged(path: &Path, expected: Option<&[u8]>) -> Result<bool> {
    match project::read_file(path, MAX_BYTES) {
        Ok(bytes) => Ok(Some(bytes.as_slice()) == expected),
        Err(project::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(expected.is_none()),
        Err(e) => Err(e.into()),
    }
}

fn conflict(root: &Path, name: &str, content: &[u8]) -> Result<String> {
    let (stem, ext) = name.rsplit_once('.').expect("allowed files have extensions");
    let date = time::OffsetDateTime::now_utc().date();
    for number in 1.. {
        let suffix = if number == 1 { String::new() } else { format!(" {number}") };
        let copy = format!("{stem} (conflict {date}){suffix}.{ext}");
        let path = project::destination(root, &copy)?;
        match project::atomic(&path, content, false) {
            Ok(()) => return Ok(copy),
            Err(project::Error::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryScope;
    use kastalia_domain::{Query, file_block, query};
    use std::fs;

    #[test]
    fn hidden_and_undoable_outline() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let root = tmp.path().join("typst");
        ws.sync_project(false).unwrap();
        assert!(!root.exists());
        let page = ws.page("Notes").unwrap();
        project::scaffold(&root).unwrap();
        let rev = ws.revision();
        assert_eq!(ws.sync_project(false).unwrap().published.len(), 2);
        assert_eq!(ws.revision(), rev + 1);
        assert!(ws.undo().unwrap());
        ws.read(|graph| {
            assert!(graph.node(page).is_none());
            assert!(graph.pages().is_empty());
            assert!(graph.hierarchy().rows(|_| true).is_empty());
            assert!(ws.index().search(graph, "typst", 20).is_empty());
            assert!(ws.index().complete(graph, "kastalia", 20).is_empty());
            assert!(file_block::unused(graph).is_empty());
            assert_eq!(graph.nodes[&NodeId::project(ws.store().graph_id())].files.len(), 2);
        });
        assert!(ws.query(&Query::default()).is_empty());
        assert!(ws.run_query(&query::parse("list from pages").statement, QueryScope::now()).unwrap().rows.is_empty());
        assert!(root.join("lib.typ").exists());
        fs::rename(&root, tmp.path().join("moved")).unwrap();
        assert_eq!(ws.sync_project(false).unwrap().restored.len(), 2);
        let link = ws.store_mut().add_link("host", "viewer").unwrap();
        ws.store_mut().connected(link, "one", 0, "viewer", "graph").unwrap();
        fs::write(root.join("lib.typ"), "local").unwrap();
        assert_eq!(ws.sync_project(false).unwrap().local_only, ["lib.typ"]);
        assert_eq!(fs::read(root.join("lib.typ")).unwrap(), b"local");
    }

    #[test]
    fn a_partial_restore_never_publishes_deletions() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let root = tmp.path().join("typst");
        project::scaffold(&root).unwrap();
        let bytes = fs::read(root.join(project::LIB)).unwrap();
        ws.sync_project(false).unwrap();
        let rev = ws.revision();
        let hash = kastalia_blobs::hash(&bytes);
        ws.blobs().remove(&hash).unwrap();
        fs::rename(&root, tmp.path().join("elsewhere")).unwrap();
        fs::write(&root, "unavailable").unwrap();
        assert!(ws.sync_project(false).is_err());
        fs::remove_file(&root).unwrap();
        let report = ws.sync_project(false).unwrap();
        assert_eq!(report.pending, [project::LIB]);
        assert_eq!(report.restored, ["typst.toml"]);
        ws.blobs().put(&bytes).unwrap();
        assert_eq!(ws.sync_project(false).unwrap().restored, [project::LIB]);
        assert_eq!(fs::read(root.join(project::LIB)).unwrap(), bytes);
        assert_eq!(ws.revision(), rev);
    }

    #[test]
    fn bibliography_merge_receives_the_common_ancestor() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let root = tmp.path().join("typst");
        fs::create_dir(&root).unwrap();
        let path = root.join(project::BIBLIOGRAPHY);
        fs::write(&path, "base").unwrap();
        ws.sync_project(false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        let file = ws.project_file(owner, project::BIBLIOGRAPHY, b"theirs").unwrap();
        ws.apply_as(
            "peer",
            Patch {
                ops: vec![Op::File(SetFile {
                    node: owner,
                    file: file.id,
                    entry: Some(file),
                })],
            },
        )
        .unwrap();
        fs::write(&path, "ours").unwrap();
        let report = ws
            .sync_project_with(
                false,
                Some(&|name, base, ours, theirs| {
                    assert_eq!(name, project::BIBLIOGRAPHY);
                    assert_eq!(base.unwrap(), b"base");
                    assert_eq!(ours.unwrap(), b"ours");
                    assert_eq!(theirs.unwrap(), b"theirs");
                    Some(b"both".to_vec())
                }),
            )
            .unwrap();
        assert!(report.conflicts.is_empty());
        assert_eq!(report.published, [project::BIBLIOGRAPHY]);
        assert_eq!(fs::read(path).unwrap(), b"both");
        assert!(ws.sync_project(false).unwrap().published.is_empty());
    }

    #[test]
    fn hostile_carrier_names() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let root = tmp.path().join("typst");
        project::scaffold(&root).unwrap();
        ws.sync_project(false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        let names = ["../bad.typ", ".vscode/tasks.json", "bad.exe", "one.typ", "ONE.typ", "bad\\inside.txt"];
        let ops = names
            .iter()
            .map(|name| {
                let file = ws.project_file(owner, name, b"evil").unwrap();
                Op::File(SetFile {
                    node: owner,
                    file: file.id,
                    entry: Some(file),
                })
            })
            .collect();
        ws.apply_as("peer", Patch { ops }).unwrap();
        let report = ws.sync_project(false).unwrap();
        assert!(names.iter().all(|name| report.skipped.iter().any(|s| s == name)));
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
        assert!(!tmp.path().join("bad.typ").exists());
    }
}

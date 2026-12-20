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
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kastalia_blobs::BlobStore;

use kastalia_domain::{CreateNode, File, FileId, Kind, NodeId, Op, SetFile, UndeleteNode};
use kastalia_typst::{self as project, MAX_BYTES, MAX_FILES};

use crate::{Error, Result, Workspace, mime};

/* === Constants === */

pub const PRINCIPAL: &str = "typst";

/* === Type Aliases === */

type Base = BTreeMap<String, String>;
type Publications = BTreeMap<String, i64>;

/// Path, common ancestor, local bytes and graph bytes. None means absence on that side.
/// Return merged bytes to publish, or None for the normal conflict-copy policy.
pub type Merge<'a> = dyn Fn(&str, Option<&[u8]>, Option<&[u8]>, Option<&[u8]>) -> Option<Vec<u8>> + 'a;

/* === Structs === */

#[derive(Debug, Default)]
pub struct Report {
    pub published: Vec<String>,
    pub restored: Vec<String>,
    pub conflicts: Vec<String>,
    /// Previously published edits overtaken by an independent write.
    pub superseded: Vec<String>,
    pub pending: Vec<String>,
    pub local_only: Vec<String>,
    pub skipped: Vec<String>,
}

/// Snapshot of the carrier and the right to publish at one revision.
pub struct Task {
    root: PathBuf,
    user: PathBuf,
    state: PathBuf,
    graph: NodeId,
    device: NodeId,
    revision: u64,
    counter: i64,
    read_only: bool,
    writable: bool,
    waiting: bool,
    exists: bool,
    deleted: bool,
    files: Vec<File>,
    blobs: Arc<dyn BlobStore>,
    backoff: Arc<Mutex<Backoff>>,
}

/// A single-use reconciliation result. Drop it to abandon the pending edit.
pub struct Prepared {
    task: Task,
    ops: Vec<Op>,
    report: Report,
    overlay: project::Project,
    stamps: Vec<project::Stamp>,
    staged: Option<tempfile::NamedTempFile>,
    check: Publications,
    retry: bool,
}

#[derive(Default)]
pub(crate) struct Backoff {
    failures: u32,
    retry: Option<Instant>,
}

/* === Implementations === */

impl Backoff {
    fn failed(&mut self) {
        self.failures = (self.failures + 1).min(6);
        self.retry = Some(Instant::now() + Duration::from_millis(125 << self.failures));
    }
}

impl Workspace {
    /// Capture only graph state here. Run the returned task off the UI thread.
    pub fn prepare_project(&self, user: &Path, read_only: bool) -> Result<Task> {
        let database = self.path().ok_or_else(|| Error::Project("an in-memory graph has no project folder".into()))?;
        let graph = self.store().graph_id();
        let owner = NodeId::project(graph);
        let (exists, deleted, files) = self.read(|graph| {
            let deleted = graph.tombstone(owner).is_some();
            match graph.node(owner).or_else(|| graph.tombstone(owner)) {
                None => Ok((false, false, Vec::new())),
                Some(node) if node.kind == Kind::Page && node.files.len() <= MAX_FILES => Ok((true, deleted, node.files.clone())),
                Some(_) => Err(Error::Project("invalid or oversized project carrier".into())),
            }
        })?;
        Ok(Task {
            root: project::folder_for(database),
            user: user.into(),
            state: project::state_for(database),
            graph,
            device: self.store().device_id(),
            revision: self.revision(),
            counter: self.store().local_counter(),
            read_only,
            writable: !read_only && self.store().can_edit_project()?,
            waiting: self.store().awaiting_blobs()?,
            exists,
            deleted,
            files,
            blobs: self.blob_store(),
            backoff: self.project_backoff.clone(),
        })
    }

    /// None requests another pass. A stale plan never publishes or advances the base.
    pub fn commit_project(&mut self, prepared: Prepared) -> Result<Option<(Report, project::Project)>> {
        let Prepared {
            task,
            ops,
            mut report,
            overlay,
            stamps,
            staged,
            check,
            retry,
        } = prepared;
        if retry
            || !Arc::ptr_eq(&self.project_backoff, &task.backoff)
            || self.store().graph_id() != task.graph
            || self.store().device_id() != task.device
            || self.revision() != task.revision
            || self.store().local_counter() != task.counter
            || task.writable != (!task.read_only && self.store().can_edit_project()?)
            || task.waiting != self.store().awaiting_blobs()?
            || stamps.iter().any(|stamp| !stamp.current())
        {
            return Ok(None);
        }
        for (name, counter) in check {
            if !self.store().observed_file(file_id(NodeId::project(task.graph), &name), counter)? {
                report.superseded.push(name);
            }
        }
        if !ops.is_empty() {
            self.apply_project(&ops)?;
        }
        if let Some(file) = staged {
            file.persist(&task.state).map_err(|err| err.error)?;
        }
        Ok(Some((report, overlay)))
    }

    /// Synchronous entry point for headless clients.
    pub fn sync_project(&mut self, user: &Path, read_only: bool) -> Result<Report> {
        self.sync_project_with(user, read_only, None)
    }

    pub fn sync_project_with(&mut self, user: &Path, read_only: bool, merge: Option<&Merge<'_>>) -> Result<Report> {
        let prepared = self.prepare_project(user, read_only)?.run_with(merge)?;
        self.commit_project(prepared)?
            .map(|(report, _)| report)
            .ok_or_else(|| Error::Project("project changed during reconciliation, retry".into()))
    }
}

impl Task {
    pub fn run(self) -> Result<Prepared> {
        self.run_with(None)
    }

    /// Run one pass at a time. Repeated failures back off on the worker thread.
    pub fn run_with(self, merge: Option<&Merge<'_>>) -> Result<Prepared> {
        let backoff = self.backoff.clone();
        let mut gate = backoff.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(retry) = gate.retry {
            std::thread::sleep(retry.saturating_duration_since(Instant::now()));
        }
        let result = self.reconcile(merge);
        if result.as_ref().is_ok_and(|plan| !plan.retry) {
            *gate = Backoff::default();
        } else {
            gate.failed();
        }
        result
    }

    fn reconcile(mut self, merge: Option<&Merge<'_>>) -> Result<Prepared> {
        let root = &self.root;
        let owner = NodeId::project(self.graph);
        project::check_roots(&self.user, root)?;
        let mut state_stamp = project::Stamp::default();
        state_stamp.record(&self.state)?;
        let (mut base, mut published) = read_base(&self.state, owner, self.device)?;
        let mut disk = project::scan(root)?;
        // Forget deletions before the first restore creates the directory. Interrupted
        // passes must never turn the remaining missing files into local detaches.
        if !disk.exists && !base.is_empty() {
            base.clear();
            let bytes = serde_json::to_vec(&(owner, self.device, &base, &published)).map_err(|e| Error::Project(e.to_string()))?;
            let file = project::stage(&self.state, &bytes)?;
            if !state_stamp.current() {
                return Err(Error::Project("project state changed during restore".into()));
            }
            file.persist(&self.state).map_err(|err| err.error)?;
            state_stamp = project::Stamp::default();
            state_stamp.record(&self.state)?;
        }
        let previous = (base.clone(), published.clone());
        let mut check = Publications::new();
        let mut retry = false;
        let mut report = Report {
            skipped: disk.skipped.clone(),
            ..Report::default()
        };
        // A missing root or deleted carrier cannot express file-by-file deletions.
        if self.deleted {
            base.clear();
        }
        let files = std::mem::take(&mut self.files);
        let writable = self.writable;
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
        let names: BTreeSet<_> = disk.files.keys().chain(remote.keys()).chain(base.keys()).chain(published.keys()).cloned().collect();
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
        if self.deleted && writable {
            ops.push(Op::Undelete(UndeleteNode { node: owner }));
        }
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

            if changed && !writable && local.as_ref() != hash {
                report.local_only.push(name);
                continue;
            }
            if self.waiting && local.as_ref() != hash && changed {
                report.pending.push(name);
                continue;
            }
            if let Some(file) = theirs {
                if local.as_ref() == hash {
                    let bytes = ours.expect("matching local hash");
                    if bytes.len() as u64 != file.size {
                        report.skipped.push(name);
                        continue;
                    }
                    if !self.ensure_blob(bytes, &file.hash)? {
                        report.pending.push(name);
                        continue;
                    }
                } else if !self.blobs.has(&file.hash)? {
                    report.pending.push(name);
                    continue;
                }
            }
            let mut next = hash.cloned();
            if local.as_ref() != hash {
                let merged;
                let publish = if hash == old {
                    Some(ours)
                } else {
                    let bytes = match theirs {
                        Some(file) => match self.blobs.get_limited(&file.hash, file.size) {
                            Ok(bytes) => Some(bytes),
                            Err(kastalia_blobs::Error::Limit(_) | kastalia_blobs::Error::Corrupt(_)) => {
                                report.skipped.push(name);
                                continue;
                            }
                            Err(error) => return Err(error.into()),
                        },
                        None => None,
                    };
                    if let (Some(file), Some(bytes)) = (theirs, &bytes)
                        && (bytes.len() as u64 != file.size || kastalia_blobs::hash(bytes) != file.hash)
                    {
                        report.skipped.push(name);
                        continue;
                    }
                    let ancestor = if changed && merge.is_some() {
                        old.map(|key| self.blobs.get_limited(key, MAX_BYTES as u64)).transpose().ok().flatten()
                    } else {
                        None
                    };
                    merged = merge
                        .filter(|_| changed && (old.is_none() || ancestor.is_some()))
                        .and_then(|hook| hook(&name, ancestor.as_deref(), ours, bytes.as_deref()));

                    let replacement = merged.as_deref().or(bytes.as_deref());
                    if replacement.is_some_and(|content| content.len() > MAX_BYTES) {
                        return Err(project::Error::Limit.into());
                    }
                    if let (Some(content), Some(key)) = (ours, &local)
                        && ((changed && merged.is_none()) || (!changed && !self.ensure_blob(content, key)?))
                    {
                        report.conflicts.push(conflict(root, &name, content)?);
                    }
                    if !install(root, &name, ours, replacement, &mut report)? {
                        retry = true;
                        continue;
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
                    let create = i64::from(!self.exists);
                    published.insert(name.clone(), self.counter + ops.len() as i64 + create);
                    report.published.push(name.clone());
                }
            }
            if hash != old
                && let Some(counter) = previous.1.get(&name)
            {
                if published.get(&name) == Some(counter) {
                    published.remove(&name);
                }
                check.insert(name.clone(), *counter);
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
            if !self.exists {
                ops.insert(
                    0,
                    Op::Create(CreateNode {
                        id: owner,
                        kind: Kind::Page,
                        parent: None,
                        order: String::new(),
                        title: NodeId::project_title(self.graph),
                        content: String::new(),
                        journal: None,
                    }),
                );
            }
        }
        // A restore invalidates directory timestamps. Verify what is about to be published
        // against the refreshed snapshot, including detaches.
        if !report.restored.is_empty() {
            disk = project::scan(root)?;
            for name in report.published.iter().chain(&report.restored) {
                retry |= disk.files.get(name).map(|content| kastalia_blobs::hash(content)).as_ref() != base.get(name);
            }
        }
        let mut user = project::scan(&self.user)?;
        let stamps = vec![state_stamp, std::mem::take(&mut disk.stamp), std::mem::take(&mut user.stamp)];
        let overlay = project::Project::overlay(user, disk)?;
        let staged = if previous.0 != base || previous.1 != published {
            let bytes = serde_json::to_vec(&(owner, self.device, base, published)).map_err(|e| Error::Project(e.to_string()))?;
            Some(project::stage(&self.state, &bytes)?)
        } else {
            None
        };
        Ok(Prepared {
            task: self,
            ops,
            report,
            overlay,
            stamps,
            staged,
            check,
            retry,
        })
    }

    /// A previous hash alone is not evidence that bytes can be recovered.
    fn ensure_blob(&self, bytes: &[u8], hash: &str) -> Result<bool> {
        if !self.blobs.has(hash)? {
            self.blobs.put(bytes)?;
        }
        Ok(self.blobs.get_limited(hash, bytes.len() as u64).is_ok_and(|stored| stored == bytes))
    }

    fn project_file(&self, owner: NodeId, name: &str, bytes: &[u8]) -> Result<File> {
        Ok(File {
            id: file_id(owner, name),
            name: name.into(),
            hash: self.blobs.put(bytes)?,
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

fn read_base(path: &Path, owner: NodeId, device: NodeId) -> Result<(Base, Publications)> {
    let bytes = match project::read_file(path, MAX_BYTES) {
        Ok(bytes) => bytes,
        Err(project::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(e.into()),
    };

    let (page, replica, base, published): (NodeId, NodeId, Base, Publications) = serde_json::from_slice(&bytes)
        .or_else(|_| {
            serde_json::from_slice::<(NodeId, NodeId, Base)>(&bytes).map(|(id, device, base)| (id, device, base, Publications::new()))
        })
        .map_err(|e| Error::Project(e.to_string()))?;
    if page != owner {
        return Err(Error::Project("project folder belongs to another graph".into()));
    }
    Ok(if replica == device { (base, published) } else { Default::default() })
}

/// Move the actual directory entry aside first. Never replace a subsequent editor save.
/// The holding directory deliberately survives an I/O failure while recovering a displaced file.
fn install(root: &Path, name: &str, expected: Option<&[u8]>, replacement: Option<&[u8]>, report: &mut Report) -> Result<bool> {
    use std::io::ErrorKind;
    let path = project::destination(root, name)?;
    let staged = replacement.map(|bytes| project::stage(&path, bytes)).transpose()?;
    let Some(expected) = expected else {
        return match staged {
            None => Ok(!path.try_exists()?),
            Some(file) => match file.persist_noclobber(path) {
                Ok(_) => Ok(true),
                Err(e) if e.error.kind() == ErrorKind::AlreadyExists => Ok(false),
                Err(e) => Err(e.error.into()),
            },
        };
    };
    let holding = tempfile::Builder::new().prefix(".kastalia-displaced-").tempdir_in(path.parent().expect("project file"))?;
    let saved = holding.path().join(path.file_name().expect("project file"));
    match fs::rename(&path, &saved) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
        Ok(()) => {}
    }
    let holding = holding.keep();
    let result = (|| -> Result<bool> {
        let actual = project::read_file(&saved, MAX_BYTES)?;
        if actual != expected {
            // Restore the editor's newer version exclusively. A second save may have arrived too.
            recover(root, name, &path, &actual, report)?;
            fs::remove_file(&saved)?;
            return Ok(false);
        }
        if let Some(file) = staged {
            if let Err(error) = file.persist_noclobber(&path) {
                recover(root, name, &path, &actual, report)?;
                fs::remove_file(&saved)?;
                if error.error.kind() == ErrorKind::AlreadyExists {
                    return Ok(false);
                }
                return Err(error.error.into());
            }
            fs::remove_file(&saved)?;
        } else {
            if let Err(error) = trash::delete(&saved) {
                recover(root, name, &path, &actual, report)?;
                fs::remove_file(&saved)?;
                return Err(Error::Project(error.to_string()));
            }
        }
        Ok(true)
    })();
    if fs::remove_dir(&holding).is_err() && saved.exists() {
        return Err(Error::Project(format!("displaced file preserved at {}", saved.display())));
    }
    result
}

fn recover(root: &Path, name: &str, path: &Path, bytes: &[u8], report: &mut Report) -> Result<()> {
    match project::atomic(path, bytes) {
        Ok(()) => Ok(()),
        Err(project::Error::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            report.conflicts.push(conflict(root, name, bytes)?);
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

fn conflict(root: &Path, name: &str, content: &[u8]) -> Result<String> {
    let (stem, ext) = name.rsplit_once('.').expect("allowed files have extensions");
    // A Retry May Cross Midnight or Follow a Removed Numbered Copy.
    let path = project::destination(root, name)?;
    let (folder, leaf) = stem.rsplit_once('/').map_or(("", stem), |(_, leaf)| (&stem[..stem.len() - leaf.len()], leaf));
    let prefix = format!("{leaf} (conflict ");
    let extension = format!(".{ext}");
    for entry in fs::read_dir(path.parent().expect("project file"))? {
        let entry = entry?;
        let Ok(candidate) = entry.file_name().into_string() else { continue };
        if candidate.starts_with(&prefix)
            && candidate.ends_with(&extension)
            && entry.file_type()?.is_file()
            && project::read_file(&entry.path(), MAX_BYTES).is_ok_and(|bytes| bytes == content)
        {
            return Ok(format!("{folder}{candidate}"));
        }
    }
    let date = time::OffsetDateTime::now_utc().date();
    for number in 1.. {
        let suffix = if number == 1 { String::new() } else { format!(" {number}") };
        let copy = format!("{stem} (conflict {date}){suffix}.{ext}");
        let path = project::destination(root, &copy)?;
        if path.try_exists()? {
            if project::read_file(&path, MAX_BYTES)? == content {
                return Ok(copy);
            }
            continue;
        }
        match project::atomic(&path, content) {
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
        ws.sync_project(&tmp.path().join("user"), false).unwrap();
        assert!(!root.exists());
        let page = ws.page("Notes").unwrap();
        project::scaffold(&root).unwrap();
        let rev = ws.revision();
        assert_eq!(ws.sync_project(&tmp.path().join("user"), false).unwrap().published.len(), 2);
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
        assert_eq!(ws.sync_project(&tmp.path().join("user"), false).unwrap().restored.len(), 2);
        let link = ws.store_mut().add_link("host", "viewer").unwrap();
        ws.store_mut().connected(link, "one", 0, "viewer", "graph").unwrap();
        fs::write(root.join("lib.typ"), "local").unwrap();
        assert_eq!(ws.sync_project(&tmp.path().join("user"), false).unwrap().local_only, ["lib.typ"]);
        assert_eq!(fs::read(root.join("lib.typ")).unwrap(), b"local");
    }

    #[test]
    fn a_partial_restore_never_publishes_deletions() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let root = tmp.path().join("typst");
        project::scaffold(&root).unwrap();
        let bytes = fs::read(root.join(project::LIB)).unwrap();
        ws.sync_project(&tmp.path().join("user"), false).unwrap();
        let rev = ws.revision();
        let hash = kastalia_blobs::hash(&bytes);
        ws.blobs().remove(&hash).unwrap();
        fs::rename(&root, tmp.path().join("elsewhere")).unwrap();
        fs::write(&root, "unavailable").unwrap();
        assert!(ws.sync_project(&tmp.path().join("user"), false).is_err());
        fs::remove_file(&root).unwrap();
        let report = ws.sync_project(&tmp.path().join("user"), false).unwrap();
        assert_eq!(report.pending, [project::LIB]);
        assert_eq!(report.restored, ["typst.toml"]);
        ws.blobs().put(&bytes).unwrap();
        assert_eq!(ws.sync_project(&tmp.path().join("user"), false).unwrap().restored, [project::LIB]);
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
        ws.sync_project(&tmp.path().join("user"), false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        let file =
            ws.prepare_project(&tmp.path().join("user"), false).unwrap().project_file(owner, project::BIBLIOGRAPHY, b"theirs").unwrap();
        ws.apply_project(&[Op::File(SetFile {
            node: owner,
            file: file.id,
            entry: Some(file),
        })])
        .unwrap();
        fs::write(&path, "ours").unwrap();
        let report = ws
            .sync_project_with(
                &tmp.path().join("user"),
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
        assert!(ws.sync_project(&tmp.path().join("user"), false).unwrap().published.is_empty());
    }

    #[test]
    fn hostile_carrier_names() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let root = tmp.path().join("typst");
        project::scaffold(&root).unwrap();
        ws.sync_project(&tmp.path().join("user"), false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        let names = ["../bad.typ", ".vscode/tasks.json", "bad.exe", "one.typ", "ONE.typ", "bad\\inside.txt"];
        let ops: Vec<_> = names
            .iter()
            .map(|name| {
                let file = ws.prepare_project(&tmp.path().join("user"), false).unwrap().project_file(owner, name, b"evil").unwrap();
                Op::File(SetFile {
                    node: owner,
                    file: file.id,
                    entry: Some(file),
                })
            })
            .collect();
        ws.apply_project(&ops).unwrap();
        let report = ws.sync_project(&tmp.path().join("user"), false).unwrap();
        assert!(names.iter().all(|name| report.skipped.iter().any(|s| s == name)));
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
        assert!(!tmp.path().join("bad.typ").exists());
    }

    #[test]
    fn a_save_between_scan_and_install_survives() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.typ");
        fs::write(&path, "editor save").unwrap();
        for replacement in [Some(b"incoming".as_slice()), None] {
            assert!(!install(dir.path(), "lib.typ", Some(b"scanned"), replacement, &mut Report::default()).unwrap());
            assert_eq!(fs::read(&path).unwrap(), b"editor save");
        }
        assert!(!install(dir.path(), "lib.typ", None, Some(b"incoming"), &mut Report::default()).unwrap());
        assert_eq!(fs::read(&path).unwrap(), b"editor save");
    }

    #[test]
    fn private_or_foreign_folders_are_never_published() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("graph.db");
        let mut ws = Workspace::open(&db).unwrap();
        let root = project::folder_for(&db);
        project::scaffold(&root).unwrap();
        for user in [root.clone(), root.join("user"), tmp.path().to_owned()] {
            assert!(ws.sync_project(&user, false).is_err());
        }
        let state = (NodeId::generate(), ws.store().device_id(), Base::new());
        fs::write(project::state_for(&db), serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(ws.sync_project(&tmp.path().join("user"), false).is_err());
        assert!(ws.read(|graph| graph.nodes.is_empty()));
    }

    #[test]
    fn unpublished_files_wait_for_withheld_operations() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let user = tmp.path().join("user");
        let link = ws.store_mut().add_link("host", "editor").unwrap();
        ws.store_mut().connected(link, "one", 1, "editor", "graph").unwrap();
        ws.store_mut().wait_for_blobs(link, 1).unwrap();
        project::scaffold(&tmp.path().join("typst")).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert_eq!(report.pending, ["lib.typ", "typst.toml"]);
        assert!(report.published.is_empty());
        assert!(ws.read(|graph| graph.nodes.is_empty()));
        ws.store_mut().connected(link, "two", 0, "editor", "graph").unwrap();
        assert_eq!(ws.sync_project(&user, false).unwrap().published.len(), 2);
    }

    #[test]
    fn missing_current_and_previous_blobs_are_repaired_from_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let user = tmp.path().join("user");
        let root = tmp.path().join("typst");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("lib.typ"), b"first").unwrap();
        ws.sync_project(&user, false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        let hash = kastalia_blobs::hash(b"first");
        ws.blobs().remove(&hash).unwrap();
        assert!(ws.sync_project(&user, false).unwrap().pending.is_empty());
        assert_eq!(ws.blobs().get(&hash).unwrap(), b"first");
        ws.blobs().remove(&hash).unwrap();
        let mut file = ws.prepare_project(&user, false).unwrap().project_file(owner, "lib.typ", b"next").unwrap();
        file.size = 1;
        let set = |file: File| {
            Op::File(SetFile {
                node: owner,
                file: file.id,
                entry: Some(file),
            })
        };
        ws.apply_project(&[set(file.clone())]).unwrap();
        assert_eq!(ws.sync_project(&user, false).unwrap().skipped, ["lib.typ"]);
        assert_eq!(fs::read(root.join("lib.typ")).unwrap(), b"first");
        file.size = 4;
        ws.apply_project(&[set(file)]).unwrap();
        assert_eq!(ws.sync_project(&user, false).unwrap().restored, ["lib.typ"]);
        assert_eq!(ws.blobs().get(&hash).unwrap(), b"first");
        assert_eq!(fs::read(root.join("lib.typ")).unwrap(), b"next");

        // A Corrupt Blob Cannot Serve as the Only Backup.
        let path = ws.blobs().local_path(&kastalia_blobs::hash(b"next")).unwrap();
        fs::write(path, b"lost").unwrap();
        let last = ws.prepare_project(&user, false).unwrap().project_file(owner, "lib.typ", b"last").unwrap();
        ws.apply_project(&[set(last)]).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert_eq!(fs::read(root.join(&report.conflicts[0])).unwrap(), b"next");
        assert_eq!(fs::read(root.join("lib.typ")).unwrap(), b"last");
    }

    #[test]
    fn carrier_edits_are_private_and_legacy_changes_heal() {
        use kastalia_domain::{DeleteNode, DeletePage, Patch, SetProperty, SetTitle};
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let root = tmp.path().join("typst");
        let user = tmp.path().join("user");
        project::scaffold(&root).unwrap();
        ws.sync_project(&user, false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        let child = NodeId::generate();
        let property = |node| SetProperty { node, key: "private".into(), value: None };
        assert!(ws.apply(property(owner)).is_err());
        assert!(ws.detach(owner, file_id(owner, "lib.typ")).is_err());
        assert!(ws.apply(DeletePage { page: owner }).is_err());
        assert!(ws.rename_page(owner, "Public").is_err());
        let ops = vec![
            Op::Title(SetTitle { node: owner, title: "Renamed".into() }),
            Op::Create(CreateNode {
                id: child,
                kind: Kind::Block,
                parent: Some(owner),
                order: "V".into(),
                title: String::new(),
                content: "secret #private [[Target]]".into(),
                journal: None,
            }),
        ];
        assert!(ws.apply_as(PRINCIPAL, Patch { ops: ops.clone() }).is_err());
        // Older Replicas Can Still Send These Operations.
        ws.apply_project(&ops).unwrap();
        assert!(ws.apply(property(child)).is_err());
        assert!(ws.store().referencing("Target").unwrap().is_empty());
        ws.read(|graph| {
            assert!(graph.is_project(child));
            assert!(graph.pages().is_empty());
            assert!(graph.tags().is_empty());
            assert!(graph.page_links().is_empty());
            assert!(graph.outgoing(child).is_empty());
            assert!(graph.ref_text(child).is_none());
            assert!(ws.index().tags().is_empty());
            assert!(ws.index().search(graph, "secret", 10).is_empty());
        });
        assert!(ws.query(&Query::default()).is_empty());
        ws.apply_project(&[Op::Delete(DeleteNode { node: owner })]).unwrap();
        assert!(ws.read(|graph| graph.tombstone(owner).is_some()));
        assert!(ws.deleted_items().is_empty());
        ws.sync_project(&user, false).unwrap();
        assert_eq!(ws.read(|graph| graph.nodes[&owner].files.len()), 2);
        assert!(root.join("lib.typ").exists());
    }

    #[test]
    fn failed_retries_back_off_and_reuse_conflict_copies() {
        let tmp = tempfile::tempdir().unwrap();
        let mut gate = Backoff::default();
        gate.failed();
        let first = gate.retry.unwrap();
        gate.failed();
        assert!(gate.retry.unwrap() > first);
        let copy = conflict(tmp.path(), "lib.typ", b"local").unwrap();
        assert_eq!(conflict(tmp.path(), "lib.typ", b"local").unwrap(), copy);
        let previous = "lib (conflict 2000-01-01) 2.typ";
        fs::rename(tmp.path().join(&copy), tmp.path().join(previous)).unwrap();
        assert_eq!(conflict(tmp.path(), "lib.typ", b"local").unwrap(), previous);
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn background_preparation_rejects_stale_disk_and_graph_snapshots() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let root = tmp.path().join("typst");
        let user = tmp.path().join("user");
        project::scaffold(&root).unwrap();
        let run = |ws: &Workspace| {
            let task = ws.prepare_project(&user, false).unwrap();
            std::thread::spawn(move || task.run()).join().unwrap().unwrap()
        };
        let plan = run(&ws);
        fs::write(root.join("lib.typ"), "edited").unwrap();
        assert!(ws.commit_project(plan).unwrap().is_none());
        let plan = run(&ws);
        ws.page("Meanwhile").unwrap();
        assert!(ws.commit_project(plan).unwrap().is_none());
        let plan = run(&ws);
        assert_eq!(ws.commit_project(plan).unwrap().unwrap().0.published.len(), 2);
    }
}

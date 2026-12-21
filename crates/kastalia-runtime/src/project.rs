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

use std::collections::{BTreeMap, BTreeSet, HashSet};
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
const HOLDING: &str = ".kastalia-displaced-";

/* === Type Aliases === */

type Base = BTreeMap<String, String>;
type Publications = BTreeMap<String, i64>;
type Restores = BTreeMap<String, Restore>;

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
    /// Displaced files retained for another pass, with the cleanup failure.
    pub held: BTreeMap<PathBuf, String>,
    pub pending: Vec<String>,
    /// Displayable explanation for every pending path.
    pub pending_reasons: BTreeMap<String, String>,
    /// Files outside the graph or snapshot budget, retained for a future pass.
    pub limited: Vec<String>,
    pub local_only: Vec<String>,
    pub skipped: Vec<String>,
}

/// Changes installed in the graph's Typst folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StartAnki {
    pub created: bool,
    pub imported: bool,
}

/// Snapshot of the carrier and the right to publish at one revision.
pub struct Task {
    database: PathBuf,
    bibliography_version: Option<(NodeId, i64)>,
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
    source_keys: HashSet<String>,
    stamps: Vec<project::Stamp>,
    staged: Option<tempfile::NamedTempFile>,
    marker: Option<tempfile::NamedTempFile>,
    check: Publications,
    retry: bool,
}

#[derive(Default)]
pub(crate) struct Backoff {
    failures: u32,
    retry: Option<Instant>,
}

/* === Enums === */

/// What to do when a new graph file would hide an existing personal bibliography.
/// Only offer Copy after explaining that the graph's other members will receive the file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PersonalSources {
    #[default]
    Ask,
    Copy,
    StartEmpty,
}

/// A merge installs local changes on top of the remote version. A retry must
/// compare those bytes against that version, even if the graph has moved on.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum Restore {
    Merged { installed: String, remote: Option<String> },
    Remote(Option<String>),
}

/* === Implementations === */

impl Backoff {
    fn failed(&mut self) {
        self.failures = (self.failures + 1).min(6);
        self.retry = Some(Instant::now() + Duration::from_millis(125 << self.failures));
    }
}

impl Workspace {
    /// A legacy graph can need labels before the first project pass. Only read
    /// the bibliography, preferring the local file, then a pending graph restore.
    pub(crate) fn opening_source_keys(&self, database: &Path, user: Option<&Path>) -> HashSet<String> {
        let read = |root: &Path| {
            if !project::directory(root).ok()? {
                return None;
            }
            project::read_file(&root.join(project::BIBLIOGRAPHY), MAX_BYTES).ok()
        };
        let graph = || {
            let owner = NodeId::project(self.store().graph_id());
            let hash = self.read(|graph| {
                graph.node(owner)?.files.iter().find(|file| file.name == project::BIBLIOGRAPHY).map(|file| file.hash.clone())
            })?;
            self.blob_store().get_limited(&hash, MAX_BYTES as u64).ok()
        };
        read(&project::folder_for(database))
            .or_else(graph)
            .or_else(|| user.and_then(read))
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .map(|text| kastalia_bibliography::source_keys(&text))
            .unwrap_or_default()
    }

    /// Capture only graph state here. Run the returned task off the UI thread.
    pub fn prepare_project(&self, user: &Path, read_only: bool) -> Result<Task> {
        let database = self.path().ok_or_else(|| Error::Project("an in-memory graph has no project folder".into()))?;
        let graph = self.store().graph_id();
        let owner = NodeId::project(graph);
        let (exists, deleted, files) = self.read(|graph| {
            let deleted = graph.tombstone(owner).is_some();
            match graph.node(owner).or_else(|| graph.tombstone(owner)) {
                None => Ok((false, false, Vec::new())),
                Some(node) if node.kind == Kind::Page => Ok((true, deleted, node.files.clone())),
                Some(_) => Err(Error::Project("invalid project carrier".into())),
            }
        })?;
        Ok(Task {
            database: database.into(),
            bibliography_version: self.store().file_version(file_id(owner, project::BIBLIOGRAPHY)),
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
            source_keys,
            stamps,
            staged,
            marker,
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
        {
            return Ok(None);
        }
        for (name, counter) in check {
            if !self.store().observed_file(file_id(NodeId::project(task.graph), &name), counter)? {
                report.superseded.push(name);
            }
        }
        if stamps.iter().any(|stamp| !stamp.current()) {
            return Ok(None);
        }
        if !ops.is_empty() {
            self.apply_project(&ops)?;
        }
        if let Some(file) = marker {
            file.persist_noclobber(task.root.join(project::OWNER)).map_err(|err| err.error)?;
        }
        if let Some(file) = staged {
            file.persist(&task.state).map_err(|err| err.error)?;
        }
        self.source_keys = source_keys;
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
    /// Install Anki starters off the UI thread, then schedule a normal publication pass.
    pub fn start_anki(self) -> Result<StartAnki> {
        if !self.writable {
            return Err(Error::Project("read-only graph".into()));
        }
        let pending = || Error::Project("Typst files are still syncing. Wait for downloads to finish and try again.".into());
        if self.waiting {
            return Err(pending());
        }
        let _gate = self.backoff.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let root = &self.root;
        project::check_roots(&self.user, root)?;
        let owner = NodeId::project(self.graph);
        let (base, _, restores) = read_base(&self.state, owner, self.device)?;
        let mut ownership = project::Stamp::default();
        ownership.record(&root.join(project::OWNER))?;
        if project::directory(root)? {
            check_owner(root, owner)?;
        }
        let disk = project::scan_for_sync(root, &BTreeMap::new())?;
        // A missing or out-of-date local copy may still be awaiting a restore,
        // even when there are no withheld operations.
        for file in &self.files {
            if !self.blobs.has(&file.hash)?
                || !disk.files.contains_key(&file.name)
                || (base.get(&file.name) != Some(&file.hash) && kastalia_blobs::hash(&disk.files[&file.name]) != file.hash)
            {
                return Err(pending());
            }
        }
        if !restores.is_empty() {
            return Err(pending());
        }
        let changes = project::anki_starters(&disk.files)?;
        let mut sizes: BTreeMap<_, _> = disk.files.iter().map(|(path, bytes)| (path.clone(), bytes.len() as u64)).collect();
        for (name, bytes) in &changes {
            if disk
                .skipped
                .iter()
                .chain(&disk.limited)
                .chain(disk.files.keys().filter(|path| *path != name))
                .any(|path| path.eq_ignore_ascii_case(name))
            {
                return Err(Error::Project(format!("cannot safely update {name} in the Typst folder")));
            }
            if !fits(&sizes, name, bytes.len() as u64) {
                return Err(project::Error::Limit.into());
            }
            sizes.insert(name.clone(), bytes.len() as u64);
        }
        if !disk.stamp.current() {
            return Err(Error::Project("Typst folder changed during Anki setup, retry".into()));
        }
        for (name, bytes) in &changes {
            let expected = disk.files.get(name).map(Vec::as_slice);
            if !ownership.current() || !install(root, name, expected, Some(bytes), &mut Report::default())? {
                return Err(Error::Project(format!("{name} or its folder changed during Anki setup, retry")));
            }
        }
        Ok(StartAnki {
            created: changes.contains_key(project::ANKI),
            imported: changes.contains_key(project::LIB),
        })
    }

    /// Append to the exact overlay the form was opened against. Run off the UI thread.
    /// Schedule the usual project pass afterwards to publish and reload the change.
    pub fn add_sources(
        self, snapshot: &project::Project, entries: Vec<kastalia_bibliography::Entry>, personal: PersonalSources,
    ) -> Result<kastalia_bibliography::Added> {
        use project::BIBLIOGRAPHY as NAME;
        if !self.writable {
            return Err(Error::Project("read-only graph".into()));
        }
        if self.waiting {
            return Err(Error::Project("waiting for withheld project files".into()));
        }
        let _gate = self.backoff.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        project::check_roots(&self.user, &self.root)?;
        let owner = NodeId::project(self.graph);
        read_base(&self.state, owner, self.device)?;
        if project::directory(&self.root)? {
            check_owner(&self.root, owner)?;
        }
        let changed = || Error::Project("bibliography.yml changed on disk, reload before adding sources".into());
        let visible = snapshot.files().get(NAME).map(Vec::as_slice);
        let expected = if snapshot.personal_sources() { None } else { visible };
        let disk = project::scan_for_sync(&self.root, &BTreeMap::new())?;
        if disk.files.get(NAME).map(Vec::as_slice) != expected
            || disk.files.keys().chain(&disk.skipped).chain(&disk.limited).any(|path| path != NAME && path.eq_ignore_ascii_case(NAME))
            || disk.limited.iter().chain(&disk.skipped).any(|path| path == NAME)
            || expected.is_none() && self.files.iter().any(|file| file.name.eq_ignore_ascii_case(NAME))
        {
            return Err(changed());
        }
        let mut seed = visible.unwrap_or_default();
        if expected.is_none() {
            let personal_exists = project::directory(&self.user)? && self.user.join(NAME).try_exists()?;
            if personal_exists != snapshot.personal_sources()
                || personal_exists && project::read_file(&self.user.join(NAME), MAX_BYTES)? != seed
            {
                return Err(changed());
            }
            match personal {
                PersonalSources::Ask if !seed.is_empty() => {
                    return Err(Error::Project("choose whether to copy personal sources or start an empty graph bibliography".into()));
                }
                PersonalSources::StartEmpty => seed = &[],
                _ => {}
            }
        }
        let text = std::str::from_utf8(seed).map_err(|e| Error::Project(e.to_string()))?;
        let (updated, report) = kastalia_bibliography::append(text, entries).map_err(|e| Error::Project(e.to_string()))?;
        let copy = snapshot.personal_sources() && personal == PersonalSources::Copy && !report.identical.is_empty();
        if report.added.is_empty() && !copy {
            return Ok(report);
        }
        let sizes = disk.files.iter().map(|(path, bytes)| (path.clone(), bytes.len() as u64)).collect();
        if !fits(&sizes, NAME, updated.len() as u64) {
            return Err(project::Error::Limit.into());
        }
        if !disk.stamp.current() || !install(&self.root, NAME, expected, Some(updated.as_bytes()), &mut Report::default())? {
            return Err(changed());
        }
        Ok(report)
    }

    pub fn run(self) -> Result<Prepared> {
        self.run_with(None)
    }

    /// Open a graph project without seeding over pending or restorable graph files.
    pub fn run_for_open(self) -> Result<Prepared> {
        self.execute(None, true)
    }

    /// Run one pass at a time. Repeated failures back off on the worker thread.
    pub fn run_with(self, merge: Option<&Merge<'_>>) -> Result<Prepared> {
        self.execute(merge, false)
    }

    fn execute(self, merge: Option<&Merge<'_>>, open: bool) -> Result<Prepared> {
        let backoff = self.backoff.clone();
        let mut gate = backoff.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(retry) = gate.retry {
            std::thread::sleep(retry.saturating_duration_since(Instant::now()));
        }
        let result = self.reconcile(merge, open);
        if result.as_ref().is_ok_and(|plan| !plan.retry) {
            *gate = Backoff::default();
        } else {
            gate.failed();
        }
        result
    }

    fn reconcile(mut self, merge: Option<&Merge<'_>>, open: bool) -> Result<Prepared> {
        let root = &self.root;
        let owner = NodeId::project(self.graph);
        project::check_roots(&self.user, root)?;
        let mut state_stamp = project::Stamp::default();
        state_stamp.record(&self.state)?;
        let (mut base, mut published, receipts) = read_base(&self.state, owner, self.device)?;
        let previous = (base.clone(), published.clone());
        let mut report = Report::default();
        let mut check = Publications::new();
        let mut retry = false;
        if project::directory(root)? {
            check_owner(root, owner)?;
            collect_displaced(root, &receipts, &self.files, &mut report, |path| to_trash(path).map_err(|e| e.to_string()))?;
        }
        let files = std::mem::take(&mut self.files);
        let writable = self.writable;
        let mut remote = BTreeMap::new();
        let mut invalid = BTreeSet::new();
        for file in files {
            if !project::allowed(&file.name) || file.id != file_id(owner, &file.name) || kastalia_blobs::check(&file.hash).is_err() {
                // A Malformed Replacement Is Not a Detach of the Previous Path.
                invalid.insert(file.id);
                report.skipped.push(file.name);
                continue;
            }
            remote.insert(file.name.clone(), file);
        }
        let mut final_sizes: BTreeMap<_, _> = remote.iter().map(|(name, f)| (name.clone(), f.size)).collect();
        let mut disk = project::scan_for_sync(root, &final_sizes)?;
        // Only the scan can establish absence. A restore or scaffold may recreate the
        // directory, so retain the original marker stamp through the final rescan.
        let marker = root.join(project::OWNER);
        let mut ownership = project::Stamp::default();
        ownership.record(&marker)?;
        let marked = disk.exists && check_owner(root, owner)?;
        if !disk.stamp.current() || !ownership.current() {
            return Err(Error::Project("project folder changed during scan, retry".into()));
        }
        let reset = (!marked || self.deleted) && !base.is_empty();
        if reset {
            base.clear();
            save_intent(&self, &mut state_stamp, &base, &published, &receipts)?;
        }
        if open {
            if self.waiting {
                fs::create_dir_all(root)?;
            } else {
                project::scaffold_except(root, |name| remote.contains_key(name) || invalid.contains(&file_id(owner, name)))?;
            }
            disk = project::scan_for_sync(root, &final_sizes)?;
            if !disk.exists || !disk.stamp.current() || !ownership.current() {
                return Err(Error::Project("project folder changed during open, retry".into()));
            }
        }
        report.limited.clone_from(&disk.limited);
        report.skipped.extend(disk.skipped.iter().cloned());
        let names: BTreeSet<_> =
            disk.files.keys().chain(remote.keys()).chain(base.keys()).chain(published.keys()).chain(receipts.keys()).cloned().collect();
        let mut bad = project::collisions(names.iter().chain(&disk.limited).map(String::as_str));
        bad.extend(names.iter().filter(|name| skipped(&report.skipped, name)).cloned());
        bad.extend(disk.limited.iter().cloned());
        // A worker can finish installs before its edit is rejected. Keep the receipt
        // until a scan can distinguish those bytes from a later local edit.
        let mut deferred = Restores::new();
        if disk.exists {
            for (name, receipt) in &receipts {
                if bad.contains(name) {
                    deferred.insert(name.clone(), receipt.clone());
                    continue;
                }
                let (installed, remote) = match receipt {
                    Restore::Remote(hash) => (hash.as_ref(), hash),
                    Restore::Merged { installed, remote } => (Some(installed), remote),
                };
                if !self.deleted && disk.files.get(name).map(|data| kastalia_blobs::hash(data)).as_ref() == installed {
                    if matches!(receipt, Restore::Merged { .. }) {
                        published.remove(name);
                    }
                    if let Some(key) = remote {
                        base.insert(name.clone(), key.clone());
                    } else {
                        base.remove(name);
                    }
                }
            }
        }
        let mut ops = Vec::new();
        if self.deleted && writable {
            ops.push(Op::Undelete(UndeleteNode { node: owner }));
        }
        let mut ordered: Vec<_> = names.into_iter().collect();
        // First free capacity for subsequent writes and downloads.
        ordered.sort_by_key(|name| {
            let size = disk.files.get(name).map(|bytes| bytes.len() as u64);
            let old = final_sizes.get(name).copied();
            if size < old && base.contains_key(name) {
                0
            } else if old.is_some() {
                1
            } else {
                2
            }
        });
        let mut intents: Restores = ordered
            .iter()
            .filter(|name| !bad.contains(*name) && project::allowed(name))
            .filter_map(|name| {
                let hash = remote.get(name).map(|f| &f.hash);
                (base.get(name) != hash).then(|| (name.clone(), Restore::Remote(hash.cloned())))
            })
            .chain(deferred.clone())
            .collect();
        // Keep uncommitted local publications out of the recovery record.
        let before_installs = base.clone();
        let prior_publications = published.clone();
        let mut installing = false;
        let mut disk_sizes: BTreeMap<_, _> = disk.files.iter().map(|(name, bytes)| (name.clone(), bytes.len() as u64)).collect();
        for name in ordered {
            if disk.limited.contains(&name) {
                continue;
            }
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
                report.pending_reasons.insert(name.clone(), "waiting for withheld sync operations".into());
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
                    self.ensure_blob(bytes, &file.hash)?;
                } else if hash != old && file.size > MAX_BYTES as u64 {
                    report.limited.push(name);
                    continue;
                } else if hash != old && !self.blobs.has(&file.hash)? {
                    report.pending_reasons.insert(name.clone(), format!("waiting for blob {}", file.hash));
                    report.pending.push(name);
                    continue;
                }
            }
            let mut incorporated = false;
            let mut next = hash.cloned();
            if local.as_ref() != hash {
                let merged;
                let publish = if hash == old {
                    Some(ours)
                } else {
                    if let Some(file) = theirs
                        && !fits(&disk_sizes, &name, file.size)
                    {
                        report.limited.push(name);
                        continue;
                    }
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
                    let bibliography = name == project::BIBLIOGRAPHY;
                    let mut concurrent = false;
                    let mut known = true;
                    let mut common = old.cloned();
                    // A previous local commit advanced our base before the devices
                    // exchanged writes. Recover the actual fork before merging.
                    if bibliography && let (Some(&counter), Some(winner)) = (prior_publications.get(&name), self.bibliography_version) {
                        use kastalia_storage::{FileHistory, Log};
                        match Log::open(&self.database)?.file_history(file_id(owner, &name), (self.device, counter), winner)? {
                            FileHistory::Observed => {}
                            FileHistory::Concurrent(hash) => {
                                concurrent = true;
                                common = hash;
                            }
                            FileHistory::Unknown => {
                                concurrent = true;
                                known = false;
                            }
                        }
                    }
                    let divergent = changed || concurrent;
                    let ancestor = if divergent && (merge.is_some() || bibliography) {
                        common.as_ref().and_then(|key| {
                            self.blobs.get_limited(key, MAX_BYTES as u64).ok().filter(|bytes| kastalia_blobs::hash(bytes) == *key)
                        })
                    } else {
                        None
                    };
                    merged = if divergent && known && (common.is_none() || ancestor.is_some()) {
                        if let Some(hook) = merge {
                            hook(&name, ancestor.as_deref(), ours, bytes.as_deref())
                        } else if bibliography && writable && !self.waiting {
                            kastalia_bibliography::merge(ancestor.as_deref(), ours, bytes.as_deref())
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    let replacement = merged.as_deref().or(bytes.as_deref());
                    if replacement.is_some_and(|content| !fits(&disk_sizes, &name, content.len() as u64))
                        || merged.as_ref().is_some_and(|bytes| !fits(&final_sizes, &name, bytes.len() as u64))
                    {
                        report.limited.push(name);
                        continue;
                    }
                    if let (Some(content), Some(key)) = (ours, &local)
                        && ((divergent && merged.is_none()) || (!divergent && self.ensure_blob(content, key).is_err()))
                    {
                        report.conflicts.push(conflict(root, &name, content)?);
                    }
                    if let Some(content) = &merged {
                        intents.insert(
                            name.clone(),
                            Restore::Merged {
                                installed: kastalia_blobs::hash(content),
                                remote: hash.cloned(),
                            },
                        );
                    }
                    if !installing || merged.is_some() {
                        save_intent(&self, &mut state_stamp, &before_installs, &prior_publications, &intents)?;
                        installing = true;
                    }
                    if !install(root, &name, ours, replacement, &mut report)? {
                        retry = true;
                        continue;
                    }
                    disk_sizes.remove(&name);
                    if let Some(bytes) = replacement {
                        disk_sizes.insert(name.clone(), bytes.len() as u64);
                    }
                    report.restored.push(name.clone());
                    if concurrent && merged.is_some() {
                        published.remove(&name);
                        incorporated = true;
                    }
                    merged.as_deref().filter(|merged| Some(*merged) != bytes.as_deref()).map(Some)
                };
                if let Some(content) = publish {
                    // Confirm absence independently of directory enumeration.
                    if content.is_none() && (!marked || root.join(&name).try_exists()?) {
                        report.skipped.push(name);
                        continue;
                    }
                    if let Some(bytes) = content
                        && !fits(&final_sizes, &name, bytes.len() as u64)
                    {
                        report.limited.push(name);
                        continue;
                    }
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
                && !incorporated
                && let Some(counter) = prior_publications.get(&name)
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
        if !ops.is_empty() && !self.exists {
            ops.insert(0, Op::Create(CreateNode::project(self.graph)));
        }
        // A restore invalidates directory timestamps. Verify what is about to be published
        // against the refreshed snapshot, including detaches.
        // Only mark a folder once files have actually synchronized. A rejected
        // publication must not leave an ownership claim behind.
        let marker = if !marked && !base.is_empty() && project::directory(root)? {
            Some(project::stage(&marker, owner.to_string().as_bytes())?)
        } else {
            None
        };
        if marker.is_some() || !report.restored.is_empty() {
            disk = project::scan_for_sync(root, &final_sizes)?;
            if let Some(temp) = &marker {
                disk.skipped.retain(|name| root.join(name) != temp.path());
            }
            retry |= !disk.exists;
            let changed = report.published.iter().chain(&report.restored);
            let collisions = project::collisions(disk.files.keys().chain(&disk.limited).chain(changed.clone()).map(String::as_str));
            for name in changed {
                retry |= collisions.contains(name) || disk.limited.contains(name) || skipped(&disk.skipped, name);
                retry |= disk.files.get(name).map(|content| kastalia_blobs::hash(content)).as_ref() != base.get(name);
            }
        }
        let mut user = project::scan(&self.user)?;
        trim_overlay(&mut user, &disk, &mut report);
        report.limited.sort();
        report.limited.dedup();
        let stamps = vec![state_stamp, std::mem::take(&mut user.stamp), std::mem::take(&mut disk.stamp), ownership];
        let overlay = project::Project::overlay(user, disk)?;
        // A damaged entry still owns its name while the user repairs it.
        let sources = overlay.bibliography();
        let source_keys = sources.keys().map(str::to_owned).chain(sources.problems.iter().filter_map(|p| p.key.clone())).collect();
        let staged = if reset || receipts != deferred || installing || previous.0 != base || previous.1 != published || marker.is_some() {
            let bytes = serde_json::to_vec(&(owner, self.device, base, published, deferred)).map_err(|e| Error::Project(e.to_string()))?;
            Some(project::stage(&self.state, &bytes)?)
        } else {
            None
        };
        Ok(Prepared {
            task: self,
            ops,
            report,
            overlay,
            source_keys,
            stamps,
            staged,
            marker,
            check,
            retry,
        })
    }

    /// A previous hash alone is not evidence that bytes can be recovered.
    fn ensure_blob(&self, bytes: &[u8], hash: &str) -> Result<()> {
        if !self.blobs.has(hash)? {
            self.blobs.put(bytes)?;
        }
        match self.blobs.get_limited(hash, bytes.len() as u64) {
            Ok(stored) if stored == bytes => return Ok(()),
            Err(error) if !matches!(error, kastalia_blobs::Error::Corrupt(_) | kastalia_blobs::Error::Limit(_)) => return Err(error.into()),
            _ => {}
        }
        if kastalia_blobs::hash(bytes) != hash
            || self.blobs.repair(bytes)? != hash
            || self.blobs.get_limited(hash, bytes.len() as u64)? != bytes
        {
            return Err(Error::Project(format!("cannot repair project blob {hash}")));
        }
        Ok(())
    }

    fn project_file(&self, owner: NodeId, name: &str, bytes: &[u8]) -> Result<File> {
        let hash = kastalia_blobs::hash(bytes);
        self.ensure_blob(bytes, &hash)?;
        Ok(File {
            id: file_id(owner, name),
            name: name.into(),
            hash,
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

/// Only the last synchronized bytes belong to a closed graph. Never return a directory.
pub fn synced_files(database: &Path, user: &Path) -> Result<Vec<PathBuf>> {
    let root = project::folder_for(database);
    let state = project::state_for(database);
    if !state.try_exists()? {
        return Ok(Vec::new());
    }
    let store = kastalia_storage::Store::open_read_only(database)?;
    let owner = NodeId::project(store.graph_id());
    let Ok((base, _, _)) = read_base(&state, owner, store.device_id()) else {
        // An unrelated or unrecognizable state file is not ours to remove.
        return Ok(Vec::new());
    };
    let mut paths = vec![state];
    if project::check_roots(user, &root).is_err() || !project::directory(&root)? || !check_owner(&root, owner).unwrap_or(false) {
        return Ok(paths);
    }
    let sizes = base.keys().map(|name| (name.clone(), 0)).collect();
    let disk = project::scan_for_sync(&root, &sizes)?;
    for (name, bytes) in disk.files {
        if base.get(&name).is_some_and(|hash| *hash == kastalia_blobs::hash(&bytes)) {
            paths.push(root.join(name));
        }
    }
    paths.push(root.join(project::OWNER));
    Ok(paths)
}

/* === Private Functions === */

fn check_owner(root: &Path, owner: NodeId) -> Result<bool> {
    match project::read_file(&root.join(project::OWNER), 128) {
        Ok(id) if id == owner.to_string().as_bytes() => Ok(true),
        Err(project::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err(Error::Project("project folder belongs to another graph".into())),
    }
}

/// Persist the graph versions a worker may install, independently of publishing local edits.
fn save_intent(task: &Task, stamp: &mut project::Stamp, base: &Base, published: &Publications, restores: &Restores) -> Result<()> {
    let bytes = serde_json::to_vec(&(NodeId::project(task.graph), task.device, base, published, restores))
        .map_err(|e| Error::Project(e.to_string()))?;
    let file = project::stage(&task.state, &bytes)?;
    if !stamp.current() {
        return Err(Error::Project("project state changed during restore".into()));
    }
    file.persist(&task.state).map_err(|err| err.error)?;
    *stamp = project::Stamp::default();
    stamp.record(&task.state)?;
    Ok(())
}

/// A skipped directory also hides its descendants.
fn skipped(paths: &[String], name: &str) -> bool {
    if paths.is_empty() {
        return false;
    }
    let name = name.to_lowercase();
    paths.iter().any(|path| {
        let path = path.to_lowercase();
        name == path || name.starts_with(&format!("{path}/"))
    })
}

/// Reductions always make progress, even after two offline adds overflow the combined budget.
fn fits(sizes: &BTreeMap<String, u64>, name: &str, size: u64) -> bool {
    if let Some(&old) = sizes.get(name) {
        if size <= old {
            return true;
        }
    } else if sizes.len() >= MAX_FILES {
        return false;
    }
    sizes
        .iter()
        .filter(|(key, _)| key.as_str() != name)
        .try_fold(MAX_BYTES as u64, |left, (_, n)| left.checked_sub(*n))
        .is_some_and(|left| size <= left)
}

fn trim_overlay(user: &mut project::Folder, disk: &project::Folder, report: &mut Report) {
    let mut slots = MAX_FILES - disk.files.len();
    let mut remaining = MAX_BYTES - disk.files.values().map(Vec::len).sum::<usize>();
    user.files.retain(|name, bytes| {
        if name != project::LIB && disk.files.contains_key(name) {
            return true;
        }
        if slots == 0 || bytes.len() > remaining {
            report.limited.push(name.clone());
            return false;
        }
        slots -= 1;
        remaining -= bytes.len();
        true
    });
}

/// Moves a displaced file to the trash. On macOS this asks the file manager directly rather than
/// Finder: Finder needs an automation permission and can leave a `.DS_Store` in the holding folder,
/// which then cannot be removed.
fn to_trash(path: &Path) -> std::result::Result<(), trash::Error> {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut context = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        context.set_delete_method(DeleteMethod::NsFileManager);
    }
    context.delete(path)
}

/// Only inspect holdings from earlier passes. The original directory entry stays linked
/// through a late in-place save, even when the workspace is closed between passes.
fn collect_displaced(
    root: &Path, receipts: &Restores, files: &[File], report: &mut Report, discard: impl Fn(&Path) -> std::result::Result<(), String>,
) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().starts_with(HOLDING) || !entry.file_type()?.is_dir() {
            continue;
        }
        let dir = entry.path();
        if !project::directory(&dir)? {
            continue;
        }
        let unfinished = dir.join(".installing");
        let interrupted = unfinished.try_exists()?;
        let record = if interrupted { unfinished } else { dir.join(".origin") };
        let Ok(data) = project::read_file(&record, 32768) else { continue };
        let Ok((name, hash)) = serde_json::from_slice::<(String, String)>(&data) else { continue };
        if !project::allowed(&name) || kastalia_blobs::check(&hash).is_err() {
            continue;
        }
        let saved = dir.join(name.rsplit('/').next().expect("project file"));
        if saved.try_exists()? {
            let actual = project::read_file(&saved, MAX_BYTES)?;
            // A pending replacement and an empty destination mean the process
            // may have stopped after the rename. Recover before inferring deletions.
            if (interrupted || matches!(receipts.get(&name), Some(Restore::Remote(Some(_)) | Restore::Merged { .. })))
                && !root.join(&name).try_exists()?
            {
                if interrupted && !receipts.contains_key(&name) || files.iter().any(|file| file.name == name) {
                    recover(root, &name, &project::destination(root, &name)?, &actual, report)?;
                } else {
                    // Respect a subsequent remote detach without losing the held bytes.
                    report.conflicts.push(conflict(root, &name, &actual)?);
                }
            } else if kastalia_blobs::hash(&actual) != hash {
                report.conflicts.push(conflict(root, &name, &actual)?);
            }
            // Preserve the inode via the recoverable route, including a save during disposal.
            if let Err(reason) = discard(&saved) {
                report.held.insert(saved, reason);
                continue;
            }
        }
        fs::remove_file(record)?;
        fs::remove_dir(dir)?;
    }
    Ok(())
}

fn read_base(path: &Path, owner: NodeId, device: NodeId) -> Result<(Base, Publications, Restores)> {
    let bytes = match project::read_file(path, MAX_BYTES) {
        Ok(bytes) => bytes,
        Err(project::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(e.into()),
    };

    let (page, replica, base, published, restores): (NodeId, NodeId, Base, Publications, Restores) = serde_json::from_slice(&bytes)
        .or_else(|_| {
            serde_json::from_slice::<(NodeId, NodeId, Base, Publications)>(&bytes)
                .map(|(id, dev, base, pubs)| (id, dev, base, pubs, Restores::new()))
        })
        .or_else(|_| {
            serde_json::from_slice::<(NodeId, NodeId, Base)>(&bytes)
                .map(|(id, dev, base)| (id, dev, base, Publications::new(), Restores::new()))
        })
        .map_err(|e| Error::Project(e.to_string()))?;
    if page != owner {
        return Err(Error::Project("project folder belongs to another graph".into()));
    }
    Ok(if replica == device { (base, published, restores) } else { Default::default() })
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
    let holding = tempfile::Builder::new().prefix(HOLDING).tempdir_in(root)?;
    let saved = holding.path().join(path.file_name().expect("project file"));
    let record = serde_json::to_vec(&(name, kastalia_blobs::hash(expected))).map_err(|e| Error::Project(e.to_string()))?;
    // Local appends have no graph restore receipt. Keep an on-disk indication
    // until the replacement has been installed exclusively.
    let origin = holding.path().join(".origin");
    let installing = holding.path().join(".installing");
    project::atomic(if staged.is_some() { &installing } else { &origin }, &record)?;
    match fs::rename(&path, &saved) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
        Ok(()) => {}
    }
    let _ = holding.keep();
    let actual = project::read_file(&saved, MAX_BYTES)?;
    if actual != expected {
        recover(root, name, &path, &actual, report)?;
        return Ok(false);
    }
    if let Some(file) = staged
        && let Err(error) = file.persist_noclobber(&path)
    {
        recover(root, name, &path, &actual, report)?;
        if error.error.kind() == ErrorKind::AlreadyExists {
            return Ok(false);
        }
        return Err(error.error.into());
    }
    if replacement.is_some() {
        fs::rename(installing, origin)?;
    }
    Ok(true)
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
        assert!(report.pending_reasons[project::LIB].contains(&hash));
        assert_eq!(report.restored, ["typst.toml"]);
        ws.blobs().put(&bytes).unwrap();
        assert_eq!(ws.sync_project(&tmp.path().join("user"), false).unwrap().restored, [project::LIB]);
        assert_eq!(fs::read(root.join(project::LIB)).unwrap(), bytes);
        assert_eq!(ws.revision(), rev);
    }

    #[test]
    fn malformed_sources_still_reserve_labels_after_refresh() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        fs::create_dir(&user).unwrap();
        fs::write(user.join(project::BIBLIOGRAPHY), "block: {type: nonsense}\nsmith: {type: nonsense}").unwrap();
        let mut ws = Workspace::open_with_project(&tmp.path().join("graph.db"), None, &user).unwrap();
        let page = ws.page("First").unwrap();
        let first = ws.read(|graph| graph.node(page).unwrap().children[0]);
        ws.sync_project(&user, false).unwrap();
        assert_eq!(ws.ensure_label(first).unwrap(), "block-2");
        assert!(ws.rename_label(first, "smith").is_err());
    }

    #[test]
    fn labels_follow_the_bibliography_overlay() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        fs::create_dir(&user).unwrap();
        fs::write(user.join(project::BIBLIOGRAPHY), "block: {type: Book}").unwrap();
        let mut ws = Workspace::open_with_project(&tmp.path().join("graph.db"), None, &user).unwrap();
        let page = ws.page("First").unwrap();
        let first = ws.read(|graph| graph.node(page).unwrap().children[0]);
        assert_eq!(ws.ensure_label(first).unwrap(), "block-2");
        assert!(ws.rename_label(first, "block").is_err());
        let root = tmp.path().join("typst");
        fs::create_dir(&root).unwrap();
        fs::write(root.join(project::BIBLIOGRAPHY), "other: {type: Book}").unwrap();
        ws.sync_project(&user, false).unwrap();
        assert!(ws.rename_label(first, "other").is_err());
        ws.rename_label(first, "block").unwrap();
        ws.close().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        assert!(ws.rename_label(first, "other").is_err());
    }

    #[test]
    fn rejected_merge_does_not_republish_withdrawn_sources() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("graph.db");
        let user = tmp.path().join("user");
        let root = tmp.path().join("typst");
        let path = root.join(project::BIBLIOGRAPHY);
        fs::create_dir(&root).unwrap();
        let base = "a: {type: Book}\n";
        fs::write(&path, base).unwrap();
        let mut ws = Workspace::open(&db).unwrap();
        ws.sync_project(&user, false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        let task = ws.prepare_project(&user, false).unwrap();
        let set = |text: &str| {
            let file = task.project_file(owner, project::BIBLIOGRAPHY, text.as_bytes()).unwrap();
            Op::File(SetFile {
                node: owner,
                file: file.id,
                entry: Some(file),
            })
        };
        let local = format!("{base}b: {{type: Web}}\n");
        fs::write(&path, &local).unwrap();
        ws.apply_project(&[set(&format!("{base}c: {{type: Book}}\n"))]).unwrap();
        let plan = ws.prepare_project(&user, false).unwrap().run().unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("c:"));
        ws.apply_project(&[set(base)]).unwrap();
        assert!(ws.commit_project(plan).unwrap().is_none());
        ws.close().unwrap();
        let mut ws = Workspace::open(db).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert_eq!(report.published, [project::BIBLIOGRAPHY]);
        assert_eq!(fs::read_to_string(path).unwrap(), local);
        assert!(report.conflicts.is_empty());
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
        assert_eq!(project::scan(&root).unwrap().files.len(), 2);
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
        assert!(ws.prepare_project(&user, false).unwrap().start_anki().unwrap_err().to_string().contains("downloads"));
        assert!(!tmp.path().join("typst").exists());
        project::scaffold(&tmp.path().join("typst")).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert_eq!(report.pending, ["lib.typ", "typst.toml"]);
        assert!(report.pending.iter().all(|name| report.pending_reasons.contains_key(name)));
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

        // Repair a Corrupt Previous Blob Before Displacing Its Only Good Copy.
        let path = ws.blobs().local_path(&kastalia_blobs::hash(b"next")).unwrap();
        fs::write(path, b"lost").unwrap();
        let last = ws.prepare_project(&user, false).unwrap().project_file(owner, "lib.typ", b"last").unwrap();
        ws.apply_project(&[set(last)]).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert!(report.conflicts.is_empty());
        assert_eq!(ws.blobs().get(&kastalia_blobs::hash(b"next")).unwrap(), b"next");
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

    #[test]
    fn writes_through_displaced_handles_survive_restart() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("graph.db");
        let user = tmp.path().join("user");
        let root = tmp.path().join("typst");
        fs::create_dir(&root).unwrap();
        let path = root.join("lib.typ");
        let mut editor = fs::File::create(&path).unwrap();
        editor.write_all(b"old").unwrap();
        let mut ws = Workspace::open(&db).unwrap();
        ws.sync_project(&user, false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        let file = ws.prepare_project(&user, false).unwrap().project_file(owner, "lib.typ", b"new").unwrap();
        ws.apply_project(&[Op::File(SetFile {
            node: owner,
            file: file.id,
            entry: Some(file),
        })])
        .unwrap();
        ws.sync_project(&user, false).unwrap();
        editor.write_all(b" and late").unwrap();
        drop(editor);
        ws.close().unwrap();
        let mut ws = Workspace::open(&db).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(fs::read(root.join(&report.conflicts[0])).unwrap(), b"old and late");
        assert_eq!(fs::read(path).unwrap(), b"new");
        assert!(ws.sync_project(&user, false).unwrap().conflicts.is_empty());
        assert!(!fs::read_dir(root).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with(".kastalia-displaced-")));
    }

    #[test]
    fn rejected_restore_does_not_resurrect_a_detach() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("graph.db");
        let user = tmp.path().join("user");
        let root = tmp.path().join("typst");
        let mut ws = Workspace::open(&db).unwrap();
        project::scaffold(&root).unwrap();
        ws.sync_project(&user, false).unwrap();
        fs::rename(&root, tmp.path().join("moved")).unwrap();
        let plan = ws.prepare_project(&user, false).unwrap().run().unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        ws.apply_project(&[Op::File(SetFile {
            node: owner,
            file: file_id(owner, "lib.typ"),
            entry: None,
        })])
        .unwrap();
        assert!(ws.commit_project(plan).unwrap().is_none());
        ws.close().unwrap();
        let mut ws = Workspace::open(db).unwrap();
        // A Successful Retry Cannot Consume a Receipt for Bytes It Did Not Read.
        let extras = root.join("a");
        fs::create_dir(&extras).unwrap();
        for index in 0..MAX_FILES {
            fs::write(extras.join(format!("{index}.typ")), "").unwrap();
        }
        assert!(ws.sync_project(&user, true).unwrap().limited.contains(&"lib.typ".into()));
        fs::rename(extras, tmp.path().join("extras")).unwrap();
        assert!(ws.sync_project(&user, false).unwrap().published.is_empty());
        assert!(!root.join("lib.typ").exists());
    }

    #[test]
    fn corrupt_current_blob_is_repaired() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let root = tmp.path().join("typst");
        project::scaffold(&root).unwrap();
        ws.sync_project(&user, false).unwrap();
        let bytes = fs::read(root.join("lib.typ")).unwrap();
        let hash = kastalia_blobs::hash(&bytes);
        fs::write(ws.blobs().local_path(&hash).unwrap(), b"bad").unwrap();
        assert!(ws.sync_project(&user, false).unwrap().pending.is_empty());
        assert_eq!(ws.blobs().get(&hash).unwrap(), bytes);
    }

    #[test]
    fn an_oversized_carrier_can_shrink() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let root = tmp.path().join("typst");
        project::scaffold(&root).unwrap();
        ws.sync_project(&user, false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        let task = ws.prepare_project(&user, false).unwrap();
        let ops: Vec<_> = (0..MAX_FILES)
            .map(|i| {
                let f = task.project_file(owner, &format!("remote{i}.typ"), b"x").unwrap();
                Op::File(SetFile { node: owner, file: f.id, entry: Some(f) })
            })
            .collect();
        ws.apply_project(&ops).unwrap();
        fs::remove_file(root.join("lib.typ")).unwrap();
        fs::write(root.join("extra.typ"), "new").unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert_eq!(report.published, ["lib.typ"]);
        assert!(report.limited.iter().any(|path| path == "extra.typ"));
        assert_eq!(ws.read(|graph| graph.nodes[&owner].files.len()), MAX_FILES + 1);
    }

    #[test]
    fn opening_a_missing_folder_restores_before_scaffolding() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("typst");
        let user = tmp.path().join("user");
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("lib.typ"), "custom").unwrap();
        fs::write(root.join("other.typ"), "module").unwrap();
        ws.sync_project(&user, false).unwrap();
        fs::rename(&root, tmp.path().join("elsewhere")).unwrap();
        let plan = ws.prepare_project(&user, false).unwrap().run_for_open().unwrap();
        let (report, _) = ws.commit_project(plan).unwrap().unwrap();
        assert_eq!(report.published, ["typst.toml"]);
        assert_eq!(fs::read(root.join("lib.typ")).unwrap(), b"custom");
        assert_eq!(fs::read(root.join("other.typ")).unwrap(), b"module");
    }

    #[test]
    fn byte_overflow_holds_additions_but_allows_shrinking_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("typst");
        let user = tmp.path().join("user");
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        project::scaffold(&root).unwrap();
        ws.sync_project(&user, false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        // A full incoming file does not fit alongside the existing files. No allocation
        // or download should be needed to accept the smaller local version.
        let mut file = ws.prepare_project(&user, false).unwrap().project_file(owner, "large.txt", b"remote").unwrap();
        file.size = MAX_BYTES as u64;
        ws.apply_project(&[Op::File(SetFile {
            node: owner,
            file: file.id,
            entry: Some(file),
        })])
        .unwrap();
        fs::write(root.join("lib.typ"), "x").unwrap();
        fs::write(root.join("extra.typ"), "new").unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert_eq!(report.published, ["lib.typ"]);
        assert_eq!(report.limited, ["extra.typ", "large.txt"]);
        assert!(!root.join("large.txt").exists());
    }

    #[test]
    fn moving_the_root_during_a_restore_cannot_publish_detaches() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let root = tmp.path().join("typst");
        let user = tmp.path().join("user");
        project::scaffold(&root).unwrap();
        ws.sync_project(&user, false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        let file = ws.prepare_project(&user, false).unwrap().project_file(owner, "lib.typ", b"new").unwrap();
        ws.apply_project(&[Op::File(SetFile {
            node: owner,
            file: file.id,
            entry: Some(file),
        })])
        .unwrap();
        fs::remove_file(root.join("typst.toml")).unwrap();
        fs::remove_file(root.join("lib.typ")).unwrap();
        let rev = ws.revision();
        let result = ws.sync_project_with(
            &user,
            false,
            Some(&|_, _, _, _| {
                fs::rename(&root, tmp.path().join("moved")).unwrap();
                None
            }),
        );
        assert!(result.is_err());
        ws.sync_project(&user, false).unwrap();
        assert_eq!(ws.revision(), rev);
        assert!(root.join("typst.toml").is_file());
        assert_eq!(fs::read(root.join("lib.typ")).unwrap(), b"new");
    }

    #[test]
    fn unavailable_trash_keeps_the_displaced_file_without_blocking_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut report = Report::default();
        for name in ["one.typ", "two.typ"] {
            fs::write(root.join(name), "before").unwrap();
            assert!(install(root, name, Some(b"before"), Some(b"after"), &mut report).unwrap());
        }
        collect_displaced(root, &Restores::new(), &[], &mut report, |path| {
            if path.ends_with("one.typ") {
                return Err("trash unavailable".into());
            }
            fs::remove_file(path).map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(report.held.len(), 1);
        let (saved, reason) = report.held.first_key_value().unwrap();
        assert_eq!(reason, "trash unavailable");
        assert_eq!(fs::read(saved).unwrap(), b"before");
        assert!(saved.parent().unwrap().join(".origin").exists());
        assert_eq!(fs::read_dir(root).unwrap().count(), 3);
    }

    #[test]
    fn an_unread_path_does_not_publish_a_deletion() {
        let tmp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let user = tmp.path().join("user");
        let root = tmp.path().join("typst");
        project::scaffold(&root).unwrap();
        ws.sync_project(&user, false).unwrap();
        fs::remove_file(root.join("lib.typ")).unwrap();
        fs::File::create(root.join("LIB.typ")).unwrap().set_len(MAX_BYTES as u64 + 1).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert_eq!(report.limited, ["LIB.typ"]);
        assert!(report.published.is_empty());
        fs::remove_file(root.join("LIB.typ")).unwrap();
        fs::create_dir(root.join("lib.typ")).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert!(report.published.is_empty());
        assert_eq!(report.skipped, ["lib.typ"]);
    }

    #[test]
    fn interrupted_replacement_cannot_publish_a_detach_after_reversion() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("graph.db");
        let user = tmp.path().join("user");
        let root = tmp.path().join("typst");
        let path = root.join("lib.typ");
        fs::create_dir(&root).unwrap();
        fs::write(&path, "A").unwrap();
        let mut ws = Workspace::open(&db).unwrap();
        ws.sync_project(&user, false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        let task = ws.prepare_project(&user, false).unwrap();
        let set = |bytes| {
            let file = task.project_file(owner, "lib.typ", bytes).unwrap();
            Op::File(SetFile {
                node: owner,
                file: file.id,
                entry: Some(file),
            })
        };
        ws.apply_project(&[set(b"B")]).unwrap();
        // Recreate the crash window with the original in holding and the install receipt on disk.
        drop(ws.prepare_project(&user, false).unwrap().run().unwrap());
        fs::remove_file(&path).unwrap();
        ws.close().unwrap();
        let mut ws = Workspace::open(db).unwrap();
        ws.apply_project(&[set(b"A")]).unwrap();
        assert!(ws.sync_project(&user, false).unwrap().published.is_empty());
        assert_eq!(fs::read(path).unwrap(), b"A");
        assert_eq!(ws.read(|graph| graph.nodes[&owner].files.len()), 1);
    }

    #[test]
    fn adding_sources_is_guarded_and_preserves_the_snapshot() {
        use PersonalSources::*;
        use kastalia_bibliography::import;
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let graph = tmp.path().join("typst");
        let path = graph.join(project::BIBLIOGRAPHY);
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        let snapshot = || project::Project::load(&user, &graph).unwrap();
        let entries = || import("bib", "@book{diaz, author={Díaz, María}, title={Luz}, year={2020}}").unwrap().entries;
        let original = "# From my library\r\na: {type: Book}  # keep";
        fs::create_dir(&user).unwrap();
        fs::write(user.join(project::BIBLIOGRAPHY), original).unwrap();
        let initial = snapshot();
        assert!(initial.personal_sources());
        assert_eq!(initial.bibliography().keys().collect::<Vec<_>>(), ["a"]);
        assert!(ws.prepare_project(&user, true).unwrap().add_sources(&initial, entries(), Copy).is_err());
        assert!(ws.prepare_project(&user, false).unwrap().add_sources(&initial, entries(), Ask).is_err());
        assert!(!path.exists());
        let result = ws.prepare_project(&user, false).unwrap().add_sources(&initial, entries(), Copy).unwrap();
        assert_eq!(result.added, ["diaz"]);
        assert!(fs::read_to_string(&path).unwrap().starts_with(original));
        assert_eq!(ws.sync_project(&user, false).unwrap().published, [project::BIBLIOGRAPHY]);
        let local = snapshot();
        assert!(!local.personal_sources());
        assert_eq!(local.bibliography().keys().collect::<Vec<_>>(), ["a", "diaz"]);
        assert_eq!(ws.prepare_project(&user, false).unwrap().add_sources(&local, entries(), Ask).unwrap().identical, ["diaz"]);
        fs::write(&path, "bad: [").unwrap();
        assert!(ws.prepare_project(&user, false).unwrap().add_sources(&local, entries(), Ask).unwrap_err().to_string().contains("changed"));
        assert!(ws.prepare_project(&user, false).unwrap().add_sources(&snapshot(), entries(), Ask).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "bad: [");
        assert_eq!(fs::read_to_string(user.join(project::BIBLIOGRAPHY)).unwrap(), original);
    }

    #[test]
    fn interrupted_local_append_recovers_before_sync() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let graph = tmp.path().join("typst");
        let path = graph.join(project::BIBLIOGRAPHY);
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        fs::create_dir(&graph).unwrap();
        let old = b"one: {type: Book}";
        fs::write(&path, old).unwrap();
        ws.sync_project(&user, false).unwrap();
        let holding = graph.join(format!("{HOLDING}test"));
        fs::create_dir(&holding).unwrap();
        fs::write(holding.join(".installing"), serde_json::to_vec(&(project::BIBLIOGRAPHY, kastalia_blobs::hash(old))).unwrap()).unwrap();
        fs::rename(&path, holding.join(project::BIBLIOGRAPHY)).unwrap();
        assert!(ws.sync_project(&user, false).unwrap().published.is_empty());
        assert_eq!(fs::read(path).unwrap(), old);
    }
}

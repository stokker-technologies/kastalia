/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Reconcile only the graph's own folder. The user overlay never enters the graph.
//
// Each file is compared with the version this device last had in common with the graph. A change on
// one side goes to the other. When both sides changed, the newest version takes the path and the
// other is kept beside it as a conflict copy; an edit always beats a deletion.

/* === Imports === */

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use kastalia_blobs::BlobStore;

use kastalia_domain::{CreateNode, File, FileId, Kind, NodeId, Op, SetFile, UndeleteNode};
use kastalia_storage::Log;
use kastalia_typst::{self as project, MAX_BYTES, MAX_FILES};

use crate::{Error, Result, Workspace, mime};

/* === Constants === */

pub const PRINCIPAL: &str = "typst";

/// Folders in which releases up to 0.1.12 set replaced files aside.
const DISPLACED: &str = ".kastalia-displaced-";

/* === Type Aliases === */

/// The hash of each file as this device and the graph last had it in common.
type Base = BTreeMap<String, String>;

/// The counter of this device's own latest write of each file, until another device's replaces it.
type Published = BTreeMap<String, i64>;

type Sizes = BTreeMap<String, u64>;

/* === Structs === */

#[derive(Debug, Default)]
pub struct Report {
    pub published: Vec<String>,
    pub restored: Vec<String>,

    /// Copies of the older version of files that changed here and on another device.
    pub conflicts: Vec<String>,

    /// Files that wait for another pass, each with the reason.
    pub pending: BTreeMap<String, String>,

    /// Files outside the graph or snapshot budget, retained for a future pass.
    pub limited: Vec<String>,
    pub local_only: Vec<String>,
    pub skipped: Vec<String>,
}

/// What adding a library changed in the graph's Typst folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AddedLibrary {
    pub created: bool,
    pub imported: bool,
}

/// Snapshot of the carrier and the right to publish at one revision.
pub struct Task {
    database: PathBuf,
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
    gate: Arc<Mutex<()>>,
}

/// A single-use reconciliation result. Drop it to abandon the pending edit.
pub struct Prepared {
    task: Task,
    ops: Vec<Op>,
    report: Report,
    overlay: project::Project,
    source_keys: HashSet<String>,

    /// The state and the ownership marker to put in place once the edit is committed.
    state: Option<tempfile::NamedTempFile>,
    marker: Option<tempfile::NamedTempFile>,
}

/// What one pass has done so far.
#[derive(Default)]
struct Pass {
    base: Base,
    published: Published,
    report: Report,
    ops: Vec<Op>,

    /// The files of `ops`, with the hash and the counter each has once they are committed.
    writes: BTreeMap<String, (Option<String>, i64)>,

    /// Files this pass wrote to the folder or removed from it.
    installed: BTreeMap<String, Option<Vec<u8>>>,

    /// Sizes in the graph and in the folder, both held to the project's limits.
    graph_sizes: Sizes,
    disk_sizes: Sizes,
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

/* === Implementations === */

impl Pass {
    /// Takes note that the folder and the graph now hold the same version of `name`.
    fn agree(&mut self, name: &str, hash: Option<&String>) {
        if self.base.get(name) != hash {
            self.published.remove(name);
        }
        match hash {
            Some(hash) => self.base.insert(name.into(), hash.clone()),
            None => self.base.remove(name),
        };
    }

    fn wait(&mut self, name: &str, reason: impl Into<String>) {
        self.report.pending.insert(name.into(), reason.into());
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
            gate: self.project_gate.clone(),
        })
    }

    /// None requests another pass. A stale plan never publishes or advances the base.
    pub fn commit_project(&mut self, prepared: Prepared) -> Result<Option<(Report, project::Project)>> {
        let task = &prepared.task;
        if !Arc::ptr_eq(&self.project_gate, &task.gate)
            || self.store().graph_id() != task.graph
            || self.store().device_id() != task.device
            || self.revision() != task.revision
            || self.store().local_counter() != task.counter
            || task.writable != (!task.read_only && self.store().can_edit_project()?)
            || task.waiting != self.store().awaiting_blobs()?
        {
            return Ok(None);
        }
        if !prepared.ops.is_empty() {
            self.apply_project(&prepared.ops)?;
        }
        if let Some(state) = prepared.state {
            state.persist(&task.state).map_err(|err| err.error)?;
        }
        if let Some(marker) = prepared.marker {
            claim(&task.root, marker)?;
        }
        self.source_keys = prepared.source_keys;
        Ok(Some((prepared.report, prepared.overlay)))
    }

    /// Synchronous entry point for headless clients.
    pub fn sync_project(&mut self, user: &Path, read_only: bool) -> Result<Report> {
        let prepared = self.prepare_project(user, read_only)?.run()?;
        self.commit_project(prepared)?
            .map(|(report, _)| report)
            .ok_or_else(|| Error::Project("project changed during reconciliation, retry".into()))
    }
}

impl Task {
    /// Install a Typst library and its import off the UI thread, then schedule a normal publication pass.
    pub fn add_library(self, library: &str, source: &str) -> Result<AddedLibrary> {
        if !self.writable {
            return Err(Error::Project("read-only graph".into()));
        }
        let pending = || Error::Project("Typst files are still syncing. Wait for downloads to finish and try again.".into());
        if self.waiting {
            return Err(pending());
        }
        let _gate = self.gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let root = &self.root;
        project::check_roots(&self.user, root)?;
        let owner = NodeId::project(self.graph);
        let (base, _) = read_state(&self.state, owner, self.device)?;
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
        let changes = project::add_library(&disk.files, library, source)?;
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
            return Err(Error::Project("Typst folder changed during setup, retry".into()));
        }
        for (name, bytes) in &changes {
            let expected = disk.files.get(name).map(Vec::as_slice);
            if !ownership.current() || !install(root, name, expected, Some(bytes))? {
                return Err(Error::Project(format!("{name} or its folder changed during setup, retry")));
            }
        }
        Ok(AddedLibrary {
            created: changes.contains_key(library),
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
        let _gate = self.gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        project::check_roots(&self.user, &self.root)?;
        let owner = NodeId::project(self.graph);
        read_state(&self.state, owner, self.device)?;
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
        if !disk.stamp.current() || !install(&self.root, NAME, expected, Some(updated.as_bytes()))? {
            return Err(changed());
        }
        Ok(report)
    }

    /// Runs off the UI thread, one pass at a time.
    pub fn run(self) -> Result<Prepared> {
        self.reconcile(false)
    }

    /// Open a graph project without seeding over pending or restorable graph files.
    pub fn run_for_open(self) -> Result<Prepared> {
        self.reconcile(true)
    }

    fn reconcile(self, open: bool) -> Result<Prepared> {
        let gate = self.gate.clone();
        let _gate = gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let root = &self.root;
        let owner = NodeId::project(self.graph);
        project::check_roots(&self.user, root)?;
        let mut saved = read_state(&self.state, owner, self.device)?;
        if project::directory(root)? {
            check_owner(root, owner)?;
            clear_displaced(root)?;
        }
        let mut pass = Pass::default();
        let mut remote = BTreeMap::new();
        let mut invalid = BTreeSet::new();
        for file in &self.files {
            if !project::allowed(&file.name) || file.id != file_id(owner, &file.name) || kastalia_blobs::check(&file.hash).is_err() {
                // A Malformed Replacement Is Not a Detach of the Previous Path.
                invalid.insert(file.id);
                pass.report.skipped.push(file.name.clone());
                continue;
            }
            remote.insert(file.name.clone(), file);
        }
        if open && self.waiting {
            fs::create_dir_all(root)?;
        } else if open {
            project::scaffold_except(root, |name| remote.contains_key(name) || invalid.contains(&file_id(owner, name)))?;
        }
        pass.graph_sizes = remote.iter().map(|(name, file)| (name.clone(), file.size)).collect();
        let mut disk = project::scan_for_sync(root, &pass.graph_sizes)?;
        let marked = disk.exists && check_owner(root, owner)?;
        if !disk.stamp.current() {
            return Err(Error::Project("project folder changed during scan, retry".into()));
        }
        pass.disk_sizes = disk.files.iter().map(|(name, bytes)| (name.clone(), bytes.len() as u64)).collect();
        pass.published.clone_from(&saved.1);
        // A Folder That Is Gone or New Has Nothing in Common With the Graph, So Its Files Come Back.
        if marked && !self.deleted {
            pass.base.clone_from(&saved.0);
        }
        if self.writable && self.deleted {
            pass.ops.push(Op::Undelete(UndeleteNode { node: owner }));
        } else if !self.exists {
            pass.ops.push(Op::Create(CreateNode::project(self.graph)));
        }

        let names: BTreeSet<String> = disk.files.keys().chain(remote.keys()).chain(pass.base.keys()).cloned().collect();
        pass.report.limited.clone_from(&disk.limited);
        pass.report.skipped.extend(disk.skipped.iter().cloned());
        let mut bad = project::collisions(names.iter().chain(&disk.limited).map(String::as_str));
        bad.extend(names.iter().filter(|name| skipped(&pass.report.skipped, name)).cloned());
        let mut settled = Ok(());
        for name in names.iter().filter(|name| !disk.limited.contains(name)) {
            if bad.contains(name) || !project::allowed(name) || invalid.contains(&file_id(owner, name)) {
                pass.report.skipped.push(name.clone());
                continue;
            }
            settled = self.settle(&mut pass, name, disk.files.get(name).map(Vec::as_slice), remote.get(name).copied());
            if settled.is_err() {
                break;
            }
        }
        // What Is Installed Is in Common From Now On, Even When the Rest of the Pass Is Abandoned.
        let mut owned = marked;
        if !pass.installed.is_empty() {
            owned = marked && check_owner(root, owner)?;
            if !owned {
                pass.base.retain(|name, _| root.join(name).is_file());
            }
            saved = (pass.base.clone(), pass.published.clone());
            self.stage_state(&saved)?.persist(&self.state).map_err(|err| err.error)?;
            if !owned && project::directory(root)? {
                claim(root, project::stage(&root.join(project::OWNER), owner.to_string().as_bytes())?)?;
                owned = true;
            }
        }
        settled?;

        let mut next = (std::mem::take(&mut pass.base), std::mem::take(&mut pass.published));
        for (name, (hash, counter)) in std::mem::take(&mut pass.writes) {
            if let Some(hash) = hash {
                next.0.insert(name.clone(), hash);
                next.1.insert(name, counter);
            } else {
                next.0.remove(&name);
                next.1.remove(&name);
            }
        }
        if !self.exists && pass.ops.len() == 1 {
            pass.ops.clear();
        }
        let state = if next == saved { None } else { Some(self.stage_state(&next)?) };
        let marker = if !owned && !next.0.is_empty() && project::directory(root)? {
            Some(project::stage(&root.join(project::OWNER), owner.to_string().as_bytes())?)
        } else {
            None
        };

        let Pass { mut report, installed, ops, .. } = pass;
        for (name, bytes) in installed {
            match bytes {
                Some(bytes) => disk.files.insert(name, bytes),
                None => disk.files.remove(&name),
            };
        }
        let mut user = project::scan(&self.user)?;
        trim_overlay(&mut user, &disk, &mut report);
        report.limited.sort();
        report.limited.dedup();
        let overlay = project::Project::overlay(user, disk)?;
        // A damaged entry still owns its name while the user repairs it.
        let sources = overlay.bibliography();
        let source_keys = sources.keys().map(str::to_owned).chain(sources.problems.iter().filter_map(|p| p.key.clone())).collect();
        Ok(Prepared {
            task: self,
            ops,
            report,
            overlay,
            source_keys,
            state,
            marker,
        })
    }

    /// Brings `ours`, the file in the folder, and `theirs`, the graph's version of it, together.
    fn settle(&self, pass: &mut Pass, name: &str, ours: Option<&[u8]>, theirs: Option<&File>) -> Result<()> {
        let local = ours.map(kastalia_blobs::hash);
        let hash = theirs.map(|file| &file.hash);
        if local.as_ref() == hash {
            if let (Some(bytes), Some(file)) = (ours, theirs) {
                if bytes.len() as u64 != file.size {
                    pass.report.skipped.push(name.into());
                    return Ok(());
                }
                self.ensure_blob(bytes, &file.hash)?;
            }
            pass.agree(name, hash);
            return Ok(());
        }
        let edited = local.as_ref() != pass.base.get(name);
        let incoming = hash != pass.base.get(name);
        if edited && !self.writable {
            pass.report.local_only.push(name.into());
            return Ok(());
        }
        // Another Device May Have Written the File Without Having Seen What This One Wrote.
        let overtaken = match pass.published.get(name) {
            Some(&counter) if incoming => {
                !Log::open(&self.database)?.file_follows(file_id(NodeId::project(self.graph), name), (self.device, counter))?
            }
            _ => false,
        };
        let both = incoming && (edited || overtaken);
        if self.waiting && (edited || overtaken) {
            pass.wait(name, "waiting for withheld sync operations");
            return Ok(());
        }
        let content = match theirs.filter(|_| incoming) {
            Some(file) if !fits(&pass.disk_sizes, name, file.size) => {
                pass.report.limited.push(name.into());
                return Ok(());
            }
            Some(file) if !self.blobs.has(&file.hash)? => {
                pass.wait(name, format!("waiting for blob {}", file.hash));
                return Ok(());
            }
            Some(file) => match self.blobs.get_limited(&file.hash, file.size) {
                Ok(bytes) => Some(bytes),
                Err(kastalia_blobs::Error::Limit(_) | kastalia_blobs::Error::Corrupt(_)) => {
                    pass.report.skipped.push(name.into());
                    return Ok(());
                }
                Err(error) => return Err(error.into()),
            },
            None => None,
        };
        let publish = if both { self.writable && ours.is_some() && (theirs.is_none() || self.newer(name)?) } else { edited };
        if publish {
            return self.publish(pass, name, ours, content.as_deref());
        }
        if let (Some(bytes), Some(hash)) = (ours, &local) {
            if both {
                pass.report.conflicts.push(conflict(&self.root, name, bytes)?);
            } else {
                // The Blob Store Keeps the Version That Is About to Be Replaced.
                self.ensure_blob(bytes, hash)?;
            }
        }
        if !install(&self.root, name, ours, content.as_deref())? {
            pass.wait(name, "saved again meanwhile");
            return Ok(());
        }
        pass.agree(name, hash);
        pass.report.restored.push(name.into());
        match &content {
            Some(bytes) => pass.disk_sizes.insert(name.into(), bytes.len() as u64),
            None => pass.disk_sizes.remove(name),
        };
        pass.installed.insert(name.into(), content);
        Ok(())
    }

    /// Writes the folder's version to the graph, keeping `replaced`, a version it did not build on.
    fn publish(&self, pass: &mut Pass, name: &str, content: Option<&[u8]>, replaced: Option<&[u8]>) -> Result<()> {
        // Something the Scan Could Not Read Is Not a Deletion.
        if content.is_none() && self.root.join(name).try_exists()? {
            pass.report.skipped.push(name.into());
            return Ok(());
        }
        if content.is_some_and(|bytes| !fits(&pass.graph_sizes, name, bytes.len() as u64)) {
            pass.report.limited.push(name.into());
            return Ok(());
        }
        let owner = NodeId::project(self.graph);
        let entry = content.map(|bytes| self.project_file(owner, name, bytes)).transpose()?;
        if let Some(bytes) = replaced {
            pass.report.conflicts.push(conflict(&self.root, name, bytes)?);
        }
        match &entry {
            Some(file) => pass.graph_sizes.insert(name.into(), file.size),
            None => pass.graph_sizes.remove(name),
        };
        let hash = entry.as_ref().map(|file| file.hash.clone());
        pass.ops.push(Op::File(SetFile {
            node: owner,
            file: file_id(owner, name),
            entry,
        }));
        pass.writes.insert(name.into(), (hash, self.counter + pass.ops.len() as i64));
        pass.report.published.push(name.into());
        Ok(())
    }

    /// Whether the file in the folder was saved after the graph's version was written.
    fn newer(&self, name: &str) -> Result<bool> {
        let saved = fs::metadata(self.root.join(name))?.modified()?;
        let saved = saved.duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as i64);
        let written = Log::open(&self.database)?.file_written(file_id(NodeId::project(self.graph), name))?;
        Ok(written.is_none_or(|written| saved > written))
    }

    fn stage_state(&self, (base, published): &(Base, Published)) -> Result<tempfile::NamedTempFile> {
        let bytes =
            serde_json::to_vec(&(NodeId::project(self.graph), self.device, base, published)).map_err(|e| Error::Project(e.to_string()))?;
        Ok(project::stage(&self.state, &bytes)?)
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
    let Ok((base, _)) = read_state(&state, owner, store.device_id()) else {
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

/// Marks the folder as this graph's, now that files synchronized.
fn claim(root: &Path, marker: tempfile::NamedTempFile) -> Result<()> {
    match marker.persist_noclobber(root.join(project::OWNER)) {
        Err(error) if error.error.kind() != ErrorKind::AlreadyExists => Err(error.error.into()),
        _ => Ok(()),
    }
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
fn fits(sizes: &Sizes, name: &str, size: u64) -> bool {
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

/// Moves a file or folder to the trash. On macOS this asks the file manager directly rather than
/// Finder, which needs an automation permission.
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

/// Releases up to 0.1.12 left the files they replaced in folders of their own.
fn clear_displaced(root: &Path) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(DISPLACED) && entry.file_type()?.is_dir() {
            to_trash(&entry.path()).ok();
        }
    }
    Ok(())
}

/// The base and this device's writes, both empty for a state another device wrote.
fn read_state(path: &Path, owner: NodeId, device: NodeId) -> Result<(Base, Published)> {
    type State = (NodeId, NodeId, Base, Published);
    let bytes = match project::read_file(path, MAX_BYTES) {
        Ok(bytes) => bytes,
        Err(project::Error::Io(e)) if e.kind() == ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(e.into()),
    };
    // Earlier Releases Wrote Pending Restores Behind These Fields, or Fewer Fields.
    let (page, replica, base, published) = serde_json::from_slice::<State>(&bytes)
        .or_else(|_| {
            serde_json::from_slice::<(NodeId, NodeId, Base, Published, serde::de::IgnoredAny)>(&bytes)
                .map(|(page, replica, base, published, _)| (page, replica, base, published))
        })
        .or_else(|_| {
            serde_json::from_slice::<(NodeId, NodeId, Base)>(&bytes).map(|(page, replica, base)| (page, replica, base, Published::new()))
        })
        .map_err(|e| Error::Project(e.to_string()))?;
    if page != owner {
        return Err(Error::Project("project folder belongs to another graph".into()));
    }
    Ok(if replica == device { (base, published) } else { Default::default() })
}

/// Replaces or removes a file that still holds `expected`; false when it was saved meanwhile. The
/// blob store or a conflict copy already keeps what is replaced.
fn install(root: &Path, name: &str, expected: Option<&[u8]>, replacement: Option<&[u8]>) -> Result<bool> {
    let path = project::destination(root, name)?;
    let staged = replacement.map(|bytes| project::stage(&path, bytes)).transpose()?;
    let current = match project::read_file(&path, MAX_BYTES) {
        Ok(bytes) => Some(bytes),
        Err(project::Error::Io(e)) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    if current.as_deref() != expected {
        return Ok(false);
    }
    match staged {
        Some(file) if expected.is_some() => {
            file.persist(&path).map_err(|err| err.error)?;
        }
        Some(file) => match file.persist_noclobber(&path) {
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => return Ok(false),
            done => {
                done.map_err(|err| err.error)?;
            }
        },
        None if expected.is_some() && to_trash(&path).is_err() => fs::remove_file(&path)?,
        None => {}
    }
    Ok(true)
}

/// Writes `content` beside `name`, unless a copy from today holds it already.
fn conflict(root: &Path, name: &str, content: &[u8]) -> Result<String> {
    let (stem, ext) = name.rsplit_once('.').expect("allowed files have extensions");
    let date = time::OffsetDateTime::now_utc().date();
    let mut number = 1;
    loop {
        let suffix = if number == 1 { String::new() } else { format!(" {number}") };
        let copy = format!("{stem} (conflict {date}){suffix}.{ext}");
        let path = project::destination(root, &copy)?;
        if !path.try_exists()? {
            project::atomic(&path, content)?;
            return Ok(copy);
        }
        if project::read_file(&path, MAX_BYTES)? == content {
            return Ok(copy);
        }
        number += 1;
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::QueryScope;
    use kastalia_domain::{Query, file_block, query};
    use kastalia_storage::LinkState as _;
    use std::fs;

    /// Another device's version of a project file.
    fn set(ws: &Workspace, name: &str, bytes: &[u8]) -> Op {
        let owner = NodeId::project(ws.store().graph_id());
        let file = ws.prepare_project(Path::new("user"), false).unwrap().project_file(owner, name, bytes).unwrap();
        Op::File(SetFile {
            node: owner,
            file: file.id,
            entry: Some(file),
        })
    }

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
        assert_eq!(report.pending.len(), 1);
        assert!(report.pending[project::LIB].contains(&hash));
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
            assert!(!install(dir.path(), "lib.typ", Some(b"scanned"), replacement).unwrap());
            assert_eq!(fs::read(&path).unwrap(), b"editor save");
        }
        assert!(!install(dir.path(), "lib.typ", None, Some(b"incoming")).unwrap());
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
        assert!(ws.prepare_project(&user, false).unwrap().add_library("cards.typ", "").unwrap_err().to_string().contains("downloads"));
        assert!(!tmp.path().join("typst").exists());
        project::scaffold(&tmp.path().join("typst")).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert_eq!(report.pending.keys().collect::<Vec<_>>(), ["lib.typ", "typst.toml"]);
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
    fn retries_reuse_conflict_copies() {
        let tmp = tempfile::tempdir().unwrap();
        let copy = conflict(tmp.path(), "lib.typ", b"local").unwrap();
        assert_eq!(conflict(tmp.path(), "lib.typ", b"local").unwrap(), copy);
        assert_ne!(conflict(tmp.path(), "lib.typ", b"other").unwrap(), copy);
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn background_preparation_rejects_a_stale_graph_and_leaves_later_saves_for_the_next_pass() {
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
        ws.page("Meanwhile").unwrap();
        assert!(ws.commit_project(plan).unwrap().is_none());
        let plan = run(&ws);
        fs::write(root.join("lib.typ"), "edited").unwrap();
        assert_eq!(ws.commit_project(plan).unwrap().unwrap().0.published.len(), 2);
        let report = ws.sync_project(&user, false).unwrap();
        assert_eq!(report.published, ["lib.typ"]);
        assert!(report.conflicts.is_empty());
        assert_eq!(fs::read(root.join("lib.typ")).unwrap(), b"edited");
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
    fn an_installed_version_is_not_published_after_a_reversion() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("graph.db");
        let user = tmp.path().join("user");
        let root = tmp.path().join("typst");
        let path = root.join("lib.typ");
        fs::create_dir(&root).unwrap();
        fs::write(&path, "A").unwrap();
        let mut ws = Workspace::open(&db).unwrap();
        ws.sync_project(&user, false).unwrap();
        ws.apply_project(&[set(&ws, "lib.typ", b"B")]).unwrap();
        // The App Stops After the Pass Wrote the File and Before It Was Committed.
        drop(ws.prepare_project(&user, false).unwrap().run().unwrap());
        assert_eq!(fs::read(&path).unwrap(), b"B");
        ws.close().unwrap();
        let mut ws = Workspace::open(db).unwrap();
        ws.apply_project(&[set(&ws, "lib.typ", b"A")]).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert!(report.published.is_empty() && report.conflicts.is_empty());
        assert_eq!(fs::read(path).unwrap(), b"A");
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
    fn a_state_from_an_earlier_release_is_read_and_its_holding_folders_go() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("graph.db");
        let user = tmp.path().join("user");
        let root = tmp.path().join("typst");
        let mut ws = Workspace::open(&db).unwrap();
        project::scaffold(&root).unwrap();
        ws.sync_project(&user, false).unwrap();
        let owner = NodeId::project(ws.store().graph_id());
        let path = project::state_for(&db);
        let (base, published) = read_state(&path, owner, ws.store().device_id()).unwrap();
        assert_eq!((base.len(), published.len()), (2, 2));
        let restores = serde_json::json!({ "lib.typ": null, "a.typ": { "installed": "00", "remote": "11" } });
        for bytes in [
            serde_json::to_vec(&(owner, ws.store().device_id(), &base, &published, restores)).unwrap(),
            serde_json::to_vec(&(owner, ws.store().device_id(), &base)).unwrap(),
        ] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(read_state(&path, owner, ws.store().device_id()).unwrap().0, base);
            fs::write(root.join("lib.typ"), "edited").unwrap();
            assert!(ws.sync_project(&user, false).unwrap().conflicts.is_empty());
        }
        let displaced = root.join(format!("{DISPLACED}abc"));
        fs::create_dir(&displaced).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert!(report.skipped.is_empty() && report.published.is_empty());
    }

    #[test]
    fn the_newest_version_wins_and_the_other_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let root = tmp.path().join("typst");
        let path = root.join("lib.typ");
        let mut ws = Workspace::open(tmp.path().join("graph.db")).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(&path, "base").unwrap();
        ws.sync_project(&user, false).unwrap();

        // Saved Before the Other Device's Version Was Written.
        fs::write(&path, "older").unwrap();
        fs::File::options().write(true).open(&path).unwrap().set_modified(UNIX_EPOCH).unwrap();
        ws.apply_project(&[set(&ws, "lib.typ", b"theirs")]).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert_eq!((report.restored, report.conflicts.len()), (vec!["lib.typ".to_owned()], 1));
        assert_eq!(fs::read(&path).unwrap(), b"theirs");
        assert_eq!(fs::read(root.join(&report.conflicts[0])).unwrap(), b"older");
        ws.sync_project(&user, false).unwrap();

        // Saved After It.
        ws.apply_project(&[set(&ws, "lib.typ", b"theirs again")]).unwrap();
        fs::write(&path, "newer").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        let report = ws.sync_project(&user, false).unwrap();
        assert_eq!((report.published, report.conflicts.len()), (vec!["lib.typ".to_owned()], 1));
        assert_eq!(fs::read(&path).unwrap(), b"newer");
        assert_eq!(fs::read(root.join(&report.conflicts[0])).unwrap(), b"theirs again");
        ws.sync_project(&user, false).unwrap();

        // An Edit Beats a Deletion, on Either Side.
        let owner = NodeId::project(ws.store().graph_id());
        fs::write(&path, "kept").unwrap();
        ws.apply_project(&[Op::File(SetFile {
            node: owner,
            file: file_id(owner, "lib.typ"),
            entry: None,
        })])
        .unwrap();
        assert_eq!(ws.sync_project(&user, false).unwrap().published, ["lib.typ"]);
        assert_eq!(fs::read(&path).unwrap(), b"kept");
        fs::remove_file(&path).unwrap();
        ws.apply_project(&[set(&ws, "lib.typ", b"edited")]).unwrap();
        assert_eq!(ws.sync_project(&user, false).unwrap().restored, ["lib.typ"]);
        assert_eq!(fs::read(&path).unwrap(), b"edited");
    }
}

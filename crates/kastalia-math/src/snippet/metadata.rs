/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Read labelled metadata from separately compiled blocks in one sandboxed worker, as JSON.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

// Third Party Imports
use kastalia_typst::{BIBLIOGRAPHY, HELPERS, Project};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use typst::foundations::{Label, Selector};
use typst::introspection::{Introspector, MetadataElem};

// Local Imports
use super::{CACHE_LIMIT, Fonts, Snippets, TIME_LIMIT, cited_keys, compile, read_frame, selected_project, write_frame};
use crate::{Error, Result};

/* === Constants === */

/// Zero prefixes project snippets. Standalone snippets start with JSON.
pub(super) const REQUEST: u8 = 1;
const BATCH: usize = 64;
const MAX_TIME: Duration = Duration::from_secs(15);
const CACHE_BYTES: usize = 32 * 1024 * 1024;
const OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const OVERFLOW: &str = "These blocks hold more than 4 MiB of values. Choose fewer blocks.";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The values one block's metadata holds under a label, each as JSON and in document order, or why the
/// block did not typeset.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Values {
    pub values: Vec<String>,
    pub error: Option<String>,
}

#[derive(Default)]
pub(super) struct Cache {
    entries: HashMap<[u8; 32], Arc<Values>>,
    bytes: usize,
}

/* === Enums === */

#[derive(Serialize, Deserialize)]
enum Reply {
    Values(Vec<Values>),
}

/* === Traits === */

/* === Implementations === */

impl Values {
    fn estimated_bytes(&self) -> usize {
        size_of::<Self>()
            + self.error.as_ref().map_or(0, String::capacity)
            + self.values.capacity() * size_of::<String>()
            + self.values.iter().map(String::capacity).sum::<usize>()
    }

    // Charge repeated cache hits before the caller copies them out.
    fn bounded(self: Arc<Self>, remaining: &mut usize) -> Arc<Self> {
        if self.values.is_empty() && self.error.is_none() {
            return self;
        }
        if let Some(left) = remaining.checked_sub(self.estimated_bytes()) {
            *remaining = left;
            self
        } else {
            static FAILED: LazyLock<Arc<Values>> = LazyLock::new(|| {
                Arc::new(Values {
                    values: Vec::new(),
                    error: Some(OVERFLOW.into()),
                })
            });
            FAILED.clone()
        }
    }
}

impl Cache {
    fn insert(&mut self, key: [u8; 32], values: Arc<Values>) {
        if self.entries.contains_key(&key) {
            return;
        }
        let bytes = values.estimated_bytes();
        if bytes > CACHE_BYTES {
            return;
        }
        if self.entries.len() >= CACHE_LIMIT || self.bytes + bytes > CACHE_BYTES {
            self.entries.clear();
            self.bytes = 0;
        }
        self.bytes += bytes;
        self.entries.insert(key, values);
    }
}

impl Snippets {
    /// What the metadata labelled `label` holds in each block, such as `#metadata((a: 1))<label>`.
    /// Call it off the UI thread. Results follow input order, and only a worker failure fails the
    /// call as a whole. It checks the caller's `remaining` time between stages. Each worker is
    /// bounded by both the usual sandbox limit and the time left for the whole request.
    pub fn metadata(
        &self, project: Option<&Project>, label: &str, blocks: &[String], remaining: impl Fn() -> Result<Duration>,
    ) -> Result<Vec<Arc<Values>>> {
        let mut available = OUTPUT_BYTES;
        let mut results = Vec::with_capacity(blocks.len());
        // Only blocks with the same citation selection can share a worker snapshot.
        let mut missing = BTreeMap::new();
        let has_sources = project.is_some_and(|p| p.files().contains_key(BIBLIOGRAPHY));
        for (index, source) in blocks.iter().enumerate() {
            remaining()?;
            let key = fingerprint(project, label, source);
            let cached = self.metadata.lock().unwrap_or_else(|e| e.into_inner()).entries.get(&key).cloned();
            if cached.is_none() {
                let keys = if has_sources { cited_keys(source) } else { Vec::new() };
                missing.entry(keys).or_insert_with(Vec::new).push((index, key));
            }
            results.push(cached.map(|values| values.bounded(&mut available)));
        }
        for (keys, group) in missing {
            remaining()?;
            let selected = project.map(|p| selected_project(p, &keys)).transpose()?;
            for batch in group.chunks(BATCH) {
                let sources: Vec<_> = batch.iter().map(|&(index, _)| blocks[index].as_str()).collect();
                let found = self.ask_metadata(selected.as_deref(), label, &sources, &remaining)?;
                remaining()?;
                let mut cache = self.metadata.lock().unwrap_or_else(|e| e.into_inner());
                for (&(index, key), values) in batch.iter().zip(found) {
                    let values = Arc::new(values);
                    // An overflow depends on the other sources in this worker batch.
                    if values.error.as_deref() != Some(OVERFLOW) {
                        cache.insert(key, values.clone());
                    }
                    results[index] = Some(values.bounded(&mut available));
                }
            }
        }
        results.into_iter().collect::<Option<_>>().ok_or(Error::Stopped)
    }

    fn ask_metadata(
        &self, project: Option<&Project>, label: &str, sources: &[&str], remaining: impl Fn() -> Result<Duration>,
    ) -> Result<Vec<Values>> {
        let mut input = vec![REQUEST];
        postcard::to_io(&(project, label, sources), &mut input).map_err(|e| Error::Worker(e.to_string()))?;
        let timeout = TIME_LIMIT + Duration::from_millis(200) * (sources.len() as u32 - 1);
        let output = self.run(input, timeout.min(MAX_TIME).min(remaining()?))?;
        let (Reply::Values(values), payload) = read_frame(&output)?;
        if values.len() != sources.len() || !payload.is_empty() {
            return Err(Error::Stopped);
        }
        Ok(values)
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Covers all worker inputs, including the built-in helpers and effective project files.
fn fingerprint(project: Option<&Project>, label: &str, source: &str) -> [u8; 32] {
    static HELPERS_HASH: LazyLock<[u8; 32]> = LazyLock::new(|| Sha256::digest(HELPERS).into());
    let mut hash = Sha256::new();
    hash.update(b"kastalia-metadata-v1");
    hash.update((label.len() as u64).to_le_bytes());
    hash.update(label);
    hash.update(*HELPERS_HASH);
    hash.update([u8::from(project.is_some())]);
    if let Some(project) = project {
        hash.update(project.fingerprint());
    }
    hash.update(source);
    hash.finalize().into()
}

pub(super) fn answer(input: Vec<u8>) -> Option<Vec<u8>> {
    let (project, label, blocks): (Option<Project>, String, Vec<String>) = postcard::from_bytes(&input[1..]).ok()?;
    drop(input);
    if blocks.len() > BATCH {
        return None;
    }
    let project = project.as_ref();
    let fonts = Fonts::for_project(project);
    let selector = Selector::Label(Label::construct(label.as_str().into()).ok()?);
    let mut answers = Vec::with_capacity(blocks.len());
    let mut available = OUTPUT_BYTES;
    for source in blocks {
        // Bound the worker reply too. Stop reading metadata as soon as a
        // source overflows and release its partial result for the next source.
        let mut left = available;
        let values = compile(&fonts, project, &source).and_then(|document| {
            document
                .introspector()
                .query(&selector)
                .iter()
                .map(|content| {
                    let metadata = content
                        .to_packed::<MetadataElem>()
                        .ok_or_else(|| Error::Typst(format!("<{label}> is on something other than metadata")))?;
                    let value = serde_json::to_string(&metadata.value).map_err(|error| Error::Typst(error.to_string()))?;
                    left = left.checked_sub(size_of::<String>() + value.len()).ok_or_else(|| Error::Typst(OVERFLOW.into()))?;
                    Ok(value)
                })
                .collect()
        });
        answers.push(match values {
            Ok(values) => {
                available = left;
                Values { values, error: None }
            }
            Err(error) => {
                let mut message = error.to_string();
                message.truncate(message.floor_char_boundary(4096));
                Values { values: Vec::new(), error: Some(message) }
            }
        });
    }
    Some(write_frame(&Reply::Values(answers), &[]))
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::tests::{request, worker};
    use super::*;

    const LABEL: &str = "note";

    fn read(service: &Snippets, project: Option<&Project>, blocks: &[String]) -> Vec<Arc<Values>> {
        service.metadata(project, LABEL, blocks, || Ok(Duration::MAX)).unwrap()
    }

    fn note(value: &str) -> String {
        format!("#metadata({value})<{LABEL}>")
    }

    fn held(values: &Values) -> Vec<serde_json::Value> {
        assert_eq!(values.error, None);
        values.values.iter().map(|value| serde_json::from_str(value).unwrap()).collect()
    }

    #[test]
    fn expired_budget() {
        let service = Snippets::with_worker(vec![]);
        let result = service.metadata(None, LABEL, &["x".into()], || Ok(Duration::ZERO));
        assert_eq!(result.unwrap_err(), Error::Timeout);
    }

    #[test]
    fn values_keep_their_order_and_errors_stay_in_their_block() {
        let blocks = [
            "#missing()".into(),
            format!("{} {}", note(r#"(a: 1, b: [*bold* text], c: "x")"#), note("2.5")),
            "ordinary text #metadata(1)<other>".into(),
            "#box[wrong]<note>".into(),
            note("(none, true)"),
        ];
        let found = read(&worker(), None, &blocks);
        assert!(found[0].error.as_ref().unwrap().contains("missing"));
        let values = held(&found[1]);
        assert_eq!(values.len(), 2);
        assert_eq!(values[0]["a"], 1);
        assert_eq!(values[0]["b"]["children"][0]["func"], "strong");
        assert_eq!(values[0]["c"], "x");
        assert_eq!(values[1], 2.5);
        assert_eq!(*found[2], Values::default());
        assert!(found[3].error.as_ref().unwrap().contains("<note>"));
        assert_eq!(held(&found[4]), [serde_json::json!([null, true])]);
    }

    #[test]
    fn spoken_words_lose_their_markup() {
        let said = r#"[*bold _both_* \ it's "a" & b --- `raw`]"#;
        let blocks = [
            format!("#import \"/kastalia.typ\": spoken\n#spoken({said})"),
            "#import \"/kastalia.typ\": anki-note\n#anki-note(model: \"M\", deck: \"D\", fields: (A: [x], B: none), speak: [душа])".into(),
        ];
        let service = worker();
        let found = service.metadata(None, "kastalia-speech", &blocks, || Ok(Duration::MAX)).unwrap();
        assert_eq!(held(&found[0]), ["bold both \n it's \"a\" & b — raw"]);
        assert_eq!(held(&found[1]), ["душа"]);
        let notes = service.metadata(None, "anki-note", &blocks[1..], || Ok(Duration::MAX)).unwrap();
        assert_eq!(held(&notes[0])[0]["fields"], serde_json::json!({"A": {"func": "text", "text": "x"}}));
    }

    #[test]
    fn project_changes_invalidate_values() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let load = || Project::load(&root.join("user"), root).unwrap();
        fs::write(root.join("lib.typ"), "#import \"cards.typ\": *").unwrap();
        fs::write(root.join("cards.typ"), format!("#let word(body) = [{}#body]", note("(front: body)"))).unwrap();
        let service = worker();
        let blocks = ["#word[a]".to_owned()];
        let first = load();
        let before = read(&service, Some(&first), &blocks);
        assert_eq!(held(&before[0])[0]["front"]["text"], "a");
        let drawn = request(&blocks[0]);
        assert!(service.get(drawn.with_project(&first)).is_ok());
        fs::write(root.join("cards.typ"), format!("#let word(body) = [{}#body]", note("1"))).unwrap();
        let second = load();
        assert!(service.cached(drawn.with_project(&second)).is_none());
        assert_eq!(held(&read(&service, Some(&second), &blocks)[0]), [1]);
        assert_eq!(read(&service, Some(&first), &blocks), before);
    }

    #[test]
    fn citation_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let bibliography = root.join(BIBLIOGRAPHY);
        let load = || Project::load(&root.join("user"), root).unwrap();
        fs::write(&bibliography, "broken: [").unwrap();
        let service = worker();
        let plain = note("0");
        assert_eq!(held(&read(&service, Some(&load()), std::slice::from_ref(&plain))[0]), [0]);

        fs::write(&bibliography, "a: {type: Book, title: First}\nb: {type: Book, title: Second}\n").unwrap();
        let count = note("yaml(\"bibliography.yml\").len()");
        let found = read(&service, Some(&load()), &[format!("@a {count}"), plain, format!("@b {count}")]);
        for (values, expected) in found.iter().zip([1, 0, 1]) {
            assert_eq!(held(values), [expected]);
        }
    }

    #[test]
    fn selected_snapshot_cache() {
        let service = worker();
        let first = Project::default().for_snippet(Some("a: {type: Book, title: First}"));
        let second = Project::default().for_snippet(Some("a: {type: Book, title: Second}"));
        let blocks = [format!("@a\n{}", note("yaml(\"bibliography.yml\").a.title"))];
        for (project, title) in [(&first, "First"), (&second, "Second")] {
            assert_eq!(held(&read(&service, Some(project), &blocks)[0]), [title]);
        }
    }

    #[test]
    fn repeated_cached_values_share_the_response_budget() {
        let service = worker();
        let source = note("\"x\" * 65536");
        let inputs = vec![source.clone(); 70];
        let first = read(&service, None, std::slice::from_ref(&source));
        assert_eq!(first[0].error, None);
        let repeated = read(&service, None, &inputs);
        assert!(Arc::ptr_eq(&first[0], &repeated[0]));
        assert_eq!(repeated.last().unwrap().error.as_deref(), Some(OVERFLOW));
        assert!(repeated.iter().map(|found| found.values.len() * 65536).sum::<usize>() <= OUTPUT_BYTES);
        assert_eq!(read(&service, None, &[source]), first);
    }

    #[test]
    fn oversized_worker_source_drops_partial_values_and_keeps_later_sources() {
        let source = format!("#for i in range(70) [{}]", note("\"x\" * 65536"));
        let found = read(&worker(), None, &[source, note("1")]);
        assert_eq!(found[0].error.as_deref(), Some(OVERFLOW));
        assert!(found[0].values.is_empty());
        assert_eq!(held(&found[1]), [1]);
    }

    #[test]
    fn cache_limits() {
        let mut cache = Cache::default();
        let large = Arc::new(Values {
            values: vec!["x".repeat(65536)],
            error: None,
        });
        let key = |i: usize| Sha256::digest(i.to_le_bytes()).into();
        let count = CACHE_BYTES / large.estimated_bytes();
        assert!(count < CACHE_LIMIT);
        for i in 0..count {
            cache.insert(key(i), large.clone());
        }
        cache.insert(key(0), large.clone());
        assert_eq!(cache.bytes, count * large.estimated_bytes());
        cache.insert(key(count), large.clone());
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.bytes, large.estimated_bytes());

        let empty = Arc::new(Values::default());
        for i in 1..=CACHE_LIMIT {
            cache.insert(key(count + i), empty.clone());
        }
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.bytes, empty.estimated_bytes());
    }

    #[test]
    fn batches_preserve_positions_across_cache_hits_and_the_worker_limit() {
        let service = worker();
        let sources: Vec<_> = (0..=BATCH).map(|i| note(&i.to_string())).collect();
        let found = read(&service, None, &sources);
        assert_eq!(found.len(), sources.len());
        for (i, values) in found.iter().enumerate() {
            assert_eq!(held(values), [i]);
        }
        let mixed = read(&service, None, &[sources[2].clone(), "new".into(), sources[0].clone()]);
        assert!(Arc::ptr_eq(&mixed[0], &found[2]));
        assert_eq!(*mixed[1], Values::default());
        assert!(Arc::ptr_eq(&mixed[2], &found[0]));
    }
}

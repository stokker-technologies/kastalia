/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Read Anki notes from separately compiled blocks in one sandboxed worker.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

// Third Party Imports
use kastalia_typst::{ANKI, BIBLIOGRAPHY, HELPERS, Project};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use typst::foundations::{Content, Label, Selector, Value};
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
const OVERFLOW: &str = "Anki notes exceed the 4 MiB evaluation limit. Send smaller blocks or selections.";
const MAX_TEXT_BYTES: usize = 64 * 1024;
const MAX_FIELDS: usize = 200;
const MAX_TAGS: usize = 100;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// An Anki note. Fields contain HTML and speech is plain text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub model: String,
    pub deck: String,
    pub fields: BTreeMap<String, String>,
    pub speak: Option<String>,
    pub tags: Vec<String>,
}

/// Notes in document order, or the block's compilation or metadata error.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockCards {
    pub notes: Vec<Note>,
    pub error: Option<String>,
}

#[derive(Default)]
pub(super) struct Cache {
    entries: HashMap<[u8; 32], Arc<BlockCards>>,
    bytes: usize,
}

/* === Enums === */

#[derive(Serialize, Deserialize)]
enum Reply {
    Cards(Vec<BlockCards>),
}

/* === Traits === */

/* === Implementations === */

impl Note {
    fn estimated_bytes(&self) -> usize {
        let mut bytes = size_of::<Self>() + self.model.capacity() + self.deck.capacity() + self.speak.as_ref().map_or(0, String::capacity);
        bytes += self.tags.capacity() * size_of::<String>() + self.tags.iter().map(String::capacity).sum::<usize>();
        for (key, value) in &self.fields {
            bytes += size_of::<(String, String)>() + key.capacity() + value.capacity();
        }
        bytes
    }
}

impl BlockCards {
    fn estimated_bytes(&self) -> usize {
        size_of::<Self>()
            + self.error.as_ref().map_or(0, String::capacity)
            + self.notes.iter().map(Note::estimated_bytes).sum::<usize>()
            + (self.notes.capacity() - self.notes.len()) * size_of::<Note>()
    }

    // Charge repeated cache hits before the GUI expands them into separate protobuf notes.
    fn bounded(self: Arc<Self>, remaining: &mut usize) -> Arc<Self> {
        if self.notes.is_empty() && self.error.is_none() {
            return self;
        }
        if let Some(left) = remaining.checked_sub(self.estimated_bytes()) {
            *remaining = left;
            self
        } else {
            static FAILED: LazyLock<Arc<BlockCards>> = LazyLock::new(|| {
                Arc::new(BlockCards {
                    notes: Vec::new(),
                    error: Some(OVERFLOW.into()),
                })
            });
            FAILED.clone()
        }
    }
}

impl Cache {
    fn insert(&mut self, key: [u8; 32], cards: Arc<BlockCards>) {
        if self.entries.contains_key(&key) {
            return;
        }
        let bytes = cards.estimated_bytes();
        if bytes > CACHE_BYTES {
            return;
        }
        if self.entries.len() >= CACHE_LIMIT || self.bytes + bytes > CACHE_BYTES {
            self.entries.clear();
            self.bytes = 0;
        }
        self.bytes += bytes;
        self.entries.insert(key, cards);
    }
}

impl Snippets {
    /// Evaluate Typst blocks off the UI thread. Results follow input order.
    /// Only a worker failure fails the call as a whole.
    pub fn evaluate(&self, project: Option<&Project>, blocks: &[String]) -> Result<Vec<Arc<BlockCards>>> {
        self.evaluate_with_budget(project, blocks, || Ok(Duration::MAX))
    }

    /// Check the caller's remaining time between stages. Each worker is bounded
    /// by both the usual sandbox limit and the time left for the whole request.
    pub fn evaluate_with_budget(
        &self, project: Option<&Project>, blocks: &[String], remaining: impl Fn() -> Result<Duration>,
    ) -> Result<Vec<Arc<BlockCards>>> {
        let mut available = OUTPUT_BYTES;
        let mut results = Vec::with_capacity(blocks.len());
        // Only blocks with the same citation selection can share a worker snapshot.
        let mut missing = BTreeMap::new();
        let has_sources = project.is_some_and(|p| p.files().contains_key(BIBLIOGRAPHY));
        for (index, source) in blocks.iter().enumerate() {
            remaining()?;
            let key = fingerprint(project, source);
            let cached = self.cards.lock().unwrap_or_else(|e| e.into_inner()).entries.get(&key).cloned();
            if cached.is_none() {
                let keys = if has_sources { cited_keys(source) } else { Vec::new() };
                missing.entry(keys).or_insert_with(Vec::new).push((index, key));
            }
            results.push(cached.map(|card| card.bounded(&mut available)));
        }
        for (keys, group) in missing {
            remaining()?;
            let selected = project.map(|p| selected_project(p, &keys)).transpose()?;
            for batch in group.chunks(BATCH) {
                let sources: Vec<_> = batch.iter().map(|&(index, _)| blocks[index].as_str()).collect();
                let cards = self.ask_cards(selected.as_deref(), &sources, &remaining)?;
                remaining()?;
                let mut cache = self.cards.lock().unwrap_or_else(|e| e.into_inner());
                for (&(index, key), card) in batch.iter().zip(cards) {
                    let card = Arc::new(card);
                    // An overflow depends on the other sources in this worker batch.
                    if card.error.as_deref() != Some(OVERFLOW) {
                        cache.insert(key, card.clone());
                    }
                    results[index] = Some(card.bounded(&mut available));
                }
            }
        }
        results.into_iter().collect::<Option<_>>().ok_or(Error::Stopped)
    }

    fn ask_cards(&self, project: Option<&Project>, sources: &[&str], remaining: impl Fn() -> Result<Duration>) -> Result<Vec<BlockCards>> {
        let mut input = vec![REQUEST];
        bincode::serialize_into(&mut input, &(project, sources)).map_err(|e| Error::Worker(e.to_string()))?;
        let timeout = TIME_LIMIT + Duration::from_millis(200) * (sources.len() as u32 - 1);
        let output = self.run(input, timeout.min(MAX_TIME).min(remaining()?))?;
        let (Reply::Cards(cards), payload) = read_frame(&output)?;
        if cards.len() != sources.len() || !payload.is_empty() {
            return Err(Error::Stopped);
        }
        Ok(cards)
    }
}

/* === Public Functions === */

/// Covers all worker inputs, including the built-in primitive and effective project files.
pub fn fingerprint(project: Option<&Project>, source: &str) -> [u8; 32] {
    static HELPERS_HASH: LazyLock<[u8; 32]> = LazyLock::new(|| Sha256::digest(HELPERS).into());
    let mut hash = Sha256::new();
    hash.update(b"kastalia-anki-note-v1");
    hash.update(*HELPERS_HASH);
    hash.update([u8::from(project.is_some())]);
    if let Some(project) = project {
        hash.update(project.fingerprint());
    }
    hash.update(source);
    hash.finalize().into()
}

/* === Private Functions === */

pub(super) fn answer(input: Vec<u8>) -> Option<Vec<u8>> {
    let (project, blocks): (Option<Project>, Vec<String>) = bincode::deserialize(&input[1..]).ok()?;
    drop(input);
    if blocks.len() > BATCH {
        return None;
    }
    let project = project.as_ref();
    let fonts = Fonts::for_project(project);
    let label = Label::construct("kastalia-anki-note".into()).ok()?;
    let selector = Selector::Label(label);
    let mut answers = Vec::with_capacity(blocks.len());
    let mut available = OUTPUT_BYTES;
    for source in blocks {
        let source =
            if project.is_some_and(|p| p.files().contains_key(ANKI)) { format!("#import \"/{ANKI}\": *\n{source}") } else { source };
        // Bound the worker reply too. Stop extracting metadata as soon as a
        // source overflows and release its partial result for the next source.
        let mut left = available;
        let notes = compile(&fonts, project, &source).result.and_then(|document| {
            document
                .introspector()
                .query(&selector)
                .iter()
                .map(|content| {
                    let note = read_note(content)?;
                    left = left.checked_sub(note.estimated_bytes()).ok_or_else(|| Error::Typst(OVERFLOW.into()))?;
                    Ok(note)
                })
                .collect()
        });
        answers.push(match notes {
            Ok(notes) => {
                available = left;
                BlockCards { notes, error: None }
            }
            Err(error) => {
                let mut message = error.to_string();
                message.truncate(message.floor_char_boundary(4096));
                BlockCards { notes: Vec::new(), error: Some(message) }
            }
        });
    }
    Some(write_frame(&Reply::Cards(answers), &[]))
}

// A block can attach the label directly, without ever calling the escaping helper.
fn valid_field(mut text: &str) -> bool {
    const ALLOWED: [&str; 10] = ["&amp;", "&lt;", "&gt;", "&quot;", "&#39;", "<b>", "</b>", "<i>", "</i>", "<br>"];
    while let Some(index) = text.find(['<', '>', '&']) {
        let Some(rest) = ALLOWED.iter().find_map(|token| text[index..].strip_prefix(token)) else {
            return false;
        };
        text = rest;
    }
    true
}

fn plain(text: &str) -> bool {
    // Allow ordinary ampersands, but no tags or character references.
    !text.contains(['<', '>'])
        && !text.split('&').skip(1).any(|part| {
            part.split_once(';').is_some_and(|(name, _)| {
                let name = name.strip_prefix('#').unwrap_or(name);
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric())
            })
        })
}

// Check Typst types before serialization. Some non-string values serialize as their repr.
fn read_note(content: &Content) -> Result<Note> {
    let invalid = || Error::Typst("Malformed <kastalia-anki-note> metadata".into());
    let metadata = content.to_packed::<MetadataElem>().ok_or_else(invalid)?;
    let Value::Dict(data) = &metadata.value else { return Err(invalid()) };
    let get = |key| data.get(key).map_err(|_| invalid());
    if !matches!(get("kind")?, Value::Str(s) if s.as_str() == "anki-note") || !matches!(get("version")?, Value::Int(1)) {
        return Err(Error::Typst("Unknown <kastalia-anki-note> kind or version".into()));
    }
    let string = |value: &Value, valid: fn(&str) -> bool| match value {
        Value::Str(s) if s.as_str().len() <= MAX_TEXT_BYTES && valid(s.as_str()) => Ok(s.to_string()),
        _ => Err(invalid()),
    };
    let model = string(get("model")?, plain)?;
    let deck = string(get("deck")?, plain)?;
    let Value::Dict(fields) = get("fields")? else { return Err(invalid()) };
    let Value::Array(tags) = get("tags")? else { return Err(invalid()) };
    if model.trim().is_empty() || deck.trim().is_empty() || fields.is_empty() || fields.len() > MAX_FIELDS || tags.len() > MAX_TAGS {
        return Err(invalid());
    }
    let mut encoded = BTreeMap::new();
    for (key, value) in fields.iter() {
        if key.as_str().len() > MAX_TEXT_BYTES || !plain(key.as_str()) {
            return Err(invalid());
        }
        encoded.insert(key.to_string(), string(value, valid_field)?);
    }
    let speak = match get("speak")? {
        Value::None => None,
        value => Some(string(value, plain)?),
    };
    let tags = tags.iter().map(|tag| string(tag, plain)).collect::<Result<_>>()?;
    Ok(Note {
        model,
        deck,
        fields: encoded,
        speak,
        tags,
    })
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use std::fs;

    use kastalia_typst::ANKI_STARTER;

    use super::super::tests::{request, worker};
    use super::*;

    fn call(args: &str) -> String {
        format!("#import \"/kastalia.typ\": anki-note\n#anki-note({args})")
    }

    #[test]
    fn expired_budget() {
        let service = Snippets::with_worker(vec![]);
        let result = service.evaluate_with_budget(None, &["#basic[A][B]".into()], || Ok(Duration::ZERO));
        assert_eq!(result.unwrap_err(), Error::Timeout);
    }

    #[test]
    fn html_fields_and_plain_speech() {
        let source = call(
            r#"model: "Basic", deck: "Default", tags: ("one", "two"),
            fields: (Skip: none, Front: [*bold _both_* "it's" \ a & \<b\>], Back: "<b>&", Count: 3, Fraction: 2.5),
            speak: [*bold _both_* \ a & b]"#,
        );
        let blocks = worker().evaluate(None, &[source]).unwrap();
        assert_eq!(blocks[0].error, None);
        let note = &blocks[0].notes[0];
        assert_eq!(note.fields.len(), 4);
        assert_eq!(note.fields["Front"], r#"<b>bold <i>both</i></b> "it's" <br> a &amp; &lt;b&gt;"#);
        assert_eq!(note.fields["Back"], "&lt;b&gt;&amp;");
        assert_eq!(note.fields["Count"], "3");
        assert_eq!(note.fields["Fraction"], "2.5");
        assert_eq!(note.speak.as_deref(), Some("bold both \n a & b"));
        assert_eq!(note.tags, ["one", "two"]);
    }

    #[test]
    fn punctuation() {
        let content = r#"[Wait... Paris -- France --- Use \# for tags a~b "it's" 'yes' \ \&]"#;
        let source = call(&format!(r#"model: "M", deck: "D", fields: (Text: {content}), speak: {content}"#));
        let cards = worker().evaluate(None, &[source]).unwrap();
        assert_eq!(cards[0].error, None);
        let note = &cards[0].notes[0];
        let expected = "Wait… Paris – France — Use # for tags a\u{a0}b \"it's\" 'yes' ";
        assert_eq!(note.fields["Text"], format!("{expected}<br> &amp;"));
        assert_eq!(note.speak.as_deref(), Some(format!("{expected}\n &").as_str()));
    }

    #[test]
    fn labelled_markup() {
        let metadata = r#"#metadata((kind: "anki-note", version: 1, model: "M", deck: "D", fields: (A: "X"), speak: "S", tags: ("T",)))<kastalia-anki-note>"#;
        let allowed = "<b>bold <i>both</i></b><br>&lt;&gt;&amp;&quot;&#39;";
        let valid = metadata.replace('X', allowed);
        let mut sources = vec![valid.clone(), format!("{valid} {}", metadata.replace('X', "<script>alert(1)</script>"))];
        for value in ["<br/>", "<b onclick='x'>", "</B>", "x > y", "a & b", "&nbsp;", "&#60;", "&lt"] {
            sources.push(metadata.replace('X', value));
        }
        for key in ['M', 'D', 'S', 'T'] {
            sources.push(metadata.replace(key, "<b>text</b>"));
            sources.push(metadata.replace(key, "&lt;"));
        }
        let cards = worker().evaluate(None, &sources).unwrap();
        assert_eq!(cards[0].notes[0].fields["A"], allowed);
        for (block, source) in cards.iter().zip(&sources).skip(1) {
            assert!(
                block.notes.is_empty() && block.error.as_ref().is_some_and(|e| e.contains("kastalia-anki-note")),
                "{source}: {block:?}"
            );
        }
    }

    #[test]
    fn metadata_limits() {
        let metadata = r#"#metadata((kind: "anki-note", version: 1, model: "M", deck: "D", fields: (A: "x" * 65536), speak: none, tags: ("t",) * 100))<kastalia-anki-note>"#;
        let many = metadata.replace(r#"(A: "x" * 65536)"#, r#"range(200).map(i => (str(i), "x")).to-dict()"#);
        let blocks = worker()
            .evaluate(
                None,
                &[
                    metadata.into(),
                    many.clone(),
                    metadata.replace("65536", "65537"),
                    many.replace("200", "201"),
                    metadata.replace("100", "101"),
                ],
            )
            .unwrap();
        assert_eq!(blocks[0].error, None);
        assert_eq!(blocks[1].error, None);
        for block in &blocks[2..] {
            assert!(block.error.as_ref().is_some_and(|e| e.contains("kastalia-anki-note")));
        }
    }

    #[test]
    fn invalid_arguments_and_pictures_are_block_errors() {
        let cases = [
            (r#"model: "", deck: "D", fields: (A: 1)"#, "model"),
            (r#"model: 1, deck: "D", fields: (A: 1)"#, "model"),
            (r#"model: "M", deck: " ", fields: (A: 1)"#, "deck"),
            (r#"model: "M", deck: "D", fields: ()"#, "dictionary"),
            (r#"model: "M", deck: "D", fields: (A: none)"#, "non-none"),
            (r#"model: "M", deck: "D", fields: (A: 1), tags: "x""#, "tags"),
            (r#"model: "M", deck: "D", fields: (A: 1), tags: ("x", 2)"#, "tags"),
            (r#"model: "M", deck: "D", fields: (A: [#rect()])"#, "rect"),
            (r#"model: "M", deck: "D", fields: (A: [#image(bytes("<svg/>"), format: "svg")])"#, "image"),
        ];
        let blocks = worker().evaluate(None, &cases.map(|(args, _)| call(args))).unwrap();
        for ((args, expected), block) in cases.iter().zip(blocks) {
            assert!(block.notes.is_empty());
            let error = block.error.as_ref().unwrap();
            assert!(error.contains(expected), "{args}: {error}");
            if *expected == "image" || *expected == "rect" {
                assert!(error.contains("Anki fields hold text, bold and italic"), "{error}");
            }
        }
    }

    #[test]
    fn starter_notes_are_ordered_and_errors_are_isolated() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(ANKI), ANKI_STARTER).unwrap();
        let project = Project::load(&tmp.path().join("user"), tmp.path()).unwrap();
        let blocks = worker()
            .evaluate(
                Some(&project),
                &[
                    "#missing()".into(),
                    r#"#basic[A][B] #basic-reversed(deck: "D")[C][D] #cloze(extra: [Paris])[{{c1::France}}]"#.into(),
                    "ordinary text".into(),
                    "#cloze[{{c1::word}}]".into(),
                ],
            )
            .unwrap();
        assert!(blocks[0].error.as_ref().unwrap().contains("missing"));
        assert_eq!(blocks[1].error, None);
        let notes = &blocks[1].notes;
        assert_eq!(notes.len(), 3);
        assert_eq!(notes[0].model, "Basic");
        assert_eq!(notes[0].deck, "Default");
        assert_eq!(notes[0].speak, None);
        assert!(notes[0].tags.is_empty());
        assert_eq!(notes[0].fields["Front"], "A");
        assert_eq!(notes[1].model, "Basic (and reversed card)");
        assert_eq!(notes[1].deck, "D");
        assert_eq!(notes[1].fields["Back"], "D");
        assert_eq!(notes[2].model, "Cloze");
        assert_eq!(notes[2].fields["Text"], "{{c1::France}}");
        assert_eq!(notes[2].fields["Back Extra"], "Paris");
        assert_eq!(*blocks[2], BlockCards::default());
        assert_eq!(blocks[3].notes[0].fields.len(), 1);
    }

    #[test]
    fn card_import_scope() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let load = || Project::load(&root.join("user"), root).unwrap();
        fs::write(root.join("lib.typ"), "#let basic = 42").unwrap();
        fs::write(root.join(ANKI), "#panic()").unwrap();
        let broken = load();
        let service = worker();
        let ordinary = request("#assert(basic == 42) OK");
        assert!(service.get(ordinary.with_project(&broken)).is_ok());
        let explicit = request("#import \"anki.typ\": basic\n#basic[A][B]");
        assert!(service.get(explicit.with_project(&broken)).is_err());
        let unrelated = request("#missing()");
        assert!(service.get(unrelated.with_project(&broken)).is_err());
        fs::write(root.join(ANKI), ANKI_STARTER).unwrap();
        let project = load();
        assert!(service.cached(ordinary.with_project(&project)).is_some());
        assert!(service.cached(unrelated.with_project(&project)).is_some());
        assert!(service.cached(explicit.with_project(&project)).is_none());
        assert!(service.get(explicit.with_project(&project)).is_ok());
        assert!(worker().get(ordinary.with_project(&project)).is_ok());
        let blocks = service.evaluate(Some(&project), &["#basic[A][B]".into(), "#let basic = 7\n#assert(basic == 7)".into()]).unwrap();
        assert_eq!(blocks[0].notes[0].model, "Basic");
        assert_eq!(*blocks[1], BlockCards::default());
    }

    #[test]
    fn citation_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::write(root.join(ANKI), ANKI_STARTER).unwrap();
        let bibliography = root.join(BIBLIOGRAPHY);
        let load = || Project::load(&root.join("user"), root).unwrap();
        fs::write(&bibliography, "broken: [").unwrap();
        let service = worker();
        let plain = "#basic[A][B]".to_owned();
        let cards = service.evaluate(Some(&load()), std::slice::from_ref(&plain)).unwrap();
        assert_eq!(cards[0].notes[0].fields["Front"], "A");

        fs::write(&bibliography, "a: {type: Book, title: First}\nb: {type: Book, title: Second}\n").unwrap();
        let blocks = service
            .evaluate(
                Some(&load()),
                &[
                    r#"@a #basic[#str(yaml("bibliography.yml").len())][A]"#.into(),
                    plain,
                    r#"@b #basic[#str(yaml("bibliography.yml").len())][B]"#.into(),
                ],
            )
            .unwrap();
        for (block, front) in blocks.iter().zip(["1", "A", "1"]) {
            assert_eq!(block.error, None);
            assert_eq!(block.notes[0].fields["Front"], front);
        }
    }

    #[test]
    fn selected_snapshot_cache() {
        let service = worker();
        let first = Project::default().for_snippet(Some("a: {type: Book, title: First}"));
        let second = Project::default().for_snippet(Some("a: {type: Book, title: Second}"));
        let blocks = [format!("@a\n{}", call(r#"model: "M", deck: "D", fields: (Title: yaml("bibliography.yml").a.title)"#))];
        for (project, title) in [(&first, "First"), (&second, "Second")] {
            let cards = service.evaluate(Some(project), &blocks).unwrap();
            assert_eq!(cards[0].error, None);
            assert_eq!(cards[0].notes[0].fields["Title"], title);
        }
    }

    #[test]
    fn repeated_cached_notes_share_the_response_budget() {
        let service = worker();
        let source = call(r#"model: "M", deck: "D", fields: (Front: "a", Back: "b", Extra: "x" * 65536)"#);
        let inputs = vec![source.clone(); 70];
        let first = service.evaluate(None, std::slice::from_ref(&source)).unwrap();
        assert_eq!(first[0].error, None);
        let repeated = service.evaluate(None, &inputs).unwrap();
        assert!(Arc::ptr_eq(&first[0], &repeated[0]));
        assert_eq!(repeated.last().unwrap().error.as_deref(), Some(OVERFLOW));
        assert!(repeated.iter().map(|c| c.notes.len() * MAX_TEXT_BYTES).sum::<usize>() <= OUTPUT_BYTES);
        assert_eq!(service.evaluate(None, &[source]).unwrap(), first);
    }

    #[test]
    fn oversized_worker_source_drops_partial_notes_and_keeps_later_sources() {
        let source = r#"#import "/kastalia.typ": anki-note
            #for i in range(70) { anki-note(model: "M", deck: "D", fields: (Front: "a", Back: "b", Extra: "x" * 65536)) }"#;
        let small = call(r#"model: "M", deck: "D", fields: (Front: "ok")"#);
        let results = worker().evaluate(None, &[source.into(), small]).unwrap();
        assert_eq!(results[0].error.as_deref(), Some(OVERFLOW));
        assert!(results[0].notes.is_empty());
        assert_eq!(results[1].notes[0].fields["Front"], "ok");
    }

    #[test]
    fn cache_limits() {
        let mut cache = Cache::default();
        let large = Arc::new(BlockCards {
            notes: vec![Note {
                model: "Basic".into(),
                deck: "D".into(),
                speak: None,
                tags: vec![],
                fields: BTreeMap::from([("Back".into(), "x".repeat(MAX_TEXT_BYTES))]),
            }],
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

        let empty = Arc::new(BlockCards::default());
        for i in 1..=CACHE_LIMIT {
            cache.insert(key(count + i), empty.clone());
        }
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.bytes, empty.estimated_bytes());
    }

    #[test]
    fn documented_kinds() {
        let tmp = tempfile::tempdir().unwrap();
        let graph = tmp.path();
        let load = || Project::load(&graph.join("user"), graph).unwrap();
        let docs = include_str!("../../../../docs/typst.md").split_once("## Anki Notes").unwrap().1;
        let mut examples = docs.split("```typst").skip(1).map(|part| part.split_once("```").unwrap().0.trim());
        let kinds = examples.next().unwrap();
        let blocks: Vec<_> = examples.next().unwrap().lines().map(str::to_owned).collect();
        fs::write(graph.join("lib.typ"), r#"#import "anki.typ": *"#).unwrap();
        fs::write(graph.join(ANKI), kinds).unwrap();
        let project = load();
        let mut service = worker();
        let snippet = request(&blocks[0]);
        let rendered = service.get(snippet.with_project(&project));
        let image = rendered.as_ref().as_ref().unwrap();
        assert!(image.width > image.height && image.height < 2.0 * snippet.size, "{} × {}", image.width, image.height);
        let cards = service.evaluate(Some(&project), &blocks).unwrap();
        assert_eq!(cards[0].error, None);
        assert_eq!(cards[1].error, None);
        let noun = &cards[0].notes[0];
        assert_eq!(noun.model, "Russian · Noun");
        assert_eq!(noun.speak.as_deref(), Some("душа"));
        assert_eq!(noun.fields["Gender"], "f");
        let verb = &cards[1].notes[0];
        assert_eq!(verb.fields.len(), 8);
        assert_eq!(verb.fields["они"], "читают");
        fs::write(graph.join(ANKI), kinds.replace("Russian · Noun", "Noun")).unwrap();
        let changed = load();
        assert_ne!(fingerprint(Some(&project), &blocks[0]), fingerprint(Some(&changed), &blocks[0]));
        assert!(service.cached(snippet.with_project(&changed)).is_none());
        assert_eq!(service.evaluate(Some(&changed), &blocks).unwrap()[0].notes[0].model, "Noun");
        service.worker.clear();
        assert_eq!(service.evaluate(Some(&project), &blocks).unwrap(), cards);
    }

    #[test]
    fn batches_preserve_positions_across_cache_hits_and_the_worker_limit() {
        let service = worker();
        let sources: Vec<_> = (0..=BATCH).map(|i| call(&format!(r#"model: "M", deck: "D", fields: (Index: {i})"#))).collect();
        let cards = service.evaluate(None, &sources).unwrap();
        assert_eq!(cards.len(), sources.len());
        for (i, block) in cards.iter().enumerate() {
            assert_eq!(block.error, None);
            assert_eq!(block.notes[0].fields["Index"], i.to_string());
        }
        let mixed = service.evaluate(None, &[sources[2].clone(), "new".into(), sources[0].clone()]).unwrap();
        assert!(Arc::ptr_eq(&mixed[0], &cards[2]));
        assert_eq!(*mixed[1], BlockCards::default());
        assert!(Arc::ptr_eq(&mixed[2], &cards[0]));
    }

    #[test]
    fn invalid_labelled_metadata_is_rejected() {
        let blocks = worker().evaluate(None, &[
            "#box[wrong]<kastalia-anki-note>".into(),
            "#metadata(1)<kastalia-anki-note>".into(),
            r#"#metadata((kind: "other", version: 1))<kastalia-anki-note>"#.into(),
            r#"#metadata((kind: "anki-note", version: 2))<kastalia-anki-note>"#.into(),
            r#"#metadata((kind: "anki-note", version: 1, model: "M", deck: "D", fields: (A: red), speak: none, tags: ()))<kastalia-anki-note>"#.into(),
            "#metadata(1)<other>".into(),
        ]).unwrap();
        for block in &blocks[..5] {
            assert!(block.error.as_ref().is_some_and(|e| e.contains("kastalia-anki-note")), "{block:?}");
        }
        assert_eq!(*blocks[5], BlockCards::default());
    }
}

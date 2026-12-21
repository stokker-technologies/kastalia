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
use std::collections::BTreeMap;
use std::sync::LazyLock;
use std::time::Duration;

// Third Party Imports
use kastalia_typst::{HELPERS, Project};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use typst::foundations::{Content, Label, Selector, Value};
use typst::introspection::{Introspector, MetadataElem};

// Local Imports
use super::{CACHE_LIMIT, Fonts, Snippets, TIME_LIMIT, compile, read_frame, write_frame};
use crate::{Error, Result};

/* === Constants === */

/// Zero prefixes project snippets. Standalone snippets start with JSON.
pub(super) const REQUEST: u8 = 1;
const BATCH: usize = 64;
const MAX_TIME: Duration = Duration::from_secs(15);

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

/* === Enums === */

#[derive(Serialize, Deserialize)]
enum Reply {
    Cards(Vec<BlockCards>),
}

/* === Traits === */

/* === Implementations === */

impl Snippets {
    /// Evaluate Typst blocks off the UI thread. Results follow input order.
    /// Only a worker failure fails the call as a whole.
    pub fn evaluate(&self, project: Option<&Project>, blocks: &[String]) -> Result<Vec<BlockCards>> {
        let mut results = vec![BlockCards::default(); blocks.len()];
        let mut missing = Vec::new();
        for (index, source) in blocks.iter().enumerate() {
            let key = fingerprint(project, source);
            let cache = self.cards.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cards) = cache.get(&key) {
                results[index] = cards.clone();
            } else {
                missing.push((index, key));
            }
        }
        for batch in missing.chunks(BATCH) {
            let sources: Vec<_> = batch.iter().map(|&(index, _)| blocks[index].as_str()).collect();
            let cards = self.ask_cards(project, &sources)?;
            let mut cache = self.cards.lock().unwrap_or_else(|e| e.into_inner());
            if cache.len() + cards.len() > CACHE_LIMIT {
                cache.clear();
            }
            for (&(index, key), card) in batch.iter().zip(cards) {
                cache.insert(key, card.clone());
                results[index] = card;
            }
        }
        Ok(results)
    }

    fn ask_cards(&self, project: Option<&Project>, sources: &[&str]) -> Result<Vec<BlockCards>> {
        let mut input = vec![REQUEST];
        bincode::serialize_into(&mut input, &(project, sources)).map_err(|e| Error::Worker(e.to_string()))?;
        let timeout = TIME_LIMIT + Duration::from_millis(200) * (sources.len() as u32 - 1);
        let output = self.run(input, timeout.min(MAX_TIME))?;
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
    for source in blocks {
        let notes =
            compile(&fonts, project, &source).and_then(|document| document.introspector().query(&selector).iter().map(read_note).collect());
        answers.push(match notes {
            Ok(notes) => BlockCards { notes, error: None },
            Err(error) => BlockCards {
                notes: Vec::new(),
                error: Some(error.to_string()),
            },
        });
    }
    Some(write_frame(&Reply::Cards(answers), &[]))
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
    let string = |value: &Value| match value {
        Value::Str(s) => Ok(s.to_string()),
        _ => Err(invalid()),
    };
    let model = string(get("model")?)?;
    let deck = string(get("deck")?)?;
    let Value::Dict(fields) = get("fields")? else { return Err(invalid()) };
    if model.trim().is_empty() || deck.trim().is_empty() || fields.is_empty() {
        return Err(invalid());
    }
    let fields = fields.iter().map(|(key, value)| Ok((key.to_string(), string(value)?))).collect::<Result<_>>()?;
    let speak = match get("speak")? {
        Value::None => None,
        value => Some(string(value)?),
    };
    let Value::Array(tags) = get("tags")? else { return Err(invalid()) };
    let tags = tags.iter().map(string).collect::<Result<_>>()?;
    Ok(Note { model, deck, fields, speak, tags })
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use std::fs;

    use kastalia_typst::{ANKI, ANKI_STARTER};

    use super::super::tests::{request, worker};
    use super::*;

    fn call(args: &str) -> String {
        format!("#import \"/kastalia.typ\": anki-note\n#anki-note({args})")
    }

    #[test]
    fn html_fields_and_plain_speech() {
        let source = call(
            r#"model: "Basic", deck: "Default", tags: ("one", "two"),
            fields: (Skip: none, Front: [*bold _both_* "it's" \ a & \<b\>], Back: "<b>&", Count: 3, Fraction: 2.5),
            speak: [*bold _both_* \ a & \<b\>]"#,
        );
        let blocks = worker().evaluate(None, &[source]).unwrap();
        assert_eq!(blocks[0].error, None);
        let note = &blocks[0].notes[0];
        assert_eq!(note.fields.len(), 4);
        assert_eq!(note.fields["Front"], r#"<b>bold <i>both</i></b> "it's" <br> a &amp; &lt;b&gt;"#);
        assert_eq!(note.fields["Back"], "&lt;b&gt;&amp;");
        assert_eq!(note.fields["Count"], "3");
        assert_eq!(note.fields["Fraction"], "2.5");
        assert_eq!(note.speak.as_deref(), Some("bold both \n a & <b>"));
        assert_eq!(note.tags, ["one", "two"]);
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
            let error = block.error.unwrap();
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
        assert_eq!(blocks[2], BlockCards::default());
        assert_eq!(blocks[3].notes[0].fields.len(), 1);
    }

    #[test]
    fn documented_kinds_shadow_the_library_and_refresh_both_caches() {
        let tmp = tempfile::tempdir().unwrap();
        let graph = tmp.path();
        let load = || Project::load(&graph.join("user"), graph).unwrap();
        let docs = include_str!("../../../../docs/typst.md").split_once("## Anki Notes").unwrap().1;
        let mut examples = docs.split("```typst").skip(1).map(|part| part.split_once("```").unwrap().0.trim());
        let kinds = examples.next().unwrap();
        let blocks: Vec<_> = examples.next().unwrap().lines().map(str::to_owned).collect();
        fs::write(graph.join("lib.typ"), "#let ru-noun = none").unwrap();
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
        assert_eq!(mixed, [cards[2].clone(), BlockCards::default(), cards[0].clone()]);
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
        assert_eq!(blocks[5], BlockCards::default());
    }
}

/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The notes that `anki.typ` leaves in blocks, with their fields as Anki's HTML.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;

// Third Party Imports
use serde::Deserialize;
use serde_json::Value;

// Local Imports
use crate::{BridgeHost, Outcome};
use kastalia_plugin::{QueryTypstRequest, TypstValues};

/* === Constants === */

const LABEL: &str = "anki-note";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// One note to send, or why its block has none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub block: String,

    /// Its position in the block.
    pub key: String,
    pub model: String,
    pub deck: String,

    /// HTML by field name.
    pub fields: BTreeMap<String, String>,
    pub tags: Vec<String>,
    pub error: Option<String>,
}

/// What `_note` in `anki.typ` writes down.
#[derive(Deserialize)]
struct Note {
    model: String,
    deck: String,
    fields: BTreeMap<String, Value>,
    tags: Vec<String>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/// The notes of `blocks` in order, and the graph's revision they are from.
pub async fn read(host: &impl BridgeHost, blocks: Vec<String>) -> Outcome<(u64, Vec<Card>)> {
    let request = QueryTypstRequest { blocks, label: LABEL.into() };
    let found = host.call(request).await.map_err(|_| "Cannot read the Anki cards.")?;
    Ok((found.revision, found.blocks.into_iter().flat_map(cards).collect()))
}

/* === Private Functions === */

/// A block with an unreadable card sends none of its cards.
fn cards(found: TypstValues) -> Vec<Card> {
    let TypstValues { block, values, error } = found;
    let read = || values.iter().enumerate().map(|(index, value)| card(&block, index, value)).collect();
    match error.map_or_else(read, Err) {
        Ok(cards) => cards,
        Err(error) => vec![Card {
            block,
            error: Some(error),
            ..Card::default()
        }],
    }
}

fn card(block: &str, index: usize, value: &str) -> Outcome<Card> {
    let invalid = |error| format!("A card needs the text model and deck, a dictionary of fields and a list of tags: {error}");
    let note: Note = serde_json::from_str(value).map_err(invalid)?;
    let mut fields = BTreeMap::new();
    for (name, value) in note.fields {
        let mut text = String::new();
        html(&value, &mut text)?;
        fields.insert(name, text);
    }
    Ok(Card {
        block: block.to_owned(),
        key: index.to_string(),
        model: note.model,
        deck: note.deck,
        fields,
        tags: note.tags,
        error: None,
    })
}

/// Writes a Typst value as Anki's HTML: text, bold, italic and line breaks.
fn html(value: &Value, out: &mut String) -> Outcome<()> {
    let element = match value {
        Value::Object(element) => element,
        Value::String(text) => {
            escape(text, out);
            return Ok(());
        }
        Value::Number(number) => {
            // Typst Writes 2.0 as 2.
            let text = number.as_i64().map_or_else(|| number.as_f64().unwrap_or_default().to_string(), |number| number.to_string());
            out.push_str(&text);
            return Ok(());
        }
        other => return Err(unsupported(&other.to_string())),
    };
    let name = element.get("func").and_then(Value::as_str).unwrap_or("dictionary");
    // Shorthands and Escapes Are Symbols. Raw Text Also Carries a String.
    if let Some(text) = element.get("text").and_then(Value::as_str) {
        escape(text, out);
        return Ok(());
    }
    let body = || element.get("body").ok_or_else(|| unsupported(name));
    match name {
        "space" => out.push(' '),
        "linebreak" => out.push_str("<br>"),
        "smartquote" => out.push(if element.get("double") == Some(&Value::Bool(false)) { '\'' } else { '"' }),
        "sequence" => {
            for child in element.get("children").and_then(Value::as_array).into_iter().flatten() {
                html(child, out)?;
            }
        }
        "strong" => {
            out.push_str("<b>");
            html(body()?, out)?;
            out.push_str("</b>");
        }
        "emph" => {
            out.push_str("<i>");
            html(body()?, out)?;
            out.push_str("</i>");
        }
        _ => return Err(unsupported(name)),
    }
    Ok(())
}

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

fn unsupported(name: &str) -> String {
    format!("Anki fields hold text, bold and italic. Unsupported: {name}")
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use kastalia_math::snippet::{Snippets, serve};
    use kastalia_typst::Project;
    use serde_json::json;

    use super::*;

    const LIBRARY: &str = include_str!("../anki.typ");

    #[test]
    fn child() {
        kastalia_worker::test_child(serve);
    }

    fn converted(value: &Value) -> Outcome<String> {
        let mut text = String::new();
        html(value, &mut text).map(|()| text)
    }

    /// The cards of each block, with `anki` as the graph's `anki.typ`.
    fn evaluate(anki: &str, blocks: &[&str]) -> Vec<Vec<Card>> {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("lib.typ"), "#import \"anki.typ\": *").unwrap();
        std::fs::write(tmp.path().join("anki.typ"), anki).unwrap();
        let project = Project::load(&tmp.path().join("user"), tmp.path()).unwrap();
        let worker = ["--exact", "notes::tests::child", "--nocapture"].map(Into::into);
        let service = Snippets::with_worker(std::iter::once(std::env::current_exe().unwrap()).chain(worker).collect());
        let blocks: Vec<String> = blocks.iter().map(|&block| block.into()).collect();
        let found = service.metadata(Some(&project), LABEL, &blocks, || Ok(Duration::MAX)).unwrap();
        let found = found.iter().map(|found| TypstValues {
            block: "b".into(),
            values: found.values.clone(),
            error: found.error.clone(),
        });
        found.map(cards).collect()
    }

    fn field<'a>(card: &'a Card, name: &str) -> &'a str {
        assert_eq!(card.error, None);
        &card.fields[name]
    }

    #[test]
    fn fields_become_html() {
        for (value, expected) in [
            (json!("a < b & c > d"), "a &lt; b &amp; c &gt; d"),
            (json!(42), "42"),
            (json!(2.0), "2"),
            (json!(2.5), "2.5"),
            (json!({"func": "sequence", "children": []}), ""),
            (json!({"func": "smartquote"}), "\""),
            (json!({"func": "smartquote", "double": false}), "'"),
        ] {
            assert_eq!(converted(&value).unwrap(), expected);
        }
        for (value, named) in [(json!(true), "true"), (json!([1]), "[1]"), (json!({"func": "image"}), "image"), (json!({}), "dictionary")] {
            assert!(converted(&value).unwrap_err().ends_with(named));
        }
    }

    #[test]
    fn the_library_writes_notes() {
        let blocks = [
            "#basic[*Bold _both_* \\ a < b][it's 2]",
            "#basic-reversed(deck: \"Study\")[one][two] and #cloze(extra: [hint])[The capital is {{c1::Paris}}.]",
            "#basic[#box[x]][y]",
            "no card",
        ];
        let found = evaluate(LIBRARY, &blocks);
        let [card] = &found[0][..] else { panic!("{:?}", found[0]) };
        assert_eq!((card.model.as_str(), card.deck.as_str(), card.key.as_str()), ("Basic", "Default", "0"));
        assert_eq!(field(card, "Front"), "<b>Bold <i>both</i></b> <br> a &lt; b");
        assert_eq!(field(card, "Back"), "it's 2");
        let [reversed, cloze] = &found[1][..] else { panic!("{:?}", found[1]) };
        assert_eq!((reversed.model.as_str(), reversed.deck.as_str()), ("Basic (and reversed card)", "Study"));
        assert_eq!((cloze.model.as_str(), cloze.key.as_str()), ("Cloze", "1"));
        assert_eq!(field(cloze, "Text"), "The capital is {{c1::Paris}}.");
        assert_eq!(field(cloze, "Back Extra"), "hint");
        assert!(found[2][0].error.as_ref().unwrap().contains("box"));
        assert!(found[3].is_empty());
    }

    #[test]
    fn the_guides_kinds_write_notes() {
        let guide = include_str!("../../../docs/anki.md");
        let mut examples = guide.split("```typst\n").skip(1).map(|rest| rest.split_once("```").unwrap().0);
        let kinds = format!("{LIBRARY}\n{}", examples.next().unwrap());
        let found = evaluate(&kinds, &[examples.next().unwrap()]);
        let [noun, verb] = &found[0][..] else { panic!("{:?}", found[0]) };
        assert_eq!((field(noun, "Noun"), field(noun, "Gender")), ("душа", "f"));
        assert_eq!((field(verb, "Verb"), field(verb, "мы")), ("читать", "читаем"));
    }
}

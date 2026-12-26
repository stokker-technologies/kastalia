/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Citations and references as styled text. Keep one CSL driver per document so a repeated
// citation keeps its number and the style decides how to sort the references.

/* === Re-Exports === */

pub use hayagriva::archive::ArchivedStyle as Style;

/* === Imports === */

// Standard Library Imports
use std::sync::LazyLock;

// Third Party Imports
use hayagriva::citationberg::{self, FontStyle, FontWeight, Locale, taxonomy::Locator};
use hayagriva::{
    BibliographyDriver, BibliographyRequest, CitationItem, CitationRequest, CitePurpose, ElemChild, Formatting, LocatorPayload,
    SpecificLocator, archive,
};

// Local Imports
use crate::Bibliography;

/* === Constants === */

/// The default for citations in the outline and in snippets.
pub const DEFAULT_STYLE: Style = Style::ChicagoAuthorDate;

static LOCALES: LazyLock<Vec<Locale>> = LazyLock::new(archive::locales);
static CHICAGO: LazyLock<citationberg::Style> = LazyLock::new(|| DEFAULT_STYLE.get());

/* === Structs === */

/// One occurrence in document order. The supplement is plain text, such as "p. 12".
#[derive(Clone, Copy, Debug, Default)]
pub struct Citation<'a> {
    pub key: &'a str,
    pub form: Form,
    pub supplement: Option<&'a str>,
}

/// A stretch of text with one style and optional link destination.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub italic: bool,
    pub bold: bool,
    pub link: Option<String>,
}

/// One line of the reference list, including the number when the style supplies one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub key: String,
    pub runs: Vec<Run>,
}

/// One slot per occurrence, including `None` for an unknown key, and the style's reference list.
#[derive(Clone, Debug, Default)]
pub struct Cited {
    pub texts: Vec<Option<Vec<Run>>>,
    pub references: Vec<Reference>,
}

/* === Enums === */

/// Typst's citation forms. A bare reference uses `Normal`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Form {
    #[default]
    Normal,
    Prose,
    Full,
    Author,
    Year,
}

/* === Implementations === */

impl Bibliography {
    /// A single citation outside a document.
    pub fn cite(&self, citation: Citation<'_>, style: Style) -> Option<Vec<Run>> {
        self.cited(&[citation], style).texts.pop().flatten()
    }

    /// The full reference for a source card.
    pub fn reference(&self, key: &str, style: Style) -> Option<Vec<Run>> {
        self.cite(Citation { key, form: Form::Full, supplement: None }, style)
    }

    /// Formats all known occurrences together, keeping their original positions.
    pub fn cited(&self, citations: &[Citation<'_>], style: Style) -> Cited {
        let mut result = Cited {
            texts: vec![None; citations.len()],
            references: Vec::new(),
        };
        let mut positions = Vec::new();
        let mut driver = BibliographyDriver::new();
        let other;
        let style = if style == DEFAULT_STYLE {
            &*CHICAGO
        } else {
            other = style.get();
            &other
        };
        let citationberg::Style::Independent(style) = style else { return result };
        for (index, cite) in citations.iter().enumerate() {
            let Some(entry) = self.get(cite.key) else { continue };
            let locator = cite.supplement.map(|text| SpecificLocator(Locator::Custom, LocatorPayload::Str(text)));
            let purpose = match cite.form {
                Form::Normal => None,
                Form::Full => Some(CitePurpose::Full),
                Form::Prose => Some(CitePurpose::Prose),
                Form::Year => Some(CitePurpose::Year),
                Form::Author => Some(CitePurpose::Author),
            };
            let item = CitationItem::new(&entry.inner, locator, None, false, purpose);
            positions.push(index);
            driver.citation(CitationRequest::new(vec![item], style, None, &LOCALES, Some(positions.len())));
        }
        if positions.is_empty() {
            return result;
        }
        let rendered = driver.finish(BibliographyRequest::new(style, None, &LOCALES));
        for (index, citation) in positions.into_iter().zip(rendered.citations) {
            let mut runs = Vec::new();
            append(&mut runs, citation.citation.0);
            result.texts[index] = Some(runs);
        }
        if let Some(list) = rendered.bibliography {
            for item in list.items {
                let mut runs = Vec::new();
                if let Some(first) = item.first_field {
                    append(&mut runs, [first]);
                    runs.push(Run { text: " ".into(), ..Run::default() });
                }
                append(&mut runs, item.content.0);
                result.references.push(Reference { key: item.key, runs });
            }
        }
        result
    }
}

/* === Private Functions === */

fn append(runs: &mut Vec<Run>, children: impl IntoIterator<Item = ElemChild>) {
    for child in children {
        let (text, format, link) = match child {
            ElemChild::Text(t) => (t.text, t.formatting, None),
            ElemChild::Link { text, url } => (text.text, text.formatting, Some(url)),
            ElemChild::Markup(text) => (text, Formatting::default(), None),
            ElemChild::Elem(elem) => {
                append(runs, elem.children.0);
                continue;
            }
            // Text Locators Never Produce Transparent Elements.
            ElemChild::Transparent { .. } => continue,
        };
        runs.push(Run {
            text,
            italic: format.font_style == FontStyle::Italic,
            bold: format.font_weight == FontWeight::Bold,
            link,
        });
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn sources() -> Bibliography {
        let yaml = "a: {type: book, title: Dawn, author: Adams, date: 1982, url: 'https://example.org'}\nb: {type: book, title: Dusk, author: Brown, date: 2001}";
        Bibliography::read(yaml)
    }

    fn text(runs: &[Run]) -> String {
        runs.iter().map(|run| run.text.as_str()).collect()
    }

    #[test]
    fn citation_forms() {
        let bib = sources();
        let cite = Citation { key: "a", ..Citation::default() };
        for (form, expected) in
            [(Form::Normal, "(Adams 1982)"), (Form::Prose, "Adams (1982)"), (Form::Year, "1982"), (Form::Author, "Adams")]
        {
            assert_eq!(text(&bib.cite(Citation { form, ..cite }, DEFAULT_STYLE).unwrap()), expected);
        }
        let full = bib.reference("a", DEFAULT_STYLE).unwrap();
        assert!(full.iter().any(|run| run.italic && run.text.contains("Dawn")));
        assert!(full.iter().any(|run| run.link.is_some()));
        assert!(text(&bib.cite(Citation { supplement: Some("p. 12"), ..cite }, DEFAULT_STYLE).unwrap()).contains("p. 12"));
        assert!(bib.reference("unknown", DEFAULT_STYLE).is_none());
    }

    #[test]
    fn numbers_in_order() {
        let citations = ["b", "missing", "a", "b"].map(|key| Citation { key, ..Citation::default() });
        let view = sources().cited(&citations, Style::by_name("ieee").unwrap());
        assert_eq!(
            view.texts.iter().map(|runs| runs.as_deref().map(text)).collect::<Vec<_>>(),
            [Some("[1]".into()), None, Some("[2]".into()), Some("[1]".into())]
        );
        assert_eq!(view.references.iter().map(|item| item.key.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        assert!(text(&view.references[0].runs).starts_with("[1]"));
    }
}

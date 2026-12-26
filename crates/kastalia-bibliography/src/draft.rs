/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The source form keeps unfinished text until the user asks for an entry.

/* === Imports === */

// Standard Library Imports
use std::collections::HashSet;
use std::str::FromStr;

// Third Party Imports
use hayagriva::types::{Date, Person, QualifiedUrl};

// Local Imports
use crate::{Entry, EntryType, valid_key};

/* === Structs === */

/// Manual source fields. Authors use Hayagriva's "Family, Given" form, one per row.
/// A blank optional field is omitted. Volume, issue and pages also accept Hayagriva's textual values.
#[derive(Clone, Debug)]
pub struct Draft {
    pub key: String,
    pub kind: EntryType,
    pub title: String,
    pub authors: Vec<String>,
    pub date: String,
    pub publisher: String,
    pub container_title: String,
    pub volume: String,
    pub issue: String,
    pub pages: String,
    pub doi: String,
    pub isbn: String,
    pub url: String,
    pub access_date: String,
}

/// A validation message beside the field or author row that needs attention.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct FieldError {
    pub field: Field,
    pub message: String,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Key,
    Title,
    Author(usize),
    Date,
    Publisher,
    ContainerTitle,
    Doi,
    Isbn,
    Url,
    AccessDate,
}

/* === Implementations === */

impl Default for Draft {
    fn default() -> Self {
        Self {
            key: String::new(),
            kind: EntryType::Book,
            title: String::new(),
            authors: Vec::new(),
            date: String::new(),
            publisher: String::new(),
            container_title: String::new(),
            volume: String::new(),
            issue: String::new(),
            pages: String::new(),
            doi: String::new(),
            isbn: String::new(),
            url: String::new(),
            access_date: String::new(),
        }
    }
}

impl Draft {
    /// Reports all invalid fields together. A journal is the parent of its articles.
    pub fn entry(&self) -> Result<Entry, Vec<FieldError>> {
        let mut errors = Vec::new();
        let mut entry = hayagriva::Entry::new(&self.key, self.kind);
        if !valid_key(&self.key) {
            errors.push(FieldError {
                field: Field::Key,
                message: "enter a key usable after @".into(),
            });
        }
        if self.title.trim().is_empty() {
            errors.push(FieldError {
                field: Field::Title,
                message: "enter a title".into(),
            });
        } else if let Some(title) = parse(&self.title, Field::Title, &mut errors) {
            entry.set_title(title);
        }
        let authors: Vec<Person> =
            self.authors.iter().enumerate().filter_map(|(i, name)| parse(name, Field::Author(i), &mut errors)).collect();
        if !authors.is_empty() {
            entry.set_authors(authors);
        }
        if let Some(date) = parse(&self.date, Field::Date, &mut errors) {
            entry.set_date(date);
        }
        if let Some(pages) = optional(&self.pages) {
            entry.set_page_range(pages);
        }
        let visit_date = parse(&self.access_date, Field::AccessDate, &mut errors);
        if let Some(mut url) = parse::<QualifiedUrl>(&self.url, Field::Url, &mut errors) {
            url.visit_date = visit_date;
            entry.set_url(url);
        } else if visit_date.is_some() && self.url.trim().is_empty() {
            errors.push(FieldError {
                field: Field::Url,
                message: "a visit date needs a URL".into(),
            });
        }

        let doi = self.doi.trim();
        if !doi.is_empty() {
            if doi.starts_with("10.")
                && doi.split_once('/').is_some_and(|(prefix, suffix)| prefix.len() > 3 && !suffix.is_empty())
                && !doi.contains(char::is_whitespace)
            {
                entry.set_doi(doi.to_owned());
            } else {
                errors.push(FieldError {
                    field: Field::Doi,
                    message: "enter a DOI such as 10.1000/xyz".into(),
                });
            }
        }

        let mut parent = None;
        if let Some(title) = parse(&self.container_title, Field::ContainerTitle, &mut errors) {
            let kind = match self.kind {
                EntryType::Article => EntryType::Periodical,
                EntryType::Chapter => EntryType::Book,
                EntryType::Entry => EntryType::Reference,
                EntryType::Anthos => EntryType::Anthology,
                EntryType::Web => EntryType::Web,
                _ => EntryType::Misc,
            };
            let mut container = hayagriva::Entry::new(&self.key, kind);
            container.set_title(title);
            parent = Some(container);
        }
        let publication = parent.as_mut().unwrap_or(&mut entry);
        if let Some(publisher) = parse(&self.publisher, Field::Publisher, &mut errors) {
            publication.set_publisher(publisher);
        }
        if let Some(volume) = optional(&self.volume) {
            publication.set_volume(volume);
        }
        if let Some(issue) = optional(&self.issue) {
            publication.set_issue(issue);
        }
        let isbn = self.isbn.trim();
        if !isbn.is_empty() {
            let digits = isbn.replace(['-', ' '], "");
            if matches!(digits.len(), 10 | 13)
                && digits.bytes().enumerate().all(|(i, c)| c.is_ascii_digit() || (i == 9 && digits.len() == 10 && c == b'X'))
            {
                publication.set_isbn(isbn.to_owned());
            } else {
                errors.push(FieldError {
                    field: Field::Isbn,
                    message: "enter an ISBN-10 or ISBN-13".into(),
                });
            }
        }
        if let Some(parent) = parent {
            entry.set_parents(vec![parent]);
        }
        if errors.is_empty() { Ok(entry.into()) } else { Err(errors) }
    }
}

/* === Public Functions === */

/// Suggests a key from the first author's family name and year, then tries a, b, …, aa, ab, ….
pub fn suggest_key<'a>(draft: &Draft, taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: HashSet<_> = taken.into_iter().collect();
    let author = draft.authors.iter().find(|name| !name.trim().is_empty()).and_then(|name| name.parse::<Person>().ok());
    let name = author.as_ref().map_or_else(|| draft.title.split_whitespace().next().unwrap_or_default(), |a| &a.name);
    let mut base: String = name.to_lowercase().chars().filter(|&c| typst_syntax::is_id_continue(c)).collect();
    if base.is_empty() {
        base.push_str("source");
    }
    if let Ok(date) = draft.date.parse::<Date>() {
        base.push_str(&date.year.to_string());
    }
    let mut key = base.clone();
    let mut n = 0;
    while taken.contains(key.as_str()) {
        n += 1;
        let mut value = n;
        key.truncate(base.len());
        while value > 0 {
            value -= 1;
            key.insert(base.len(), (b'a' + (value % 26) as u8) as char);
            value /= 26;
        }
    }
    key
}

/* === Private Functions === */

fn optional<T: FromStr<Err = std::convert::Infallible>>(text: &str) -> Option<T> {
    (!text.trim().is_empty()).then(|| text.trim().parse().unwrap())
}

fn parse<T: FromStr>(text: &str, field: Field, errors: &mut Vec<FieldError>) -> Option<T>
where
    T::Err: std::fmt::Display,
{
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    text.parse::<T>().map_err(|error| errors.push(FieldError { field, message: error.to_string() })).ok()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_available_keys() {
        let draft = Draft {
            authors: vec!["Cervantes, Miguel de".into()],
            date: "1605".into(),
            ..Draft::default()
        };
        assert_eq!(suggest_key(&draft, []), "cervantes1605");
        assert_eq!(suggest_key(&draft, ["cervantes1605"]), "cervantes1605a");
    }

    #[test]
    fn validates_and_nests() {
        let mut draft = Draft {
            key: "bad.".into(),
            title: "Luz".into(),
            kind: EntryType::Article,
            container_title: "Sol".into(),
            volume: "10".into(),
            issue: "3".into(),
            pages: "12-14".into(),
            url: "broken".into(),
            access_date: "2025-01-31".into(),
            ..Draft::default()
        };
        let errors = draft.entry().unwrap_err();
        assert_eq!(errors.iter().map(|e| e.field).collect::<Vec<_>>(), [Field::Key, Field::Url]);
        draft.url = "https://example.org".into();
        draft.key = "luz".into();
        let entry = draft.entry().unwrap();
        assert_eq!(*entry.parents()[0].entry_type(), EntryType::Periodical);
        assert!(entry.parents()[0].volume().is_some());
        assert_eq!(crate::import("yml", &crate::entry_yaml(&entry).unwrap()).unwrap().entries, [entry]);
    }
}

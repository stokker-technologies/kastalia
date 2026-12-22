/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Bounded in-memory reads and archive-relative references shared by all XML formats.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

use std::io::{Cursor, Read};
use std::sync::Arc;

use roxmltree::{Document, Node, ParsingOptions};
use zip::ZipArchive;

use crate::Error;
use crate::error::invalid;

/* === Constants === */

const MIB: u64 = 1024 * 1024;
const TOTAL: u64 = 512 * MIB;
pub(crate) const XML_LIMIT: u64 = 16 * MIB;
pub(crate) const RESOURCE_LIMIT: u64 = 32 * MIB;
pub(crate) const ENTRIES: usize = 16_384;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

// Cloning a cursor shares both the bytes and ZIP directory but gives each read its own position.
pub(crate) struct Archive(ZipArchive<Cursor<Arc<[u8]>>>);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Archive {
    pub fn open(bytes: Vec<u8>) -> Result<Self, Error> {
        if bytes.len() as u64 > TOTAL {
            return Err(Error::TooLarge);
        }
        let zip = ZipArchive::new(Cursor::new(Arc::<[u8]>::from(bytes))).map_err(invalid)?;
        if zip.len() > ENTRIES {
            return Err(Error::TooLarge);
        }
        let mut remaining = TOTAL;
        for index in 0..zip.len() {
            let file = zip.by_index_data(index).map_err(invalid)?;
            remaining = remaining.checked_sub(file.size()).ok_or(Error::TooLarge)?;
            if file.encrypted() {
                return Err(Error::Protected);
            }
        }
        Ok(Self(zip))
    }

    pub fn size(&self, name: &str) -> Option<u64> {
        let index = self.0.index_for_name(name)?;
        Some(self.0.by_index_data(index).ok()?.size())
    }

    pub fn read(&self, name: &str, cap: u64) -> Result<Vec<u8>, Error> {
        let mut zip = self.0.clone();
        let file = zip.by_name(name).map_err(invalid)?;
        let size = file.size();
        if size > cap {
            return Err(Error::TooLarge);
        }
        let mut bytes = Vec::new();
        file.take(size + 1).read_to_end(&mut bytes).map_err(invalid)?;
        if bytes.len() as u64 != size {
            return Err(invalid("incorrect entry size"));
        }
        Ok(bytes)
    }

    pub fn xml(&self, name: &str) -> Result<String, Error> {
        String::from_utf8(self.read(name, XML_LIMIT)?).map_err(invalid)
    }
}

/* === Public Functions === */

/* === Private Functions === */

pub(crate) fn parse(xml: &str) -> Result<Document<'_>, Error> {
    let options = ParsingOptions {
        // Accept the common HTML and NCX doctypes, but never entity declarations.
        allow_dtd: !xml.contains("<!ENTITY"),
        entity_resolver: None,
        nodes_limit: 500_000,
    };
    let doc = Document::parse_with_options(xml, options).map_err(|e| match e {
        roxmltree::Error::NodesLimitReached => Error::TooLarge,
        _ => invalid(e),
    })?;
    if doc.descendants().filter(Node::is_element).any(|n| n.ancestors().nth(257).is_some()) {
        return Err(Error::TooLarge);
    }
    Ok(doc)
}

pub(crate) fn epub_type<'a>(node: Node<'a, '_>) -> &'a str {
    node.attribute(("http://www.idpf.org/2007/ops", "type")).or_else(|| node.attribute("type")).unwrap_or_default()
}

/// Split before decoding so escaped '#' and '?' remain part of the member name.
pub(crate) fn target(base: &str, href: &str) -> Option<(String, String)> {
    let (path, fragment) = href.split_once('#').unwrap_or((href, ""));
    let path = path.split('?').next()?;
    let fragment = decode(fragment)?;
    if path.is_empty() {
        return Some((base.to_owned(), fragment));
    }
    let path = decode(path)?;
    if path.starts_with('/') || path.contains([':', '\\']) || path.chars().any(char::is_control) {
        return None;
    }
    let mut parts: Vec<_> = base.split('/').collect();
    parts.pop();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    let path = parts.join("/");
    (!path.is_empty() && path.len() <= 4096).then_some((path, fragment))
}

fn decode(raw: &str) -> Option<String> {
    let mut input = raw.bytes();
    let mut bytes = Vec::with_capacity(raw.len());
    while let Some(b) = input.next() {
        bytes.push(if b == b'%' {
            let high = char::from(input.next()?).to_digit(16)?;
            let low = char::from(input.next()?).to_digit(16)?;
            (high * 16 + low) as u8
        } else {
            b
        });
    }
    String::from_utf8(bytes).ok()
}

/* === Tests === */

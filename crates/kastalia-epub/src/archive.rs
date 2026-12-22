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
const DIRECTORY_LIMIT: u64 = 16 * MIB;
pub(crate) const XML_LIMIT: u64 = 16 * MIB;
pub(crate) const RESOURCE_LIMIT: u64 = 32 * MIB;
pub(crate) const ENTRIES: usize = 16_384;
const DEPTH: usize = 256;
const ATTRIBUTES: usize = 256;
const NAMESPACES: usize = 16_384;
const NAMESPACE_BINDINGS: usize = 500_000;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

// Cloning a cursor shares both the bytes and ZIP directory but gives each read its own position.
pub(crate) struct Archive(ZipArchive<Cursor<Arc<[u8]>>>);

/// Each open or search may process at most one archive's worth of uncompressed XML.
pub(crate) struct Budget(u64);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Archive {
    pub fn open(bytes: Vec<u8>) -> Result<Self, Error> {
        if bytes.len() as u64 > TOTAL {
            return Err(Error::TooLarge);
        }
        check_directory(&bytes)?;
        let zip = ZipArchive::new(Cursor::new(Arc::<[u8]>::from(bytes))).map_err(invalid)?;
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

    pub fn xml(&self, name: &str, budget: &mut Budget) -> Result<String, Error> {
        budget.charge(self, name)?;
        String::from_utf8(self.read(name, XML_LIMIT)?).map_err(invalid)
    }
}

impl Budget {
    pub fn new() -> Self {
        Self(TOTAL)
    }

    pub fn charge(&mut self, archive: &Archive, name: &str) -> Result<(), Error> {
        self.0 = self.0.checked_sub(archive.size(name).unwrap_or_default()).ok_or(Error::TooLarge)?;
        Ok(())
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn field<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N], Error> {
    bytes.get(offset..).and_then(|s| s.first_chunk()).copied().ok_or_else(|| invalid("truncated ZIP directory"))
}

/// Check the raw directory before ZipArchive allocates its name index and merges duplicate names.
fn check_directory(bytes: &[u8]) -> Result<(), Error> {
    // The final end record has a fixed 22-byte header and a 16-bit comment length.
    let tail = bytes.len().saturating_sub(22 + u16::MAX as usize);
    let end =
        tail + bytes[tail..].windows(22).rposition(|w| w.starts_with(b"PK\x05\x06")).ok_or_else(|| invalid("missing ZIP end record"))?;
    let footer = &bytes[end..];
    let comment = u16::from_le_bytes(field(footer, 20)?);
    if footer.len() != 22 + usize::from(comment) || footer[4..8] != [0; 4] || footer[8..10] != footer[10..12] {
        return Err(invalid("inconsistent ZIP end record"));
    }
    let count = u16::from_le_bytes(field(footer, 10)?);
    let size = u32::from_le_bytes(field(footer, 12)?);
    let offset = u32::from_le_bytes(field(footer, 16)?);
    let (count, size, offset, end) = if count == u16::MAX || size == u32::MAX || offset == u32::MAX {
        // ZIP64 stores the full values in a separate end record immediately before its locator.
        let locator = bytes[..end].last_chunk::<20>().ok_or_else(|| invalid("missing ZIP64 locator"))?;
        if &locator[..4] != b"PK\x06\x07" || locator[4..8] != [0; 4] || u32::from_le_bytes(field(locator, 16)?) != 1 {
            return Err(invalid("invalid ZIP64 locator"));
        }
        let start = usize::try_from(u64::from_le_bytes(field(locator, 8)?)).map_err(invalid)?;
        let record = bytes.get(start..end - 20).ok_or_else(|| invalid("missing ZIP64 end record"))?;
        if record.len() < 56
            || !record.starts_with(b"PK\x06\x06")
            || u64::from_le_bytes(field(record, 4)?) != (record.len() - 12) as u64
            || record[16..24] != [0; 8]
            || record[24..32] != record[32..40]
        {
            return Err(invalid("inconsistent ZIP64 end record"));
        }
        // The ZIP reader also copies the optional extensible data sector when opening the index.
        if (record.len() - 56) as u64 > DIRECTORY_LIMIT {
            return Err(Error::TooLarge);
        }
        let number = |at| field(record, at).map(u64::from_le_bytes);
        (number(32)?, number(40)?, number(48)?, start)
    } else {
        (u64::from(count), u64::from(size), u64::from(offset), end)
    };
    if count > ENTRIES as u64 || size > DIRECTORY_LIMIT {
        return Err(Error::TooLarge);
    }
    if offset.checked_add(size) != Some(end as u64) {
        return Err(invalid("inconsistent ZIP directory size"));
    }
    // Do not trust a short declared size or count. Walk fixed headers and skip variable fields without allocating.
    let mut directory = &bytes[offset as usize..end];
    for _ in 0..count {
        if !directory.starts_with(b"PK\x01\x02") {
            return Err(invalid("missing ZIP directory entry"));
        }
        let mut length = 46;
        for at in [28, 30, 32] {
            length += usize::from(u16::from_le_bytes(field(directory, at)?));
        }
        directory = directory.get(length..).ok_or_else(|| invalid("truncated ZIP directory entry"))?;
    }
    if !directory.is_empty() {
        return Err(invalid("incorrect ZIP entry count"));
    }
    Ok(())
}

pub(crate) fn parse(xml: &str) -> Result<Document<'_>, Error> {
    check_xml(xml)?;
    let options = ParsingOptions {
        // Accept the common HTML and NCX doctypes, but never entity declarations.
        allow_dtd: !xml.contains("<!ENTITY"),
        entity_resolver: None,
        nodes_limit: 500_000,
    };
    Document::parse_with_options(xml, options).map_err(|e| match e {
        roxmltree::Error::NodesLimitReached => Error::TooLarge,
        _ => invalid(e),
    })
}

/// Bound work before roxmltree copies inherited bindings onto elements with local declarations.
/// Count shadowed prefixes conservatively. The DOM parser still validates names and nesting.
fn check_xml(mut xml: &str) -> Result<(), Error> {
    let mut scopes = Vec::new();
    let (mut declarations, mut bindings) = (0, 0);
    while let Some((_, tag)) = xml.split_once('<') {
        if let Some(comment) = tag.strip_prefix("!--") {
            xml = after(comment, "-->")?;
        } else if let Some(data) = tag.strip_prefix("![CDATA[") {
            xml = after(data, "]]>")?;
        } else if let Some(pi) = tag.strip_prefix('?') {
            xml = after(pi, "?>")?;
        } else if tag.starts_with('/') {
            scopes.pop().ok_or_else(|| invalid("unexpected XML end tag"))?;
            xml = after(tag, ">")?;
        } else if tag.starts_with("!DOCTYPE") {
            // External identifiers may contain '>'. Scan internal declarations separately.
            xml = tag;
            loop {
                let at = xml.find(['\'', '"', '[', '>']).ok_or_else(|| invalid("unterminated doctype"))?;
                let (delimiter, rest) = xml[at..].split_at(1);
                if matches!(delimiter, "[" | ">") {
                    xml = rest;
                    break;
                }
                xml = after(rest, delimiter)?;
            }
        } else if tag.starts_with('!') {
            xml = after(tag, ">")?;
        } else {
            if scopes.len() >= DEPTH {
                return Err(invalid("XML depth limit"));
            }
            let (rest, local, empty) = start_tag(tag)?;
            let scope = scopes.last().copied().unwrap_or(0) + local;
            if local != 0 {
                declarations += local;
                bindings += scope;
                if declarations > NAMESPACES || bindings > NAMESPACE_BINDINGS {
                    return Err(invalid("XML namespace limit"));
                }
            }
            if !empty {
                scopes.push(scope);
            }
            xml = rest;
        }
    }
    Ok(())
}

fn after<'a>(text: &'a str, delimiter: &str) -> Result<&'a str, Error> {
    text.split_once(delimiter).map(|(_, rest)| rest).ok_or_else(|| invalid("unterminated XML markup"))
}

/// Each attribute has one quoted value. Skip it whole, including any '>' characters.
fn start_tag(mut tag: &str) -> Result<(&str, usize, bool), Error> {
    let (mut attributes, mut local) = (0, 0);
    loop {
        let at = tag.find(['\'', '"', '>']).ok_or_else(|| invalid("unterminated start tag"))?;
        let head = &tag[..at];
        let (delimiter, rest) = tag[at..].split_at(1);
        if delimiter == ">" {
            return Ok((rest, local, head.ends_with('/')));
        }
        attributes += 1;
        if attributes > ATTRIBUTES {
            return Err(invalid("XML attribute limit"));
        }
        let before = head.trim_ascii_end().strip_suffix('=').ok_or_else(|| invalid("missing attribute assignment"))?;
        let name = before.split_ascii_whitespace().next_back().ok_or_else(|| invalid("missing attribute name"))?;
        if name == "xmlns" || name.starts_with("xmlns:") || name.ends_with(":xmlns") {
            local += 1;
        }
        tag = after(rest, delimiter)?;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_limits() {
        let attrs: String = (0..=ATTRIBUTES).map(|i| format!(" a{i}='>'")).collect();
        let declarations = "<s xmlns='urn:s'/>".repeat(NAMESPACES + 1);
        let inherited: String = (0..128).map(|i| format!(" xmlns:p{i} = 'urn:{i}'")).collect();
        let children = r#"<s title=">" xmlns:q="urn:q"/>"#.repeat(4000);
        for xml in [
            format!("<p{attrs}/>"),
            format!("<p>{declarations}</p>"),
            format!("<p{inherited}>{children}</p>"),
            format!("{}{}", "<p>".repeat(DEPTH + 1), "</p>".repeat(DEPTH + 1)),
        ] {
            assert!(matches!(parse(&xml), Err(Error::Invalid(_))));
        }
        // Closed siblings and apparent tags inside text markup contribute no inherited bindings.
        let xml = format!("<p><!--{declarations}--><![CDATA[{declarations}]]><?test {declarations}?><s{inherited}/>{children}</p>");
        assert!(parse(&xml).is_ok());
    }
}

/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Catalog trees and destinations. Keep navigation in the same space as the rendered page.

/* === Imports === */

use std::collections::{BTreeMap, HashMap, HashSet};

use hayro_interpret::util::TransformExt;
use hayro_syntax::Pdf;
use hayro_syntax::object::{Array, Dict, Name, Object, ObjectIdentifier, Stream, String as PdfString};

/* === Types === */

/// Document metadata and navigation.
#[derive(Clone, Debug)]
pub struct Info {
    /// Displayed page sizes after cropping and rotation.
    pub pages: Vec<PageSize>,
    /// Printed labels, one per page, absent when no range applies.
    pub labels: Vec<Option<String>>,
    /// Top-level bookmarks.
    pub outline: Vec<OutlineItem>,
    /// Title from the document information dictionary or XMP.
    pub title: Option<String>,
}

/// Displayed page dimensions in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSize {
    /// Horizontal extent.
    pub width: f32,
    /// Vertical extent.
    pub height: f32,
}

/// A bookmark, including headings without a local destination.
#[derive(Clone, Debug)]
pub struct OutlineItem {
    /// Display text.
    pub title: String,
    /// Zero-based target page.
    pub page: Option<usize>,
    /// Destination in points from the displayed page top, when specified.
    pub top: Option<f32>,
    /// Nested bookmarks in outline order.
    pub children: Vec<OutlineItem>,
}

/* === Metadata === */

pub(super) fn read(pdf: &Pdf) -> Option<Info> {
    let root = pdf.xref().get::<Dict>(pdf.xref().root_id())?;
    if pdf.pages().is_empty() {
        return None;
    }
    let pages = pdf
        .pages()
        .iter()
        .map(|page| {
            let (width, height) = page.render_dimensions();
            PageSize { width, height }
        })
        .collect::<Vec<_>>();
    let labels = labels(root.get("PageLabels"), pages.len());
    let title = pdf.metadata().title.as_deref().map(decode).filter(|s| !s.trim().is_empty()).or_else(|| xmp(&root));
    let outline = root
        .get::<Dict>("Outlines")
        .map(|tree| {
            let mut navigation = Navigation::new(pdf, &root);
            navigation.items(&tree, 0)
        })
        .unwrap_or_default();
    Some(Info { pages, labels, outline, title })
}

fn xmp(root: &Dict<'_>) -> Option<String> {
    let metadata = root.get::<Stream>("Metadata")?.decoded().ok()?;
    let xml = roxmltree::Document::parse(std::str::from_utf8(&metadata).ok()?).ok()?;
    let title = xml.descendants().find(|n| n.has_tag_name(("http://purl.org/dc/elements/1.1/", "title")))?;
    title.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).map(str::trim).find(|s| !s.is_empty()).map(str::to_owned)
}

fn decode(bytes: &[u8]) -> String {
    if let Some(data) = bytes.strip_prefix(&[0xfe, 0xff]) {
        let units = data.as_chunks::<2>().0.iter().copied().map(u16::from_be_bytes);
        return char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
    }
    if let Some(data) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8_lossy(data).into_owned();
    }
    // PDFDocEncoding differs from Latin-1 in these ranges.
    bytes
        .iter()
        .map(|&b| match b {
            0x18..=0x1f => "˘ˇˆ˙˝˛˚˜".chars().nth((b - 24) as usize).unwrap(),
            0x80..=0x9e => "•†‡…—–ƒ⁄‹›−‰„“”‘’‚™ﬁﬂŁŒŠŸŽıłœšž".chars().nth((b - 128) as usize).unwrap(),
            0xa0 => '€',
            0x7f | 0x9f | 0xad => char::REPLACEMENT_CHARACTER,
            _ => b as char,
        })
        .collect()
}

/* === Number and Name Trees === */

const MAX_DEPTH: usize = 64;

fn walk<'a>(root: Option<Dict<'a>>, key: &str, mut pair: impl FnMut(Object<'a>, Object<'a>)) {
    let Some(root) = root else { return };
    let mut pending = vec![(root, 0)];
    let mut seen = HashSet::new();
    while let Some((node, depth)) = pending.pop() {
        if depth >= MAX_DEPTH || !seen.insert(node.data().as_ptr()) {
            continue;
        }
        if let Some(values) = node.get::<Array>(key) {
            let mut iter = values.iter::<Object>();
            while let (Some(k), Some(v)) = (iter.next(), iter.next()) {
                pair(k, v);
            }
        }
        if let Some(kids) = node.get::<Array>("Kids") {
            pending.extend(kids.filter_iter::<Dict>().map(|kid| (kid, depth + 1)));
        }
    }
}

fn labels(root: Option<Dict<'_>>, count: usize) -> Vec<Option<String>> {
    let mut ranges = BTreeMap::new();
    walk(root, "Nums", |key, value| {
        if let (Some(start), Some(dict)) = (key.into_i32(), value.into_dict()) {
            let prefix = dict.get::<PdfString>("P").map(|s| decode(s.as_bytes())).unwrap_or_default();
            let first = dict.get::<i32>("St").unwrap_or(1).max(1) as usize;
            ranges.insert(start as usize, (prefix, first, dict.get::<Name>("S")));
        }
    });
    (0..count)
        .map(|index| {
            let (&start, (prefix, first, style)) = ranges.range(..=index).next_back()?;
            let n = first + (index - start);
            let suffix = match style.as_ref().map(Name::as_str) {
                Some("D") => n.to_string(),
                Some("R") => roman(n),
                Some("r") => roman(n).to_ascii_lowercase(),
                Some("A") => letters(n, b'A'),
                Some("a") => letters(n, b'a'),
                _ => String::new(),
            };
            Some(format!("{prefix}{suffix}"))
        })
        .collect()
}

fn letters(n: usize, base: u8) -> String {
    // PDF repeats letters (Z, AA, BB). Bound expansion of corrupt start values.
    if n > 26 * 256 {
        return n.to_string();
    }
    char::from(base + ((n - 1) % 26) as u8).to_string().repeat(n.div_ceil(26))
}

fn roman(mut n: usize) -> String {
    if n > 256_000 {
        return n.to_string();
    }
    let mut result = String::new();
    for (value, symbol) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while n >= value {
            n -= value;
            result.push_str(symbol);
        }
    }
    result
}

/* === Bookmarks === */

struct Navigation<'a> {
    pdf: &'a Pdf,
    pages: HashMap<ObjectIdentifier, usize>,
    legacy: Option<Dict<'a>>,
    names: HashMap<Vec<u8>, Object<'a>>,
    visited: HashSet<*const u8>,
}

impl<'a> Navigation<'a> {
    fn new(pdf: &'a Pdf, root: &Dict<'a>) -> Self {
        let pages = pdf.pages().iter().enumerate().filter_map(|(i, p)| Some((p.raw().obj_id()?, i))).collect();
        let mut names = HashMap::new();
        let tree = root.get::<Dict>("Names").and_then(|d| d.get("Dests"));
        walk(tree, "Names", |key, value| {
            if let Some(name) = key.into_string() {
                names.insert(name.as_bytes().to_vec(), value);
            }
        });
        Self {
            pdf,
            pages,
            legacy: root.get("Dests"),
            names,
            visited: HashSet::new(),
        }
    }

    fn items(&mut self, parent: &Dict<'a>, depth: usize) -> Vec<OutlineItem> {
        let mut items = Vec::new();
        if depth >= MAX_DEPTH {
            return items;
        }
        let mut next = parent.get::<Dict>("First");
        while let Some(item) = next {
            if !self.visited.insert(item.data().as_ptr()) {
                break;
            }
            let title = item.get::<PdfString>("Title").map(|s| decode(s.as_bytes())).unwrap_or_default();
            let dest = item.get("Dest").or_else(|| {
                let action = item.get::<Dict>("A")?;
                if action.get::<Name>("S")?.as_str() != "GoTo" {
                    return None;
                }
                action.get("D")
            });
            let target = dest.and_then(|d| self.destination(d));
            let children = self.items(&item, depth + 1);
            items.push(OutlineItem {
                title,
                page: target.map(|t| t.0),
                top: target.and_then(|t| t.1),
                children,
            });
            next = item.get("Next");
        }
        items
    }

    fn destination(&self, mut dest: Object<'a>) -> Option<(usize, Option<f32>)> {
        for _ in 0..MAX_DEPTH {
            dest = match dest {
                Object::Dict(d) => d.get("D")?,
                Object::Name(n) => self.named(n.as_ref())?,
                Object::String(s) => self.named(s.as_bytes())?,
                Object::Array(array) => return self.explicit(array),
                _ => return None,
            };
        }
        None
    }

    fn named(&self, key: &[u8]) -> Option<Object<'a>> {
        self.names.get(key).cloned().or_else(|| self.legacy.as_ref()?.get(key))
    }

    fn explicit(&self, array: Array<'a>) -> Option<(usize, Option<f32>)> {
        let mut values = array.iter::<Object>();
        let page = match values.next()? {
            Object::Dict(d) => *self.pages.get(&d.obj_id()?)?,
            other => usize::try_from(other.into_i32()?).ok()?,
        };
        let transform = self.pdf.pages().get(page)?.initial_transform(true).to_kurbo();
        let [_, b, _, d, _, y] = transform.as_coeffs();
        let kind = values.next()?.into_name()?;
        let mut number = || values.next()?.into_f32().map(f64::from);
        let top = match kind.as_str() {
            "XYZ" => {
                let left = number();
                let top = number();
                if b != 0.0 { left.map(|x| b * x + y) } else { top.map(|t| d * t + y) }
            }
            "FitH" | "FitBH" if d != 0.0 => number().map(|t| d * t + y),
            "FitV" | "FitBV" if b != 0.0 => number().map(|x| b * x + y),
            "FitR" => {
                let rect = kurbo::Rect::new(number()?, number()?, number()?, number()?);
                Some(transform.transform_rect_bbox(rect).y0)
            }
            _ => None,
        };
        Some((page, top.map(|t| t as f32)))
    }
}

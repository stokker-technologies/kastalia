/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Package metadata, spine and hierarchical EPUB 2 and 3 navigation.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use roxmltree::Node;

use crate::archive::{Archive, Budget, ENTRIES, XML_LIMIT, epub_type, parse, target};
use crate::error::invalid;
use crate::{Chapter, ChapterInfo, Error, Info, NavItem};

/* === Constants === */

const ENCRYPTION: &str = "META-INF/encryption.xml";

/* === Macros === */

/* === Type Aliases === */

type Fragments = BTreeMap<usize, HashMap<String, Option<usize>>>;

/* === Structs === */

struct Link<'a, 'input> {
    name: Option<Node<'a, 'input>>,
    href: Option<&'a str>,
    nested: Option<Node<'a, 'input>>,
}

pub(crate) struct Package {
    pub info: Info,
    pub media: HashMap<String, String>,
    pub spine: HashMap<String, usize>,
    nav: Option<String>,
    ncx: Option<String>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Package {
    pub fn read(archive: &Archive, budget: &mut Budget) -> Result<Self, Error> {
        check_encryption(archive, budget)?;
        let container = archive.xml("META-INF/container.xml", budget)?;
        let container = parse(&container)?;
        let path = container
            .descendants()
            .find(|n| n.has_tag_name("rootfile"))
            .and_then(|n| n.attribute("full-path"))
            .and_then(|s| target("", s))
            .ok_or_else(|| invalid("missing package path"))?
            .0;
        let xml = archive.xml(&path, budget)?;
        let doc = parse(&xml)?;
        let root = doc.root_element();
        let metadata = child(root, "metadata");
        let field = |name: &str| metadata.and_then(|m| child(m, name)).map(label).filter(|s| !s.is_empty());
        if doc.descendants().any(|n| {
            (n.has_tag_name("meta")
                && n.attribute("property") == Some("rendition:layout")
                && n.text().map(str::trim) == Some("pre-paginated"))
                || (n.has_tag_name("itemref") && property(n, "rendition:layout-pre-paginated"))
        }) {
            return Err(Error::FixedLayout);
        }
        let manifest = child(root, "manifest").ok_or_else(|| invalid("missing manifest"))?;
        let spine = child(root, "spine").ok_or_else(|| invalid("missing spine"))?;
        let mut items = HashMap::new();
        let mut media = HashMap::new();
        let mut nav = None;
        let mut ncx = None;
        for (index, item) in manifest.children().filter(|n| n.has_tag_name("item")).enumerate() {
            if index >= ENTRIES {
                return Err(Error::TooLarge);
            }
            let (Some(id), Some(href)) = (item.attribute("id"), item.attribute("href")) else { continue };
            // Remote and unsafe resources have no local target. A spine reference to one fails below.
            let Some((href, _)) = target(&path, href) else { continue };
            let mime = item.attribute("media-type").unwrap_or("application/octet-stream");
            if property(item, "nav") {
                nav = Some(href.clone());
            }
            if mime == "application/x-dtbncx+xml" {
                ncx = Some(href.clone());
            }
            media.insert(href.clone(), mime.to_owned());
            items.insert(id, href);
        }
        let ncx = spine.attribute("toc").and_then(|id| items.get(id)).cloned().or(ncx);
        let mut chapters = Vec::new();
        let mut indices = HashMap::new();
        for item in spine.children().filter(|n| n.has_tag_name("itemref")) {
            let href = item.attribute("idref").and_then(|id| items.get(id)).ok_or_else(|| invalid("unresolved spine item"))?;
            if chapters.len() >= ENTRIES || archive.size(href).is_some_and(|size| size > XML_LIMIT) {
                return Err(Error::TooLarge);
            }
            indices.entry(href.clone()).or_insert(chapters.len());
            chapters.push(ChapterInfo { href: href.clone(), title: None });
        }
        if chapters.is_empty() {
            return Err(invalid("empty spine"));
        }
        let info = Info {
            title: field("title").unwrap_or_default(),
            language: field("language"),
            rtl: spine.attribute("page-progression-direction") == Some("rtl"),
            chapters,
            contents: Vec::new(),
        };
        Ok(Self { info, media, spine: indices, nav, ncx })
    }

    pub fn navigation(
        &self, archive: &Archive, budget: &mut Budget, load: impl Fn(usize) -> Result<Arc<Chapter>, Error>,
    ) -> Result<Vec<NavItem>, Error> {
        for path in self.nav.iter().chain(&self.ncx) {
            let xml = match archive.xml(path, budget) {
                Ok(xml) => xml,
                Err(Error::Invalid(_)) => continue,
                Err(e) => return Err(e),
            };
            let doc = match parse(&xml) {
                Ok(doc) => doc,
                Err(Error::Invalid(_)) => continue,
                Err(e) => return Err(e),
            };
            let root = doc
                .descendants()
                .find(|n| n.has_tag_name("nav") && epub_type(*n).split_whitespace().any(|t| t == "toc"))
                .and_then(|nav| child(nav, "ol"))
                .or_else(|| doc.descendants().find(|n| n.has_tag_name("navMap")));
            if let Some(root) = root {
                // Group by the first spine occurrence of each resolved path, even for interleaved links.
                // Retain only requested offsets, not whole chapters or their full anchor maps.
                let destination = |href: &str| {
                    let (path, fragment) = target(path, href)?;
                    Some((*self.spine.get(&path)?, fragment))
                };
                let mut fragments = Fragments::new();
                collect_fragments(root, &destination, &mut fragments);
                for (&index, offsets) in &mut fragments {
                    budget.charge(archive, &self.info.chapters[index].href)?;
                    let chapter = load(index)?;
                    for (fragment, offset) in offsets {
                        *offset = chapter.anchors.get(fragment).copied();
                    }
                }
                let items = entries(root, &|href| {
                    let (index, fragment) = destination(href)?;
                    let offset = if fragment.is_empty() { 0 } else { fragments[&index][&fragment]? };
                    Some((index, offset))
                });
                if !items.is_empty() {
                    return Ok(items);
                }
            }
        }
        Ok(Vec::new())
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn check_encryption(archive: &Archive, budget: &mut Budget) -> Result<(), Error> {
    if archive.size(ENCRYPTION).is_none() {
        return Ok(());
    }
    let xml = archive.xml(ENCRYPTION, budget)?;
    let doc = parse(&xml)?;
    for node in doc.descendants() {
        if node.has_tag_name("EncryptedData") && child(node, "EncryptionMethod").is_none() {
            return Err(Error::Protected);
        }
        if node.has_tag_name("EncryptionMethod")
            && !matches!(node.attribute("Algorithm"), Some("http://www.idpf.org/2008/embedding" | "http://ns.adobe.com/pdf/enc#RC"))
        {
            return Err(Error::Protected);
        }
    }
    Ok(())
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|n| n.has_tag_name(name))
}

fn property(node: Node<'_, '_>, property: &str) -> bool {
    node.attribute("properties").is_some_and(|s| s.split_whitespace().any(|p| p == property))
}

fn label(node: Node<'_, '_>) -> String {
    node.descendants().filter(Node::is_text).filter_map(|n| n.text()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn links<'a, 'input>(parent: Node<'a, 'input>) -> impl Iterator<Item = Link<'a, 'input>> {
    parent.children().filter_map(|node| {
        let (name, href, nested) = match node.tag_name().name() {
            "li" => {
                let link = child(node, "a");
                (link.or_else(|| child(node, "span")), link.and_then(|a| a.attribute("href")), child(node, "ol"))
            }
            "navPoint" => (child(node, "navLabel"), child(node, "content").and_then(|c| c.attribute("src")), Some(node)),
            _ => return None,
        };
        Some(Link { name, href, nested })
    })
}

fn collect_fragments(parent: Node<'_, '_>, destination: &impl Fn(&str) -> Option<(usize, String)>, fragments: &mut Fragments) {
    for link in links(parent) {
        if let Some((index, fragment)) = link.href.and_then(destination)
            && !fragment.is_empty()
        {
            fragments.entry(index).or_default().insert(fragment, None);
        }
        if let Some(nested) = link.nested {
            collect_fragments(nested, destination, fragments);
        }
    }
}

fn entries(parent: Node<'_, '_>, resolve: &impl Fn(&str) -> Option<(usize, usize)>) -> Vec<NavItem> {
    let mut items = Vec::new();
    for Link { name, href, nested } in links(parent) {
        let children = nested.map(|n| entries(n, resolve)).unwrap_or_default();
        // A grouping label without a link opens its first child.
        let destination = match href {
            Some(href) => resolve(href),
            None => children.first().map(|item| (item.chapter, item.offset)),
        };
        if let (Some(name), Some((chapter, offset))) = (name, destination) {
            items.push(NavItem {
                label: label(name),
                chapter,
                offset,
                children,
            });
        } else {
            items.extend(children);
        }
    }
    items
}

pub(crate) fn titles(items: &[NavItem], chapters: &mut [ChapterInfo]) {
    for item in items {
        chapters[item.chapter].title.get_or_insert_with(|| item.label.clone());
        titles(&item.children, chapters);
    }
}

/* === Tests === */

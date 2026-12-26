/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Files in block text. A file is an inline element of a block's text, written as one Typst-shaped
// call on one line:
//
//     The plan is in #file("blob:<sha-256>", name: "plan.pdf", size: 48213).
//
// The call says everything about the file, so it moves, splits, copies and pastes with the text and
// no row has to follow it. `type` gives a media type the name does not, `caption` a caption, and
// `drawing` the drawing lines that annotate an image in its own pixels. Sync and blob collection
// find the bytes by the `blob:` hash in the text. A block may hold text and any number of files; one
// whose whole text is a file is called a file block.
//
// Before files were inline, a file was a block written as a ```file fence, with its name, type and
// size in a file row the block held, and older files still were rows under a block of text. `text`
// reads both as the text they stand for, `inline` is the edit that rewrites them, and the graph
// service still attaches files as rows. A block that cannot take a file into its text, such as code,
// and a page keep theirs as rows, which `loose` lists.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::borrow::Cow;
use std::ops::Range;

// Third Party Imports

// Local Imports
use crate::edits::{EditBlock, InsertFiles, NewFile, Op, Patch, PlaceFiles, SetFile, SetText};
use crate::error::Error;
use crate::graph::{File, FileId, Graph, Kind, Node, NodeId, mime};
use crate::markup;
use crate::order;

/* === Constants === */

/// The name of the call that writes a file in text, and the fence language of a file block from
/// before files were inline.
pub const LANGUAGE: &str = "file";

/// The line of an old file block's fence that names its blob, before the `blob:` hash.
const SOURCE: &str = "source";

/// The line of an old file block's fence that holds its caption.
const CAPTION: &str = "caption";

/// What a file is called when nothing says its name.
const UNNAMED: &str = "File";

/* === Structs === */

/// A file as a block's text writes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineFile {
    /// The file. Its id follows from its hash, so it is the same wherever the text goes.
    pub file: File,

    /// The caption shown with it.
    pub caption: Option<String>,

    /// The drawing lines that annotate an image, starting with its `size W H` in pixels.
    pub drawing: Option<String>,
}

/* === Implementations === */

impl InlineFile {
    /// `file` without a caption or drawing.
    pub fn new(file: File) -> Self {
        Self {
            file: File {
                id: id_of(&file.hash),
                name: name_of(&file.name),
                ..file
            },
            caption: None,
            drawing: None,
        }
    }

    /// The call that writes the file in text.
    pub fn markup(&self) -> String {
        let File { hash, name, mime: kind, size, .. } = &self.file;
        let mut out = format!("#{LANGUAGE}(\"blob:{hash}\", name: {}, size: {size}", quoted(name));
        if !kind.is_empty() && kind != mime(name) {
            out.push_str(&format!(", type: {}", quoted(kind)));
        }
        for (key, value) in [("caption", &self.caption), ("drawing", &self.drawing)] {
            if let Some(value) = value {
                out.push_str(&format!(", {key}: {}", quoted(value)));
            }
        }
        out.push(')');
        out
    }

    /// The file the arguments of a `#file(…)` call write; `None` when they name no blob. Arguments
    /// this build does not know make it `None` too, so a newer build's file is never rewritten
    /// without them.
    pub(crate) fn read(args: &str) -> Option<Self> {
        let mut parts = arguments(args).into_iter();
        let source = markup::string_literal(parts.next()?)?;
        let hash = source.strip_prefix("blob:").filter(|hash| markup::is_hash(hash))?.to_owned();
        let mut file = File {
            id: id_of(&hash),
            hash,
            ..File::default()
        };
        let (mut kind, mut caption, mut drawing) = (None, None, None);
        for part in parts {
            let (key, value) = part.split_once(':')?;
            match key.trim() {
                "name" => file.name = markup::string_literal(value)?,
                "size" => file.size = value.trim().parse().ok()?,
                "type" => kind = Some(markup::string_literal(value)?),
                "caption" => caption = Some(markup::string_literal(value)?),
                "drawing" => drawing = Some(markup::string_literal(value)?),
                _ => return None,
            }
        }
        file.name = name_of(&file.name);
        file.mime = kind.unwrap_or_else(|| mime(&file.name).to_owned());
        Some(Self {
            file,
            caption: caption.filter(|caption| !caption.trim().is_empty()),
            drawing: drawing.filter(|drawing| !drawing.trim().is_empty()),
        })
    }
}

/* === Public Functions === */

/// The files written in `text`, in order, each with the bytes its call takes.
pub fn spans(text: &str) -> Vec<(Range<usize>, InlineFile)> {
    if !text.contains("#file(") {
        return Vec::new();
    }
    markup::parse(text)
        .into_iter()
        .filter_map(|inline| match inline.kind {
            markup::InlineKind::File(file) => Some((inline.source, *file)),
            _ => None,
        })
        .collect()
}

/// Whether `text` can take a file into it: any text but a fence, a callout, a layout or an embed,
/// which are read whole.
pub fn takes_files(text: &str) -> bool {
    markup::fence(text).is_none() && markup::layout(text).is_none() && markup::callout(text).is_none() && markup::embed(text).is_none()
}

/// `node`'s text with its files written in it: its content, unless it still holds files the way
/// Kastalia kept them before they were inline.
pub fn text(node: &Node) -> Cow<'_, str> {
    if node.kind != Kind::Block {
        return Cow::Borrowed(&node.content);
    }
    let base = match fenced(&node.content) {
        Some((hash, caption, drawing)) => {
            let row = node.files.iter().find(|file| file.hash == hash).cloned();
            let file = row.unwrap_or_else(|| File {
                hash: hash.to_owned(),
                name: UNNAMED.to_owned(),
                ..File::default()
            });
            let caption = caption.map(str::to_owned);
            Cow::Owned(
                InlineFile {
                    caption,
                    drawing,
                    ..InlineFile::new(file)
                }
                .markup(),
            )
        }
        None => Cow::Borrowed(node.content.as_str()),
    };
    let rows: Vec<File> = rows_beside(node, &base).cloned().collect();
    if rows.is_empty() {
        return base;
    }
    match append(&base, rows) {
        Some(text) => Cow::Owned(text),
        None => base,
    }
}

/// The files `node` holds, those in its text first.
pub fn files(node: &Node) -> Vec<File> {
    if node.files.is_empty() && !node.content.contains(LANGUAGE) {
        return Vec::new();
    }
    let mut out: Vec<File> = spans(&text(node)).into_iter().map(|(_, inline)| inline.file).collect();
    out.extend(loose(node));
    out
}

/// The file rows of `node` its text cannot take: those of a page, or of a block of code, a callout
/// or a layout.
pub fn loose(node: &Node) -> Vec<File> {
    if node.files.is_empty() {
        return Vec::new();
    }
    let text = text(node);
    rows_beside(node, &text).cloned().collect()
}

/// The first file `node` holds.
pub fn file_of(node: &Node) -> Option<File> {
    files(node).into_iter().next()
}

/// The file with the blob `hash` in `node`'s text, with its caption and drawing.
pub fn find(node: &Node, hash: &str) -> Option<InlineFile> {
    spans(&text(node)).into_iter().map(|(_, inline)| inline).find(|inline| inline.file.hash == hash)
}

/// The live block that holds the blob `hash`: `near` when it does, else any other.
pub fn holder(graph: &Graph, hash: &str, near: NodeId) -> Option<NodeId> {
    let holds = |node: &Node| files(node).iter().any(|file| file.hash == hash);
    if graph.node(near).is_some_and(holds) {
        return Some(near);
    }
    graph.visible_nodes().find_map(|(&id, node)| (node.kind == Kind::Block && holds(node)).then_some(id))
}

/// `text` without the lines that hold files and nothing else, for writing its words apart from them.
pub fn words(text: &str) -> Cow<'_, str> {
    if spans(text).is_empty() {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.lines().filter(|line| !is_file_line(line)).collect::<Vec<_>>().join("\n"))
}

/// Whether `text` is a file and nothing else.
pub fn is_file_block(text: &str) -> bool {
    if markup::fence(text).is_some_and(|fence| fence.language == LANGUAGE) {
        return true;
    }
    let trimmed = text.trim();
    trimmed.starts_with("#file(") && matches!(spans(trimmed).as_slice(), [(range, _)] if *range == (0..trimmed.len()))
}

/// `text` with `files` written at byte `at`, set apart from the words beside them, and the byte
/// after the last; `None` when the text takes no files there.
pub fn insert_at(text: &str, at: usize, files: Vec<File>) -> Option<(String, usize)> {
    if !takes_files(text) {
        return None;
    }
    let held = spans(text);
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    // A Place Inside a File Is the Place After It.
    if let Some((range, _)) = held.iter().find(|(range, _)| range.start < at && at < range.end) {
        at = range.end;
    }
    let (before, after) = text.split_at(at);
    let count = held.len() + files.len();
    let written = files.into_iter().map(|file| InlineFile::new(file).markup()).collect::<Vec<_>>().join(" ");
    let mut out = before.to_owned();
    if before.chars().next_back().is_some_and(|c| !c.is_whitespace()) {
        out.push(' ');
    }
    out.push_str(&written);
    let end = out.len();
    if after.chars().next().is_some_and(|c| !c.is_whitespace()) {
        out.push(' ');
    }
    out.push_str(after);
    // Inside Raw Text or Math the Call Would Be Read as Its Letters.
    (spans(&out).len() == count).then_some((out, end))
}

/// `text` with `files` written at its end: on a line of their own under words, beside other files.
pub fn append(text: &str, files: Vec<File>) -> Option<String> {
    let last = text.rsplit('\n').next().unwrap_or_default();
    let bare = last.trim().is_empty() || markup::prefix(text).is_some_and(|prefix| text[prefix.len..].trim().is_empty());
    let base = if bare || is_file_line(last) { text.to_owned() } else { format!("{text}\n") };
    let end = base.len();
    insert_at(&base, end, files).map(|(text, _)| text)
}

/// `text` with the first file of the blob `hash` as `change` leaves it, or without it when `change`
/// returns `None`; `None` when the text holds no such file.
fn rewrite(text: &str, hash: &str, change: impl FnOnce(InlineFile) -> Option<InlineFile>) -> Option<String> {
    let (range, inline) = spans(text).into_iter().find(|(_, inline)| inline.file.hash == hash)?;
    let (before, after) = (&text[..range.start], &text[range.end..]);
    Some(match change(inline) {
        Some(inline) => format!("{before}{}{after}", inline.markup()),
        // The Space That Set the File Apart Goes With It.
        None => match (before.strip_suffix([' ', '\n']), after.strip_prefix(' ')) {
            (_, Some(after)) if before.is_empty() || before.ends_with('\n') => format!("{before}{after}"),
            (Some(before), _) if after.is_empty() || after.starts_with(char::is_whitespace) => format!("{before}{after}"),
            _ => format!("{before}{after}"),
        },
    })
}

/// `node`'s text with `drawing` as the annotations of its image `hash`; a blank drawing clears them.
pub fn annotate(node: &Node, hash: &str, drawing: &str) -> Option<String> {
    rewrite(&text(node), hash, |inline| {
        Some(InlineFile {
            drawing: (!drawing.trim().is_empty()).then(|| drawing.to_owned()),
            ..inline
        })
    })
}

/// `node`'s text without the file `hash`.
pub fn without(node: &Node, hash: &str) -> Option<String> {
    rewrite(&text(node), hash, |_| None)
}

/// The operations that write the files `node` still holds as rows or as a fence in its text, or
/// `None` when they are there already or its text cannot take them.
pub fn inline(id: NodeId, node: &Node) -> Option<Vec<Op>> {
    let text = text(node);
    let mut ops = Vec::new();
    if *text != node.content {
        ops.push(Op::Text(SetText {
            node: id,
            text: text.clone().into_owned(),
        }));
    }
    let kept: Vec<FileId> = rows_beside(node, &text).map(|file| file.id).collect();
    if node.kind == Kind::Block {
        ops.extend(
            node.files
                .iter()
                .filter(|file| !kept.contains(&file.id))
                .map(|file| Op::File(SetFile { node: id, file: file.id, entry: None })),
        );
    }
    (!ops.is_empty()).then_some(ops)
}

/// The edit that writes every file of `graph` in its block's text, or `None` when all are; see
/// [`inline`].
pub fn inline_all(graph: &Graph) -> Option<Patch> {
    let mut nodes: Vec<_> =
        graph.nodes.iter().filter(|(_, node)| !node.files.is_empty() || fenced(&node.content).is_some()).map(|(id, _)| *id).collect();
    nodes.sort_unstable();
    let ops: Vec<Op> =
        nodes.into_iter().filter(|id| !graph.is_project(*id)).filter_map(|id| inline(id, graph.node(id)?)).flatten().collect();
    (!ops.is_empty()).then_some(Patch { ops })
}

/// The edit that adds a file block for each of `files` under `parent`, after its children, in order.
pub fn insert(graph: &Graph, parent: NodeId, files: Vec<File>) -> Result<InsertFiles, Error> {
    let node = graph.require(parent)?;
    let mut last = node.children.last().and_then(|child| graph.node(*child)).map(|child| child.order.clone());
    let blocks = files
        .into_iter()
        .map(|file| {
            let key = order::between(last.as_deref(), None);
            last = Some(key.clone());
            NewFile {
                block: NodeId::generate(),
                order: key,
                file,
            }
        })
        .collect();
    Ok(InsertFiles { parent, blocks })
}

/// The edit that adds a file block for each of `files` where they were pasted or picked in `block`:
/// in place of `block` when it is an empty leaf, as its first children when its children show, and
/// right after it otherwise; for a block whose own text takes no files. On a page they go after its blocks.
pub fn place(graph: &Graph, block: NodeId, files: Vec<File>) -> Result<PlaceFiles, Error> {
    let node = graph.require(block)?;
    let next_after = |parent: NodeId| -> Result<Option<String>, Error> {
        let siblings = &graph.require(parent)?.children;
        let at = siblings.iter().position(|id| *id == block);
        Ok(at.and_then(|at| siblings.get(at + 1)).and_then(|id| graph.node(*id)).map(|next| next.order.clone()))
    };
    let empty = node.content.trim().is_empty() && node.children.is_empty() && node.files.is_empty() && node.properties.is_empty();
    let (parent, before, after, remove) = match (node.kind, node.parent) {
        (crate::graph::Kind::Block, Some(parent)) if empty => (parent, Some(node.order.clone()), next_after(parent)?, Some(block)),
        (crate::graph::Kind::Block, _) if !node.children.is_empty() && !node.collapsed => {
            let first = node.children.first().and_then(|id| graph.node(*id)).map(|first| first.order.clone());
            (block, None, first, None)
        }
        (crate::graph::Kind::Block, Some(parent)) => (parent, Some(node.order.clone()), next_after(parent)?, None),
        _ => {
            let last = node.children.last().and_then(|id| graph.node(*id)).map(|last| last.order.clone());
            (block, last, None, None)
        }
    };
    let mut previous = before;
    let blocks = files
        .into_iter()
        .map(|file| {
            let key = order::between(previous.as_deref(), after.as_deref());
            previous = Some(key.clone());
            NewFile {
                block: NodeId::generate(),
                order: key,
                file,
            }
        })
        .collect();
    Ok(PlaceFiles { parent, blocks, remove })
}

/// The edit that renames the file `hash` in `block`'s text to `name` and sets its caption, an empty
/// caption removing it. The file keeps its type; `None` when the text holds no such file, or `name`
/// is blank.
pub fn describe(graph: &Graph, block: NodeId, hash: &str, name: &str, caption: &str) -> Option<EditBlock> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let caption = single_line(caption);
    let content = rewrite(&text(graph.node(block)?), hash, |inline| {
        Some(InlineFile {
            file: File {
                mime: inline.file.media_type().to_owned(),
                name: name_of(name),
                ..inline.file
            },
            caption: (!caption.is_empty()).then_some(caption),
            ..inline
        })
    })?;
    Some(EditBlock { block, content })
}

/// A file no live page uses any more: it sits on a deleted block or page, and nothing live names
/// its blob. Its bytes stay until the graph is next opened past any undo, then wait 30 days in the
/// blob trash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unused {
    pub file: File,

    /// The deleted node that holds the file.
    pub node: NodeId,

    /// The deleted block or page whose undelete brings the file back: the top of what was deleted.
    pub restore: NodeId,

    /// The title of the page it was on, live or deleted, when one is known.
    pub page: Option<String>,
}

/// The unused files of `graph`, one per blob, largest first.
pub fn unused(graph: &Graph) -> Vec<Unused> {
    let live: std::collections::HashSet<&str> = graph
        .nodes
        .values()
        .flat_map(|node| node.files.iter().map(|file| file.hash.as_str()).chain(markup::blob_refs(&node.content)))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Unused> = Vec::new();
    for (id, node) in &graph.tombstones {
        if graph.is_project(*id) {
            continue;
        }
        for file in files(node) {
            if live.contains(file.hash.as_str()) || !seen.insert(file.hash.clone()) {
                continue;
            }
            let restore = deleted_root(graph, *id);
            out.push(Unused {
                file,
                node: *id,
                restore,
                page: page_title(graph, *id),
            });
        }
    }
    out.sort_by(|left, right| right.file.size.cmp(&left.file.size).then_with(|| left.file.name.cmp(&right.file.name)));
    out
}

/// The edit that brings unused file `entry` back: undeleting what was deleted with it.
pub fn restore(entry: &Unused) -> crate::edits::Patch {
    crate::edits::Patch {
        ops: vec![crate::edits::Op::Undelete(crate::edits::UndeleteNode { node: entry.restore })],
    }
}

/* === Private Functions === */

/// The blob, caption and drawing lines of a file block from before files were inline.
fn fenced(text: &str) -> Option<(&str, Option<&str>, Option<String>)> {
    let fence = markup::fence(text).filter(|fence| fence.language == LANGUAGE)?;
    let word = |line: &str| line.split_whitespace().next().map(str::to_owned);
    let hash = fence.body.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some(SOURCE)).then(|| words.next()).flatten().and_then(|word| markup::blob_refs(word).next())
    })?;
    let caption = fence.body.lines().find_map(|line| {
        let rest = line.trim_start().strip_prefix(CAPTION)?;
        rest.starts_with(char::is_whitespace).then(|| rest.trim()).filter(|caption| !caption.is_empty())
    });
    let drawing: Vec<&str> = fence.body.lines().filter(|line| !matches!(word(line).as_deref(), Some(SOURCE | CAPTION))).collect();
    let drawing = drawing.join("\n");
    Some((hash, caption, (!drawing.trim().is_empty()).then_some(drawing)))
}

/// The file rows of `node` that `text` does not name.
fn rows_beside<'a>(node: &'a Node, text: &str) -> impl Iterator<Item = &'a File> + use<'a> {
    let named: Vec<String> = match node.files.is_empty() {
        true => Vec::new(),
        false => spans(text).into_iter().map(|(_, inline)| inline.file.hash).collect(),
    };
    node.files.iter().filter(move |file| !named.contains(&file.hash))
}

/// Whether `line` holds files and nothing else.
fn is_file_line(line: &str) -> bool {
    let mut at = 0;
    for (range, _) in spans(line) {
        if !line[at..range.start].trim().is_empty() {
            return false;
        }
        at = range.end;
    }
    at > 0 && line[at..].trim().is_empty()
}

/// The arguments of a call, split at the commas outside strings.
fn arguments(args: &str) -> Vec<&str> {
    let (mut out, mut start, mut quoted, mut escaped) = (Vec::new(), 0, false, false);
    for (index, c) in args.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ',' if !quoted => {
                out.push(&args[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    if !args[start..].trim().is_empty() {
        out.push(&args[start..]);
    }
    out
}

/// `text` as a string literal on one line. The input edits a file as one unit only while its call
/// holds no control character, so any that has no escape becomes a space.
fn quoted(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => ' ',
            c => c,
        })
        .collect();
    markup::typst_string(&clean)
}

/// A file's name, never empty.
fn name_of(name: &str) -> String {
    if name.trim().is_empty() { UNNAMED.to_owned() } else { name.to_owned() }
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A file's id in text: the first half of its hash.
fn id_of(hash: &str) -> FileId {
    FileId(hash.get(..32).and_then(|half| u128::from_str_radix(half, 16).ok()).unwrap_or_default())
}

/// The top of the deleted subtree holding tombstone `id`: the first node up whose parent is live.
fn deleted_root(graph: &Graph, id: NodeId) -> NodeId {
    let mut current = id;
    while let Some(parent) = graph.tombstone(current).and_then(|node| node.parent) {
        if graph.tombstone(parent).is_none() {
            break;
        }
        current = parent;
    }
    current
}

/// The title of the page above node `id`, looking through live nodes and tombstones.
fn page_title(graph: &Graph, id: NodeId) -> Option<String> {
    let mut current = id;
    for _ in 0..10_000 {
        let node = graph.node(current).or_else(|| graph.tombstone(current))?;
        if node.kind == crate::graph::Kind::Page {
            return Some(match graph.node(current) {
                Some(_) => graph.page_title(current),
                None => node.name.clone(),
            });
        }
        current = node.parent?;
    }
    None
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "a3f1c2d4e5b6a7980a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f6071";

    fn file(name: &str) -> File {
        File {
            hash: HASH.into(),
            name: name.into(),
            mime: mime(name).into(),
            size: 42,
            ..File::default()
        }
    }

    fn call(name: &str) -> String {
        format!("#file(\"blob:{HASH}\", name: \"{name}\", size: 42)")
    }

    #[::core::prelude::v1::test]
    fn a_file_reads_back_as_it_was_written() {
        let plain = InlineFile::new(file("plan.pdf"));
        assert_eq!(plain.markup(), call("plan.pdf"));
        let full = InlineFile {
            file: File {
                name: "a, \"b\" [c] (d).png".into(),
                mime: "image/x-odd".into(),
                ..plain.file.clone()
            },
            caption: Some("The *valley*, at #dawn".into()),
            drawing: Some("size 40 30\ntext red 16 10,10 200 \"a \\u0060 b\"\tc".into()),
        };
        let written = full.markup();
        assert!(!written.chars().any(char::is_control), "one line, so the input edits it as one unit");
        let text = format!("Before {written} after {}", plain.markup());
        let found = spans(&text);
        assert_eq!(found.iter().map(|(_, inline)| inline.clone()).collect::<Vec<_>>(), [full, plain]);
        assert_eq!(&text[found[0].0.clone()], written);
        assert_eq!(markup::plain(&text), "Before a, \"b\" [c] (d).png after plan.pdf");
        assert_eq!(markup::blob_refs(&text).collect::<Vec<_>>(), [HASH, HASH]);
        assert!(markup::call_tokens(&call("plan.pdf")).is_empty(), "a card has no words to colour");
    }

    #[::core::prelude::v1::test]
    fn what_is_not_a_file_stays_as_written() {
        for text in
            ["#file(\"plan.pdf\")", "#file(\"blob:12\", size: 1)", &call("a.png").replace("size", "newer"), &format!("`{}`", call("a.png"))]
        {
            assert!(spans(text).is_empty(), "{text}");
        }
        assert!(is_file_block(&format!(" {} ", call("a.png"))));
        assert!(!is_file_block(&format!("{0} {0}", call("a.png"))) && !is_file_block("text"));
    }

    #[::core::prelude::v1::test]
    fn files_go_into_text_set_apart_from_its_words() {
        let one = || vec![file("a.png")];
        assert_eq!(insert_at("", 0, one()), Some((call("a.png"), call("a.png").len())));
        assert_eq!(insert_at("ab", 1, one()).unwrap().0, format!("a {} b", call("a.png")));
        assert_eq!(insert_at("a b", 2, one()).unwrap().0, format!("a {} b", call("a.png")));
        // A Place Inside a File Is the Place After It.
        assert_eq!(insert_at(&call("b.png"), 5, one()).unwrap().0, format!("{} {}", call("b.png"), call("a.png")));
        assert_eq!(insert_at("`raw`", 2, one()), None);
        assert_eq!(insert_at("```rust\nfn\n```", 9, one()), None);
        assert_eq!(append("Words", one()).unwrap(), format!("Words\n{}", call("a.png")));
        assert_eq!(append(&format!("Words\n{}", call("b.png")), one()).unwrap(), format!("Words\n{} {}", call("b.png"), call("a.png")));
        assert_eq!(append("= ", one()).unwrap(), format!("= {}", call("a.png")));
        assert_eq!(append("#columns(2)", one()), None);
    }

    #[::core::prelude::v1::test]
    fn files_kept_the_old_way_read_as_text_and_convert_without_loss() {
        let row = |id: u128, hash: &str, name: &str| File {
            id: FileId(id),
            hash: hash.into(),
            ..file(name)
        };
        let other = "b".repeat(64);
        let mut graph = Graph::default();
        graph.nodes.insert(NodeId(1), Node::page("Files", None));
        let blocks: [(u128, String, Vec<File>); 5] = [
            (2, format!("```file\nsource blob:{HASH}\ncaption A map\nsize 40 30\npen red 1 1,1 2,2\n```"), vec![row(7, HASH, "map.png")]),
            (3, "Two papers".into(), vec![row(8, HASH, "a.pdf"), row(9, &other, "b.pdf")]),
            (4, "```rust\nfn main() {}\n```".into(), vec![row(10, HASH, "main.rs")]),
            (5, "Nothing here".into(), Vec::new()),
            (6, format!("```file\nsource blob:{HASH}\n```"), Vec::new()),
        ];
        for (id, content, rows) in blocks {
            let mut node = Node::block(NodeId(1), content);
            rows.into_iter().for_each(|file| node.put_file(file));
            graph.nodes.insert(NodeId(id), node);
        }
        let shown = |graph: &Graph| -> Vec<Vec<(String, String)>> {
            let held = |id| files(graph.node(NodeId(id)).unwrap()).into_iter().map(|file| (file.hash, file.name)).collect();
            (2..=6).map(held).collect()
        };
        let before = shown(&graph);
        assert_eq!(before.iter().map(Vec::len).collect::<Vec<_>>(), [1, 2, 1, 0, 1]);

        crate::Edit::from(inline_all(&graph).unwrap()).commit_to(&mut graph).unwrap();
        assert_eq!(shown(&graph), before, "the same files, under the same names, in the same blocks");
        let map = find(graph.node(NodeId(2)).unwrap(), HASH).unwrap();
        assert_eq!((map.caption.as_deref(), map.drawing.as_deref()), (Some("A map"), Some("size 40 30\npen red 1 1,1 2,2")));
        let papers = graph.node(NodeId(3)).unwrap();
        assert!(papers.files.is_empty() && papers.content.starts_with("Two papers\n#file("));
        assert_eq!(spans(&papers.content).len(), 2);
        assert_eq!(graph.node(NodeId(4)).unwrap().files.len(), 1, "code cannot take a file into its text");
        assert_eq!(loose(graph.node(NodeId(4)).unwrap()).len(), 1);
        assert_eq!(inline_all(&graph), None, "a second pass finds nothing to do");
    }

    #[::core::prelude::v1::test]
    fn a_file_is_annotated_renamed_and_removed_in_its_text() {
        let mut graph = Graph::default();
        graph.nodes.insert(NodeId(2), Node::block(NodeId(1), format!("See {} here", call("map.png"))));
        let body = "size 4000 3000\npen red 12 100,100 200,200";
        let set = |graph: &mut Graph, content: String| graph.nodes.get_mut(&NodeId(2)).unwrap().content = content;
        let content = annotate(graph.node(NodeId(2)).unwrap(), HASH, body).unwrap();
        set(&mut graph, content);
        let edit = describe(&graph, NodeId(2), HASH, " route ", "The\nroute").unwrap();
        set(&mut graph, edit.content);
        let node = graph.node(NodeId(2)).unwrap();
        let found = find(node, HASH).unwrap();
        assert_eq!((found.file.name.as_str(), found.file.media_type()), ("route", "image/png"), "a file keeps its type");
        assert_eq!((found.caption.as_deref(), found.drawing.as_deref()), (Some("The route"), Some(body)));
        assert_eq!(find(&Node::block(NodeId(1), annotate(node, HASH, " \n").unwrap()), HASH).unwrap().drawing, None);
        assert_eq!(without(node, HASH).as_deref(), Some("See here"));
        let lines = Node::block(NodeId(1), format!("Files\n{} last", call("a.png")));
        assert_eq!(without(&lines, HASH).as_deref(), Some("Files\nlast"), "what followed the file keeps its line");
        assert!(describe(&graph, NodeId(2), HASH, " ", "").is_none());
        assert!(annotate(node, &"b".repeat(64), body).is_none());
    }

    #[::core::prelude::v1::test]
    fn pasted_files_take_an_empty_blocks_place_or_follow_the_block() {
        use crate::{CreatePage, Edit, EditBlock, InsertBlock};
        let mut graph = Graph::default();
        let (page, first, empty, last) = (NodeId::generate(), NodeId::generate(), NodeId::generate(), NodeId::generate());
        Edit::from(CreatePage {
            page,
            title: "Photos".into(),
            journal: None,
            block: first,
        })
        .commit_to(&mut graph)
        .unwrap();
        Edit::from(EditBlock { block: first, content: "First".into() }).commit_to(&mut graph).unwrap();
        let order = |graph: &Graph, at: usize| graph.order_at(page, at, None);
        for (id, content) in [(empty, ""), (last, "Last")] {
            let len = graph.node(page).unwrap().children.len();
            let edit = InsertBlock {
                block: id,
                parent: page,
                order: order(&graph, len),
                content: content.into(),
            };
            Edit::from(edit).commit_to(&mut graph).unwrap();
        }
        let file = |hash: char| File {
            id: crate::graph::FileId::generate(),
            hash: std::iter::repeat_n(hash, 64).collect(),
            name: format!("{hash}.png"),
            mime: "image/png".into(),
            size: 1,
        };
        // An Empty Block Gives Way to the Files, at Its Own Level.
        let edit = place(&graph, empty, vec![file('a'), file('b')]).unwrap();
        assert_eq!((edit.parent, edit.remove), (page, Some(empty)));
        Edit::from(edit).commit_to(&mut graph).unwrap();
        let children = graph.node(page).unwrap().children.clone();
        assert_eq!(children.len(), 4);
        assert_eq!((children[0], children[3]), (first, last));
        assert!(graph.node(empty).is_none());
        assert!(children[1..3].iter().all(|id| graph.node(*id).is_some_and(|node| is_file_block(&node.content))));
        // A Block With Text Keeps It, and the File Follows at Its Level.
        let edit = place(&graph, first, vec![file('c')]).unwrap();
        assert_eq!((edit.parent, edit.remove), (page, None));
        let added = edit.blocks[0].block;
        Edit::from(edit).commit_to(&mut graph).unwrap();
        assert_eq!(graph.node(page).unwrap().children[1], added);
    }

    #[test]
    fn deleted_files_nothing_else_uses_are_unused_and_restorable() {
        use crate::{DeleteBlock, Edit};
        let mut graph = Graph::default();
        graph.nodes.insert(NodeId(1), Node::page("Photos", None));
        let file = |hash: char, size: u64| File {
            id: crate::FileId(size as u128),
            hash: hash.to_string().repeat(64),
            name: format!("{hash}.png"),
            mime: "image/png".into(),
            size,
        };
        for (id, content, attached) in [(2, "holder", Some(file('a', 10))), (3, "kept", Some(file('b', 20))), (4, "names blob:", None)] {
            let mut node = Node::block(NodeId(1), content);
            node.order = order::between(None, None);
            if let Some(attached) = attached {
                node.files.push(attached);
            }
            graph.nodes.insert(NodeId(id), node);
            graph.attach(NodeId(1), NodeId(id));
        }
        graph.nodes.get_mut(&NodeId(4)).unwrap().content = format!("names blob:{}", "b".repeat(64));
        for block in [2, 3] {
            Edit::from(DeleteBlock { block: NodeId(block) }).commit_to(&mut graph).unwrap();
        }
        let found = unused(&graph);
        assert_eq!(found.len(), 1, "a blob live text still names is in use");
        assert_eq!((found[0].file.name.as_str(), found[0].restore, found[0].page.as_deref()), ("a.png", NodeId(2), Some("Photos")));
        Edit::from(restore(&found[0])).commit_to(&mut graph).unwrap();
        assert!(graph.node(NodeId(2)).is_some() && unused(&graph).is_empty());
    }
}

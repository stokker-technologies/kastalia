/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Reader contracts exercised entirely through in-memory EPUBs.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

use std::io::{Cursor, Write};
use std::sync::Arc;

use kastalia_epub::{BlockKind, Book, Chapter, Error, Match, Style};
use unicode_normalization::is_nfc;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

/* === Constants === */

const CONTAINER: &str = r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
    <rootfiles><rootfile full-path="OPS/books/book.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

const PACKAGE: &str = r#"<package version="3.0" xmlns="http://www.idpf.org/2007/opf">
    <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
        <dc:title>Tea &amp; Coffee</dc:title><dc:language>en</dc:language>
    </metadata>
    <manifest>
        <item id="b" href="../text/ch%202.xhtml" media-type="application/xhtml+xml"/>
        <item id="nav" href="../nav.xhtml" properties="nav scripted" media-type="application/xhtml+xml"/>
        <item id="a" href="../text/one.xhtml" media-type="application/xhtml+xml"/>
        <item id="pic" href="../images/tea%20cup.png" media-type="image/png"/>
    </manifest>
    <spine page-progression-direction="rtl">
        <itemref idref="a"/><itemref idref="b" linear="no"/><itemref idref="nav"/>
    </spine>
</package>"#;

const NAV: &str = r#"<!DOCTYPE html><html xmlns:epub="http://www.idpf.org/2007/ops"><body>
    <nav epub:type="landmarks"><ol><li><a href="text/one.xhtml">Wrong</a></li></ol></nav>
    <nav epub:type="toc"><ol>
        <li><a href="text/one.xhtml">First <b>part</b></a>
            <ol><li><a href="text/ch%202.xhtml#note%2D4">Note</a></li></ol>
        </li>
    </ol></nav><p>After navigation</p></body></html>"#;

const ONE: &str = r#"<package><manifest><item id="a" href="../text/one.xhtml" media-type="application/xhtml+xml"/></manifest>
    <spine><itemref idref="a"/></spine></package>"#;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn archive(opf: &str, files: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, contents) in [("mimetype", "application/epub+zip"), ("META-INF/container.xml", CONTAINER), ("OPS/books/book.opf", opf)]
        .into_iter()
        .chain(files.iter().copied())
    {
        zip.start_file(name, options).unwrap();
        zip.write_all(contents.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn check(chapter: &Chapter) {
    assert!(is_nfc(&chapter.text));
    let chars: Vec<_> = chapter.text.chars().collect();
    let mut cursor = 0;
    for (i, block) in chapter.blocks.iter().enumerate() {
        if i > 0 {
            assert_eq!(chars[cursor], '\n');
            cursor += 1;
        }
        assert_eq!(cursor, block.range.start);
        assert_eq!(block.range.is_empty(), matches!(block.kind, BlockKind::Image { .. } | BlockKind::Rule));
        for run in &block.runs {
            assert_eq!(cursor, run.range.start);
            assert!(!run.range.is_empty());
            assert!(run.range.end <= block.range.end);
            cursor = run.range.end;
        }
        assert_eq!(cursor, block.range.end);
    }
    assert_eq!(cursor, chars.len());
    assert!(chapter.anchors.values().all(|&i| i <= cursor));
}

fn open(opf: &str, files: &[(&str, &str)]) -> Book {
    let book = Book::open(archive(opf, files)).unwrap();
    for index in 0..book.info().chapters.len() {
        check(&book.chapter(index).unwrap());
    }
    book
}

fn single(xhtml: &str) -> Arc<Chapter> {
    open(ONE, &[("OPS/text/one.xhtml", xhtml)]).chapter(0).unwrap()
}

/* === Tests === */

#[test]
fn epub_three() {
    fn shareable<T: Send + Sync>() {}
    shareable::<Book>();
    let book = open(
        PACKAGE,
        &[
            ("OPS/nav.xhtml", NAV),
            ("OPS/text/one.xhtml", r#"<html><body><h1>📙 Café</h1><p>See <a href="ch%202.xhtml#note-4">note</a></p></body></html>"#),
            (
                "OPS/text/ch 2.xhtml",
                r#"<html xmlns:epub="http://www.idpf.org/2007/ops"><body>
            <p>Résumé</p><aside epub:type="footnote" id="note-4"><p>CAFE&#x301; here.</p></aside>
        </body></html>"#,
            ),
        ],
    );
    let info = book.info();
    assert_eq!(info.title, "Tea & Coffee");
    assert_eq!(info.language.as_deref(), Some("en"));
    assert!(info.rtl);
    assert_eq!(info.chapters.len(), 3);
    assert_eq!(info.chapters[0].href, "OPS/text/one.xhtml");
    assert_eq!(info.chapters[0].title.as_deref(), Some("First part"));
    assert_eq!(info.chapters[1].title.as_deref(), Some("Note"));
    let first = &info.contents[0];
    assert_eq!((first.chapter, first.offset), (0, 0));
    let note = &first.children[0];
    assert_eq!((note.chapter, note.offset), (1, 7));
    let chapter = book.chapter(0).unwrap();
    assert!(Arc::ptr_eq(&chapter, &book.clone().chapter(0).unwrap()));
    let href = chapter.blocks[1].runs.last().unwrap().style.link.as_deref().unwrap();
    assert_eq!(href, "ch%202.xhtml#note-4");
    assert_eq!(book.resolve(0, href), Some((1, 7)));
    assert_eq!(book.resolve(1, "#note-4"), Some((1, 7)));
    assert_eq!(book.resolve(1, "#absent"), None);
    assert_eq!(book.resolve(1, "one.xhtml"), Some((0, 0)));
    assert_eq!(book.chapter(1).unwrap().blocks[1].kind, BlockKind::Footnote);
    assert_eq!(book.chapter(2).unwrap().text, "After navigation");
    assert_eq!(book.search("cafe\u{301}", 5), [Match { chapter: 0, range: 2..6 }, Match { chapter: 1, range: 7..11 }]);
    assert_eq!(book.search("CAFÉ", 1).len(), 1);
    assert!(book.search("CAFÉ", 0).is_empty());
    assert!(book.search("", 1).is_empty());
}

#[test]
fn epub_two() {
    let opf = r#"<package version="2.0"><manifest>
        <item id="toc" href="../toc.ncx" media-type="application/x-dtbncx+xml"/>
        <item id="page" href="../a.xhtml" media-type="application/xhtml+xml"/>
    </manifest><spine toc="toc"><itemref idref="page"/></spine></package>"#;
    let ncx = r#"<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><navMap>
        <navPoint><navLabel><text>Intro</text></navLabel><content src="a.xhtml"/>
            <navPoint><navLabel><text>Next</text></navLabel><content src="a.xhtml#two"/></navPoint>
        </navPoint></navMap></ncx>"#;
    let book = open(opf, &[("OPS/toc.ncx", ncx), ("OPS/a.xhtml", r#"<div><p>Hi</p><p id="two">Two</p></div>"#)]);
    assert_eq!(book.info().chapters[0].title.as_deref(), Some("Intro"));
    let nested = &book.info().contents[0].children[0];
    assert_eq!(nested.label, "Next");
    assert_eq!((nested.chapter, nested.offset), (0, 3));
}

#[test]
fn canonical_offsets() {
    let ch = single(
        r#"<html><head><title>Hidden</title></head><body>
        <script>hidden</script><style>hidden</style>
        <h2 id="title">   A&#x9; &amp;   B   </h2>
        <div id="intro">  📚   Cafe<em>&#x301;</em>    <unknown id="word"> déjà  </unknown>vu<br/>again</div>
        <pre>  x  y
  z  </pre><blockquote><p> Quote </p></blockquote>
    </body></html>"#,
    );
    assert_eq!(ch.text, "A & B\n📚 Café déjà vu\nagain\nx  y\n  z\nQuote");
    assert_eq!(ch.anchors["title"], 0);
    assert_eq!(ch.anchors["intro"], 6);
    assert_eq!(ch.anchors["word"], 13);
    assert_eq!(ch.blocks[0].kind, BlockKind::Heading(2));
    assert_eq!(ch.blocks[1].kind, BlockKind::Paragraph);
    assert_eq!(ch.blocks[2].kind, BlockKind::Preformatted);
    assert_eq!(ch.blocks[3].kind, BlockKind::Quote);
}

#[test]
fn inline_styles() {
    let ch =
        single(r##"<p>plain <em>e<strong>é</strong></em><a href="#raw"><code>c</code></a><sup>s</sup><sub>b</sub><small>m</small></p>"##);
    let runs = &ch.blocks[0].runs;
    assert_eq!(ch.text, "plain eécsbm");
    assert_eq!(runs.len(), 7);
    assert_eq!(runs[0].style, Style::default());
    assert_eq!(runs[0].range, 0..6);
    assert!(runs[1].style.emphasis && !runs[1].style.strong);
    assert!(runs[2].style.emphasis && runs[2].style.strong);
    assert_eq!(runs[2].range, 7..8);
    assert!(runs[3].style.code);
    assert_eq!(runs[3].style.link.as_deref(), Some("#raw"));
    assert!(runs[4].style.superscript && runs[5].style.subscript && runs[6].style.small);
}

#[test]
fn structural_blocks() {
    use BlockKind::*;
    let ch = single(
        r#"<div><ol><li>One<ul><li>Nested</li></ul></li><li><p>Two</p></li></ol>
        <table><tr><th> First </th><td> <strong> Last </strong> </td></tr></table><hr/>
        <figure><img src="x" alt="cup"/><figcaption>Tea</figcaption></figure></div>"#,
    );
    assert_eq!(ch.text, "One\nNested\nTwo\nFirst  Last\n\n\nTea");
    let kinds: Vec<_> = ch.blocks.iter().map(|b| b.kind.clone()).collect();
    assert_eq!(
        kinds,
        [
            ListItem { depth: 0, marker: "1.".into() },
            ListItem { depth: 1, marker: "•".into() },
            ListItem { depth: 0, marker: "2.".into() },
            TableRow,
            Rule,
            Image { href: "x".into(), alt: "cup".into() },
            Caption,
        ]
    );
}

#[test]
fn local_resources() {
    let book = open(
        ONE.replace("</manifest>", r#"<item id="pic" href="../images/tea%20cup.png" media-type="image/png"/></manifest>"#).as_str(),
        &[
            (
                "OPS/text/one.xhtml",
                r#"<div xmlns:xlink="http://www.w3.org/1999/xlink">
            <svg><title>Ignored</title></svg><svg id="art"><image xlink:href="../images/tea%20cup.png"/></svg></div>"#,
            ),
            ("OPS/images/tea cup.png", "image contents"),
            ("secret", "outside"),
        ],
    );
    let ch = book.chapter(0).unwrap();
    assert_eq!(ch.blocks.len(), 1);
    assert_eq!(ch.anchors["art"], 0);
    let BlockKind::Image { href, .. } = &ch.blocks[0].kind else { panic!("missing SVG image") };
    let resource = book.resource(0, href).unwrap();
    assert_eq!(resource.media_type, "image/png");
    assert_eq!(resource.bytes, b"image contents");
    for href in [
        "../../../secret",
        "%2e%2e/%2E%2E/../secret",
        "/secret",
        "%2Fsecret",
        "file:secret",
        "https://example.com",
        r"..\secret",
        "missing",
    ] {
        assert!(book.resource(0, href).is_none());
        assert!(book.resolve(0, href).is_none());
    }
    let unsafe_opf = ONE.replace("../text/one.xhtml", "../../../secret");
    assert!(matches!(Book::open(archive(&unsafe_opf, &[("secret", "text")])), Err(Error::Invalid(_))));
}

#[test]
fn directory_limits() {
    let mut bytes = archive(ONE, &[]);
    let mut footer = bytes.split_off(bytes.len() - 22);
    let start = u32::from_le_bytes(footer[16..20].try_into().unwrap()) as usize;
    let directory = &bytes[start..];
    let mut oversized = footer.clone();
    oversized[12..16].copy_from_slice(&(17_u32 * 1024 * 1024).to_le_bytes());
    assert!(matches!(Book::open([bytes.as_slice(), &oversized].concat()), Err(Error::TooLarge)));

    // Each copy adds three raw entries but no new names to the ZIP index.
    let repeated = directory.repeat(5500);
    footer[8..10].copy_from_slice(&16_500_u16.to_le_bytes());
    footer[10..12].copy_from_slice(&16_500_u16.to_le_bytes());
    footer[12..16].copy_from_slice(&(repeated.len() as u32).to_le_bytes());
    assert!(matches!(Book::open([&bytes[..start], &repeated, &footer].concat()), Err(Error::TooLarge)));
}

#[test]
fn zip64_directory() {
    let mut zip = ZipWriter::new_append(Cursor::new(archive(ONE, &[]))).unwrap();
    zip.set_raw_zip64_extensible_data_sector(Box::new([0; 8]));
    let mut bytes = zip.finish().unwrap().into_inner();
    assert!(Book::open(bytes.clone()).is_ok());
    let record = bytes.windows(4).rposition(|w| w == b"PK\x06\x06").unwrap();
    for at in [record + 24, record + 32] {
        bytes[at..at + 8].copy_from_slice(&20_000_u64.to_le_bytes());
    }
    assert!(matches!(Book::open(bytes), Err(Error::TooLarge)));
}

#[test]
fn unsupported_books() {
    let encrypted = r#"<encryption><EncryptedData><EncryptionMethod Algorithm="urn:encrypted"/></EncryptedData></encryption>"#;
    assert!(matches!(Book::open(archive(ONE, &[("META-INF/encryption.xml", encrypted)])), Err(Error::Protected)));
    let fonts = encrypted.replace("urn:encrypted", "http://www.idpf.org/2008/embedding");
    open(ONE, &[("META-INF/encryption.xml", &fonts), ("OPS/text/one.xhtml", "<p>OK</p>")]);
    let fixed = PACKAGE.replace("</metadata>", r#"<meta property="rendition:layout">pre-paginated</meta></metadata>"#);
    assert!(matches!(Book::open(archive(&fixed, &[])), Err(Error::FixedLayout)));
}

#[test]
fn malformed_chapter() {
    for xml in ["<p>broken", r#"<!DOCTYPE html [<!ENTITY x SYSTEM "file:///secret">]><p>&x;</p>"#] {
        let ch = single(xml);
        assert_eq!(ch.blocks.len(), 1);
        assert_eq!(ch.blocks[0].kind, BlockKind::Paragraph);
        assert!(ch.text.contains("could not be read"));
    }
}

#[test]
fn chapter_limits() {
    let allowed = format!("{}text{}", "<div>".repeat(256), "</div>".repeat(256));
    assert_eq!(single(&allowed).text, "text");
    let deep = format!("{}text{}", "<div>".repeat(257), "</div>".repeat(257));
    assert!(single(&deep).text.contains("could not be read"));
    let large = "x".repeat(16 * 1024 * 1024 + 1);
    assert!(matches!(Book::open(archive(ONE, &[("OPS/text/one.xhtml", &large)])), Err(Error::TooLarge)));
}

#[test]
fn expanded_search() {
    let book = open(ONE, &[("OPS/text/one.xhtml", "<p>👓 Straße, STRAẞE</p>")]);
    assert_eq!(book.search("STRASSE", 5), [Match { chapter: 0, range: 2..8 }, Match { chapter: 0, range: 10..16 }]);
    assert_eq!(book.search("s", 5), [Match { chapter: 0, range: 2..3 }, Match { chapter: 0, range: 10..11 }]);
    let book = open(ONE, &[("OPS/text/one.xhtml", "<p>sß ssß</p>")]);
    assert_eq!(
        book.search("ss", 5),
        [Match { chapter: 0, range: 1..2 }, Match { chapter: 0, range: 3..5 }, Match { chapter: 0, range: 5..6 }]
    );
    assert_eq!(book.search("sss", 5), [Match { chapter: 0, range: 0..2 }, Match { chapter: 0, range: 4..6 }]);
}

#[test]
fn repeated_spine() {
    let item = r#"<itemref idref="a"/>"#;
    let opf = ONE.replace(item, &item.repeat(10));
    let book = Book::open(archive(&opf, &[("OPS/text/one.xhtml", r#"<p id="start">Text</p>"#)])).unwrap();
    let first = book.chapter(0).unwrap();
    check(&first);
    for i in 1..10 {
        let chapter = book.chapter(i).unwrap();
        assert!(Arc::ptr_eq(&first, &chapter));
        assert_eq!(book.resolve(i, "#start"), Some((i, 0)));
    }
    assert_eq!(book.search("Text", 10)[9], Match { chapter: 9, range: 0..4 });
    assert!(matches!(book.chapter(10), Err(Error::Invalid(_))));
}

#[test]
fn cache_eviction() {
    let mut manifest = String::new();
    let mut spine = String::new();
    let paths: Vec<_> = (0..9).map(|i| format!("OPS/books/{i}.xhtml")).collect();
    for i in 0..paths.len() {
        manifest.push_str(&format!(r#"<item id="p{i}" href="{i}.xhtml"/>"#));
        spine.push_str(&format!(r#"<itemref idref="p{i}"/>"#));
    }
    let opf = format!("<package><manifest>{manifest}</manifest><spine>{spine}</spine></package>");
    let files: Vec<_> = paths.iter().map(|path| (path.as_str(), "<p>Text</p>")).collect();
    let book = open(&opf, &files);
    let first = book.chapter(0).unwrap();
    for i in 1..paths.len() {
        book.chapter(i).unwrap();
    }
    assert!(!Arc::ptr_eq(&first, &book.chapter(0).unwrap()));
}

#[test]
fn repeated_fragments() {
    let links = r#"<li><a href="text/one.xhtml#start">Start</a></li><li><a href="text/./one.xhtml#end">End</a></li>"#.repeat(300);
    let nav = format!(r#"<nav type="toc"><ol>{links}</ol></nav>"#);
    let chapter = format!(r#"<div><!--{}--><p id="start">A</p><p id="end">B</p></div>"#, "x".repeat(1024 * 1024));
    let book = Book::open(archive(PACKAGE, &[("OPS/nav.xhtml", &nav), ("OPS/text/one.xhtml", &chapter)])).unwrap();
    let items = &book.info().contents;
    assert_eq!(items.len(), 600);
    assert_eq!((items[598].offset, items[599].offset), (0, 2));
}

#[test]
fn search_budget() {
    let item = r#"<itemref idref="a"/>"#;
    let opf = ONE.replace(item, &item.repeat(513));
    let text = format!("<p>hit<!--{}--></p>", "x".repeat(1024 * 1024));
    let book = open(&opf, &[("OPS/text/one.xhtml", &text)]);
    let hits = book.search("hit", 513);
    assert_eq!(hits.len(), 512 * 1024 * 1024 / text.len());
    assert_eq!(book.search("hit", 1), [Match { chapter: 0, range: 0..3 }]);
}

#[test]
fn resource_limit() {
    let large = "x".repeat(32 * 1024 * 1024 + 1);
    let book = open(ONE, &[("OPS/text/one.xhtml", r#"<img src="large.png"/>"#), ("OPS/text/large.png", &large)]);
    assert!(book.resource(0, "large.png").is_none());
}

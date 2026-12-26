/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/* === Imports === */

use pdf_writer::{Name, Pdf, Rect, Ref, Str};

use super::*;

/* === Fixtures === */

fn fixture(stream: &[u8], rotation: i32) -> Document {
    let id = Ref::new;
    let mut pdf = Pdf::new();
    {
        let mut root = pdf.catalog(id(1));
        root.pages(id(2)).pair(Name(b"Metadata"), id(13)).pair(Name(b"Outlines"), id(8));
        root.insert(Name(b"PageLabels")).dict().insert(Name(b"Kids")).array().item(id(7));
        root.insert(Name(b"Names")).dict().insert(Name(b"Dests")).dict().insert(Name(b"Kids")).array().item(id(10));
        root.insert(Name(b"Dests")).dict().insert(Name(b"legacy")).array().item(id(3)).item(Name(b"FitH")).item(170);
    }
    pdf.stream(id(13), br#"<dc:title xmlns:dc="http://purl.org/dc/elements/1.1/">A &amp; B</dc:title>"#)
        .pair(Name(b"Type"), Name(b"Metadata"))
        .pair(Name(b"Subtype"), Name(b"XML"));
    pdf.pages(id(2)).kids([id(3), id(11)]).count(2);
    for i in [3, 11] {
        let mut page = pdf.page(id(i));
        page.parent(id(2)).media_box(Rect::new(0., 0., 320., 220.)).crop_box(Rect::new(10., 10., 310., 210.)).contents(id(4));
        page.pair(Name(b"Rotate"), rotation);
        page.resources().fonts().pair(Name(b"F"), id(5));
    }
    pdf.stream(id(4), stream);
    pdf.type1_font(id(5)).base_font(Name(b"Helvetica")).pair(Name(b"Encoding"), Name(b"WinAnsiEncoding")).pair(Name(b"ToUnicode"), id(6));
    pdf.stream(
        id(6),
        br#"/CIDInit /ProcSet findresource begin
12 dict begin begincmap
/CMapName /Fixture def /CMapType 2 def
1 begincodespacerange <00> <FF> endcodespacerange
1 beginbfrange <20> <7A> <0020> endbfrange
6 beginbfchar
<7B> <006600660069>
<7C> <00AD>
<7D> <00E9>
<7E> <05D0>
<7F> <05D1>
<80> <05D2>
endbfchar
endcmap end end"#,
    );
    {
        let mut tree = pdf.indirect(id(7)).dict();
        let mut nums = tree.insert(Name(b"Nums")).array();
        nums.item(0).push().dict().pair(Name(b"S"), Name(b"r")).pair(Name(b"St"), 4);
        nums.item(1).push().dict().pair(Name(b"S"), Name(b"A")).pair(Name(b"P"), Str(b"App ")).pair(Name(b"St"), 28);
    }
    pdf.indirect(id(8)).dict().pair(Name(b"First"), id(9));
    pdf.indirect(id(9))
        .dict()
        .pair(Name(b"Title"), Str(b"Intro"))
        .pair(Name(b"Dest"), Str(b"intro"))
        .pair(Name(b"First"), id(12))
        .pair(Name(b"Next"), id(9));
    pdf.indirect(id(10))
        .dict()
        .insert(Name(b"Names"))
        .array()
        .item(Str(b"intro"))
        .push()
        .dict()
        .insert(Name(b"D"))
        .array()
        .item(id(11))
        .item(Name(b"XYZ"))
        .item(30)
        .item(180)
        .item(1);
    pdf.indirect(id(12))
        .dict()
        .pair(Name(b"Title"), Str(b"Child"))
        .insert(Name(b"A"))
        .dict()
        .pair(Name(b"S"), Name(b"GoTo"))
        .pair(Name(b"D"), Name(b"legacy"));
    Document::open(pdf.finish()).unwrap()
}

/* === Tests === */

#[test]
fn translated_window_is_bgra_and_padded_white() {
    let doc = fixture(b"1 0 0 rg 280 0 40 40 re f", 0);
    let window = Window { x: 590, y: 390, width: 20, height: 18 };
    let cancel = Arc::new(AtomicU64::new(7));
    assert_eq!(doc.render(0, 2., window, &cancel, 6).unwrap_err(), Error::Cancelled);
    let raster = doc.render(0, 2., window, &cancel, 7).unwrap();
    assert_eq!((raster.width, raster.height, raster.pixels.len()), (20, 18, 1440));
    assert_eq!(&raster.pixels[..4], &[0, 0, 255, 255]);
    assert_eq!(&raster.pixels[48..52], &[255; 4]);
    assert_eq!(&raster.pixels[960..964], &[255; 4]);
}

#[test]
fn catalog_and_cycles() {
    let doc = fixture(b"", 0);
    assert_eq!(doc.info().title.as_deref(), Some("A & B"));
    assert_eq!(doc.info().labels, [Some("iv".to_owned()), Some("App BB".to_owned())]);
    assert_eq!(doc.info().outline.len(), 1);
    let intro = &doc.info().outline[0];
    assert_eq!(intro.title, "Intro");
    assert_eq!((intro.page, intro.top), (Some(1), Some(30.)));
    assert_eq!(intro.children[0].top, Some(40.));
}

#[test]
fn selection_and_columns() {
    let doc = fixture(b"BT /F 12 Tf 30 180 Td (First word) Tj 150 0 Td (Third) Tj -150 -18 Td (Second) Tj 150 0 Td (Fourth) Tj ET", 0);
    let p = doc.text(0).unwrap();
    assert!(Arc::ptr_eq(&p, &doc.clone().text(0).unwrap()));
    assert_eq!(p.text, "First word\nSecond\nThird\nFourth");
    assert_eq!(p.hit(Point { x: 22., y: 26. }), Some(0));
    assert_eq!(p.hit(Point { x: 22., y: 100. }), None);
    assert_eq!(p.word(7), 6..10);
    assert_eq!(p.line(7), 0..10);
    assert_eq!(p.range(15, 6), 6..16);
    assert_eq!(p.quote(6..16), "word Second");
    assert_eq!(p.quads(6..16).len(), 2);
}

#[test]
fn ligature_search_and_soft_break() {
    let doc = fixture(b"BT /F 12 Tf 30 180 Td (o{ce caf}) Tj 0 -18 Td (dis|) Tj 0 -18 Td (play) Tj ET", 0);
    let p = doc.text(0).unwrap();
    assert_eq!(p.text, "office café\ndis\u{ad}\nplay");
    assert_eq!(p.spans[1], 1..4);
    assert_eq!(p.context(1..2, 2), ("o".into(), "ce".into()));
    assert_eq!(p.quote(0..p.glyphs.len()), "office café display");
    let found = doc.search("CAFE   display", 1).unwrap();
    assert_eq!(found, [Match { page: 0, glyphs: 5..17 }]);
    assert_eq!(doc.search("ffi", 3).unwrap().len(), 2);
}

#[test]
fn quotes_join_lines_with_one_space() {
    let doc = fixture(b"BT /F 12 Tf 30 180 Td (First words  ) Tj 0 -18 Td (  second line) Tj ET", 0);
    let p = doc.text(0).unwrap();
    assert!(p.text.contains(" \n"), "the page's own text keeps the spaces around a line break: {:?}", p.text);
    assert_eq!(p.quote(0..p.glyphs.len()), "First words second line");
}

#[test]
fn rotation_moves_text_and_destination_together() {
    let doc = fixture(b"BT /F 12 Tf 30 180 Td (Hello) Tj ET", 90);
    assert_eq!(doc.info().pages[0], PageSize { width: 200., height: 300. });
    assert_eq!(doc.info().outline[0].top, Some(20.));
    let p = doc.text(0).unwrap();
    assert_eq!(p.text, "Hello");
    assert_eq!(p.hit(Point { x: 174., y: 22. }), Some(0));
    let quad = p.quads(0..5)[0].0;
    assert!(quad[1].y > quad[0].y);
}

#[test]
fn rtl_cells_are_in_logical_order() {
    let doc = fixture(b"BT /F 12 Tf 30 180 Td <807F7E> Tj ET", 0);
    assert_eq!(doc.text(0).unwrap().text, "אבג");
}

#[test]
fn failed_jobs_do_not_close_the_worker() {
    assert!(matches!(Document::open(b"garbage".to_vec()), Err(Error::Invalid)));
    let doc = fixture(b"", 0);
    assert_eq!(doc.call::<()>(|_| panic!("job failure")), Err(Error::Panicked));
    assert_eq!(doc.text(2).unwrap_err(), Error::Page(2));
    assert!(doc.text(0).unwrap().text.is_empty());
}

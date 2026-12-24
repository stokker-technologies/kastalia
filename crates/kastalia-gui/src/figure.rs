/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Saving one drawing, diagram or annotated image block as a PNG, SVG or PDF file. The commands sit in the block's
// right-click menu, in the Export menu of its toolbar (open drawing, whiteboard, diagram in full
// screen) and in the command palette's Block commands, never in the menu bar; the palette's act on
// the diagram in full screen, the open drawing, or the drawing or diagram block being edited or selected.
//
// A figure saves as it shows: in the current theme, on its background. The PNG is drawn at twice
// its size so it stays sharp, the SVG is the vector picture itself (a drawing's pictures embedded),
// and the PDF is one page the size of the picture, typeset by `kastalia-export`. Reading the block
// and its pictures runs here; drawing and writing the file run in the background.
//
// A figure, a diagram, a drawing or an image, also sits left, centred or right across its column.
// The block's `align` property holds that as a Typst alignment (see `kastalia_domain::layout`),
// by default centred for a diagram or drawing and left for an image, so PDF export places it the
// same way. The Align tool on its hover toolbar and its editing toolbar sets it; a gallery of images
// is placed as one, by its first block.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

// Third Party Imports
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::drawing::{colour_of, rgb};
use crate::fenced::D2;
use crate::system;
use crate::theme::Palette;
use kastalia_domain::NodeId;
use kastalia_domain::file_block;
use kastalia_domain::layout::{self, Align};
use kastalia_domain::markup::fence;
use kastalia_export::{Exporter, Standard};
use kastalia_ink::{Colour, Drawing};

/* === Constants === */

/// How much larger a saved PNG is than the figure on screen.
const PNG_SCALE: f32 = 2.;

/* === Macros === */

gpui_kit::actions!(kastalia, [ExportFigurePng, ExportFigureSvg, ExportFigurePdf]);

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/// The file a figure is saved as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FigureFormat {
    Png,
    Svg,
    Pdf,
}

/// What a figure is drawn from, read from its block.
enum Figure {
    /// A diagram's SVG, as drawn for the current theme.
    Diagram(Arc<str>),

    /// A drawing and the bytes of its pictures by hash.
    Drawing(Drawing, HashMap<String, Vec<u8>>),

    /// An annotated image: its annotations over it, its bytes by hash, and the paper behind them.
    Image(Drawing, HashMap<String, Vec<u8>>, Option<[u8; 3]>),
}

/* === Traits === */

/* === Implementations === */

impl FigureFormat {
    pub const ALL: [Self; 3] = [Self::Png, Self::Svg, Self::Pdf];

    fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Svg => "svg",
            Self::Pdf => "pdf",
        }
    }

    /// The menu item that saves in this format.
    pub fn title(self) -> &'static str {
        match self {
            Self::Png => "Export as PNG…",
            Self::Svg => "Export as SVG…",
            Self::Pdf => "Export as PDF…",
        }
    }
}

impl Figure {
    fn noun(&self) -> &'static str {
        match self {
            Self::Diagram(_) => "diagram",
            Self::Drawing(..) => "drawing",
            Self::Image(..) => "image",
        }
    }

    /// The file's bytes in `format`, in `palette`'s colours.
    fn render(&self, format: FigureFormat, palette: &Palette) -> Result<Vec<u8>, String> {
        let svg = match self {
            Self::Diagram(svg) => match format {
                FigureFormat::Png => return kastalia_diagram::png(svg, PNG_SCALE).map_err(|error| error.to_string()),
                FigureFormat::Svg => return Ok(svg.as_bytes().to_vec()),
                // The PDF Brings No Fonts for the Diagram's Text, So Its Text Becomes Outlines.
                FigureFormat::Pdf => kastalia_diagram::outlined(svg).map_err(|error| error.to_string())?.0,
            },
            Self::Drawing(drawing, pictures) => {
                let colour = |colour| rgb(colour_of(colour, palette));
                let background = Some(rgb(palette.ground));
                let picture = |hash: &str| pictures.get(hash).cloned();
                if format == FigureFormat::Png {
                    return kastalia_ink::png(drawing, PNG_SCALE, colour, background, picture)
                        .ok_or_else(|| "The drawing could not be drawn.".to_owned());
                }
                kastalia_ink::svg_document(drawing, colour, background, picture)
            }
            // An Image Saves at Its Own Size, and Its Annotations in Colours No Theme Changes.
            Self::Image(drawing, pictures, paper) => {
                let picture = |hash: &str| pictures.get(hash).cloned();
                if format == FigureFormat::Png {
                    return kastalia_ink::png(drawing, 1., Colour::light, *paper, picture)
                        .ok_or_else(|| "The image could not be drawn.".to_owned());
                }
                kastalia_ink::svg_document(drawing, Colour::light, *paper, picture)
            }
        };
        match format {
            FigureFormat::Svg => Ok(svg.into_bytes()),
            _ => Exporter::new().figure(&svg, Standard::Pdf).map_err(|error| error.to_string()),
        }
    }
}

impl Outliner {
    /// Saves the drawing or diagram an export command acts on: the diagram in full screen, the open
    /// drawing, or the one block being edited or selected.
    pub(crate) fn export_current_figure(&mut self, format: FigureFormat, window: &mut Window, cx: &mut Context<Self>) {
        match self.figure_target() {
            Some(block) => self.export_figure(block, None, format, window, cx),
            None => {
                self.inform("Select a drawing, diagram or annotated image to export it.");
                cx.notify();
            }
        }
    }

    /// Saves the figure an export command acts on to `path`, without asking where.
    #[cfg(test)]
    pub(crate) fn save_current_figure(&mut self, format: FigureFormat, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let block = self.figure_target().expect("a figure to export");
        let figure = self.read_figure(block, None).expect("a drawn figure");
        self.save_figure(figure, format, path, window, cx);
    }

    /// Asks where to save the drawing or diagram `block`, or its annotated image `image`, as `format`,
    /// then saves it there.
    pub(crate) fn export_figure(
        &mut self, block: NodeId, image: Option<&str>, format: FigureFormat, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(figure) = self.read_figure(block, image) else {
            self.status = Some("The diagram is not drawn yet.".into());
            return cx.notify();
        };
        let title = self.workspace.read(|graph| graph.page_of(block).map(|page| graph.short_title(page))).unwrap_or_default();
        let name = file_name(&title, figure.noun(), format);
        // A Driven App Has No One to Answer the Save Dialog, So `KASTALIA_DRIVER_SAVE` Names the File.
        #[cfg(feature = "driver")]
        if let Some(path) = std::env::var_os("KASTALIA_DRIVER_SAVE").map(PathBuf::from) {
            return self.save_figure(figure, format, path, window, cx);
        }
        let chosen = cx.prompt_for_new_path(&system::downloads(), Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else { return };
            this.update_in(cx, |this, window, cx| this.save_figure(figure, format, path, window, cx)).ok();
        })
        .detach();
    }

    /// The block an export command acts on: the diagram in full screen, the open drawing, or the
    /// one drawing or diagram block being edited or selected.
    fn figure_target(&self) -> Option<NodeId> {
        let selected = self.selected();
        let candidates = [
            self.diagram_board.as_ref().map(|board| board.block),
            self.sketch.as_ref().map(|sketch| sketch.block),
            self.editing,
            (selected.len() == 1).then(|| selected[0]),
        ];
        candidates.into_iter().flatten().find(|&block| self.figure_body(block, None).is_some())
    }

    /// The figure of the drawing or diagram `block`, or its annotated image `image`; `None` when it is
    /// none of them, or a diagram not drawn yet.
    fn read_figure(&self, block: NodeId, image: Option<&str>) -> Option<Figure> {
        let (language, body, hash) = self.figure_body(block, image)?;
        if language == D2 {
            return Some(Figure::Diagram(self.diagrams.ready(&body)?.svg));
        }
        let blobs = self.workspace.blobs();
        if let Some(hash) = hash {
            let bytes = blobs.get(&hash).ok()?;
            let annotations = Drawing::overlay(&body)?;
            return Some(Figure::Image(annotations.over(&hash), HashMap::from([(hash, bytes)]), annotations.paper()));
        }
        let drawing = Drawing::parse(&body);
        let pictures = drawing.pictures().filter_map(|picture| Some((picture.hash.clone(), blobs.get(&picture.hash).ok()?))).collect();
        Some(Figure::Drawing(drawing, pictures))
    }

    /// The language and body of `block` when it is a drawing or a diagram, or the annotations and the
    /// hash of its annotated image `image`, the first one when `None`.
    fn figure_body(&self, block: NodeId, image: Option<&str>) -> Option<(String, String, Option<String>)> {
        self.workspace.read(|graph| {
            let node = graph.node(block)?;
            let annotated = file_block::spans(&file_block::text(node))
                .into_iter()
                .map(|(_, held)| held)
                .filter(|held| image.is_none_or(|image| image == held.file.hash))
                .find_map(|held| Some((held.drawing?, held.file.hash)));
            if let Some((annotations, hash)) = annotated {
                return Some((file_block::LANGUAGE.to_owned(), annotations, Some(hash)));
            }
            let fence = fence(&node.content)?;
            [D2, kastalia_ink::LANGUAGE].contains(&fence.language).then(|| (fence.language.to_owned(), fence.body.to_owned(), None))
        })
    }

    /// Draws `figure` as `format` and writes it to `path`, both in the background.
    fn save_figure(&mut self, figure: Figure, format: FigureFormat, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let palette = self.palette;
        let noun = figure.noun();
        let target = path.clone();
        let saved = cx.background_spawn(async move {
            let bytes = figure.render(format, &palette)?;
            std::fs::write(&target, bytes).map_err(|error| error.to_string())
        });
        cx.spawn_in(window, async move |this, cx| {
            let saved = saved.await;
            this.update(cx, |this, cx| {
                match saved {
                    Ok(()) => this.inform(format!("Exported the {noun} to {}.", path.display())),
                    Err(error) => this.status = Some(format!("Could not export the {noun}: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The Export button of a figure's toolbar, with a menu of the formats for `block`.
    /// Where the figure `block` sits across its column.
    pub(crate) fn figure_align(&self, block: NodeId) -> Align {
        self.workspace.read(|graph| graph.node(block).map(layout::align)).unwrap_or_default()
    }

    /// Places the figure `block` at `align`, as one edit that undo takes back.
    pub(crate) fn set_figure_align(&mut self, block: NodeId, align: Align, cx: &mut Context<Self>) {
        if self.figure_align(block) == align {
            return;
        }
        let result = self.workspace.apply(layout::set_align(block, align));
        self.report(result);
        cx.notify();
    }

    /// The Align tool of a figure's toolbars: its icon shows where the figure `block` sits, and its
    /// menu places it.
    pub(crate) fn figure_align_button(&self, block: NodeId, cx: &mut Context<Self>) -> AnyElement {
        let (outliner, current) = (cx.entity().downgrade(), self.figure_align(block));
        crate::components::menu_tool(
            "align-figure",
            align_icon(current),
            "Align",
            move |menu, _, _| align_menu(menu, block, current, outliner.clone()),
            cx,
        )
    }

    pub(crate) fn figure_export_button(&self, block: NodeId, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let outliner = cx.entity().downgrade();
        crate::components::menu_tool(
            "export-figure",
            "download",
            "Export",
            move |menu, _, _| figure_menu(menu, block, None, outliner.clone()),
            cx,
        )
    }
}

/* === Public Functions === */

/// Adds the export commands for the figure `block`, or its annotated image `image`, to `menu`.
pub fn figure_menu(mut menu: PopupMenu, block: NodeId, image: Option<String>, outliner: WeakEntity<Outliner>) -> PopupMenu {
    for format in FigureFormat::ALL {
        let (outliner, image) = (outliner.clone(), image.clone());
        menu = menu.item(PopupMenuItem::new(format.title()).on_click(move |_, window, cx| {
            outliner.update(cx, |this, cx| this.export_figure(block, image.as_deref(), format, window, cx)).ok();
        }));
    }
    menu
}

/// Adds the three placements of the figure `block`, `current` checked, to `menu`.
pub fn align_menu(mut menu: PopupMenu, block: NodeId, current: Align, outliner: WeakEntity<Outliner>) -> PopupMenu {
    for align in Align::ALL {
        let outliner = outliner.clone();
        menu = menu.item(PopupMenuItem::new(align_title(align)).checked(current == align).on_click(move |_, _, cx| {
            outliner.update(cx, |this, cx| this.set_figure_align(block, align, cx)).ok();
        }));
    }
    menu
}

/// Lays `row`'s content out across it at `align`; the content should cap its own width.
pub fn justify<E: Styled>(row: E, align: Align) -> E {
    match align {
        Align::Left => row.justify_start(),
        Align::Center => row.justify_center(),
        Align::Right => row.justify_end(),
    }
}

/// Holds `tools` centred over a figure `width` pixels wide that sits at `align` across the row, which
/// is as wide as the column. Over a figure narrower than the tools, they keep their size and stay in
/// the column.
pub fn over(width: f32, align: Align, tools: impl IntoElement) -> Div {
    // The Empty Child Makes the Box as Wide as the Figure, and Wider Tools Widen It up to the Column.
    let figure = div().w(px(width)).max_w_full();
    justify(div().flex(), align).child(div().flex().flex_col().items_center().min_w_0().child(figure).child(tools))
}

/* === Private Functions === */

/// The menu title of a placement.
fn align_title(align: Align) -> &'static str {
    match align {
        Align::Left => "Align Left",
        Align::Center => "Align Center",
        Align::Right => "Align Right",
    }
}

/// The icon of a placement: the figure's box against the edge it sits by, or the middle.
fn align_icon(align: Align) -> &'static str {
    match align {
        Align::Left => "align-horizontal-justify-start",
        Align::Center => "align-horizontal-justify-center",
        Align::Right => "align-horizontal-justify-end",
    }
}

/// The file a figure of the page titled `title` is offered as, such as `Stations Diagram.png`.
fn file_name(title: &str, noun: &str, format: FigureFormat) -> String {
    let what = match noun {
        "diagram" => "Diagram",
        "image" => "Image",
        _ => "Drawing",
    };
    let stem = crate::export::file_stem(title);
    format!("{stem} {what}.{}", format.extension())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn figures_are_offered_under_their_page_title() {
        assert_eq!(file_name("Parnassus Stations", "diagram", FigureFormat::Png), "Parnassus Stations Diagram.png");
        assert_eq!(file_name("a/b", "drawing", FigureFormat::Pdf), "a-b Drawing.pdf");
        assert_eq!(file_name("", "drawing", FigureFormat::Svg), "Page Drawing.svg");
    }

    #[::core::prelude::v1::test]
    fn drawings_save_in_every_format() {
        let drawing = Drawing::parse("size 200 100\npen red 4 10,10 190,90");
        let figure = Figure::Drawing(drawing, HashMap::new());
        let palette = Palette::light();
        let png = figure.render(FigureFormat::Png, &palette).unwrap();
        assert_eq!(image::load_from_memory(&png).unwrap().width(), 400, "PNGs are twice the size");
        let svg = String::from_utf8(figure.render(FigureFormat::Svg, &palette).unwrap()).unwrap();
        assert!(svg.starts_with("<svg") && svg.contains("<path"));
        // A PDF Is Compiled by the App's Own Executable as a Worker, Which the Test Binary Is Not.
        assert!(figure.render(FigureFormat::Pdf, &palette).unwrap_err().contains("worker"));
    }
}

/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Files in the outline. Every file is a block of its own (see `kastalia_domain::file_block`),
// shown as a tile with its name and size below any image. Adjacent sibling files without children
// form a gallery that fills across first. Each audio player breaks the gallery and takes a row
// of its own, with controls above the file caption. A click on a file's name opens it with the system's
// default app, a right-click offers Open, Download, Edit Name and Caption, Indent, Outdent and
// Delete, and the cross deletes the block. A click elsewhere on a file block's tile selects the
// block, so the block keys work on it, and dragging the tile moves the block like its bullet would.
// A lone file block shows its bullet; a caption shows under its picture.
// A file block that cannot be shown, such as one whose bytes are not on this device, is drawn as
// a block of its own with an error card under it. File rows a block holds without being a file
// block, from before files were blocks or from the graph service, show as tiles under the block.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

// Third Party Imports
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, key};
use crate::components::{HoverTools, INDENT, Masonry, TEXT_OFFSET, Tile, ToolButton, h_stack, icon, indent_guides, v_stack};
use crate::drawing::paint_annotations;
use crate::figure::figure_menu;
use crate::problem::{Fix, Problem};
use crate::theme::{mono_family, ui, zoom};
use kastalia_domain::layout::Align;
use kastalia_domain::{File, NodeId, file_block};

/* === Constants === */

/// The narrowest a file tile gets before the masonry drops a column.
const TILE_MIN_WIDTH: f32 = 200.;
/// The widest a file tile gets, so a lone image keeps a readable size.
const TILE_MAX_WIDTH: f32 = 480.;
/// The space between file tiles, across and down.
const TILE_GAP: f32 = 12.;
/// How tall an image is shown at most; taller ones are scaled to fit.
const IMAGE_MAX_HEIGHT: f32 = 420.;
/// The height of a file's name row: one line of 13 px text and its padding.
const CAPTION_HEIGHT: f32 = 33.;
/// The height of a file block's caption line under its picture.
const CAPTION_LINE: f32 = 26.;

/* === Macros === */

/* === Type Aliases === */

/// Where files are shown: the embed they are drawn in, if any, and the block that leads them.
type ShownAt = (Option<NodeId>, NodeId);

/* === Structs === */

/// The files of the blocks shown: the width each masonry had when last laid out, by where it is
/// shown, and the pixel size of each image, read from its header once per blob.
#[derive(Default)]
pub struct Attachments {
    widths: RefCell<HashMap<ShownAt, Rc<Cell<f32>>>>,
    sizes: RefCell<HashMap<String, Option<(u32, u32)>>>,
}

/// The Name and Caption dialog's fields and the file block they describe.
pub struct FileDetails {
    pub block: NodeId,
    pub name: Entity<InputState>,
    pub caption: Entity<InputState>,
}

/* === Enums === */

/// What holds a shown file, and so what removing it does.
#[derive(Clone, Copy, Debug)]
enum Holder {
    /// A file block: removing the file deletes the block.
    Block(NodeId),

    /// A file row on a block that is not a file block: removing it detaches the row.
    Row(NodeId),
}

/* === Traits === */

/* === Implementations === */

impl Holder {
    /// The file block, when one holds the file.
    fn block(self) -> Option<NodeId> {
        match self {
            Self::Block(block) => Some(block),
            Self::Row(_) => None,
        }
    }
}

impl Attachments {
    /// Where the masonry led by `block` and shown in the embed `host` keeps its laid-out width.
    pub fn width(&self, host: Option<NodeId>, block: NodeId) -> Rc<Cell<f32>> {
        self.widths.borrow_mut().entry((host, block)).or_default().clone()
    }

    /// The width and height in pixels of the image stored at `path`, read from its header once
    /// per blob; `None` when it does not read.
    pub fn image_size(&self, hash: &str, path: &Path) -> Option<(u32, u32)> {
        if let Some(size) = self.sizes.borrow().get(hash) {
            return *size;
        }
        // Blobs Are Stored Without an Extension, So the Format Is Read From the Header.
        let size = std::fs::File::open(path).ok().and_then(|file| kastalia_ink::picture_size(std::io::BufReader::new(file)));
        self.sizes.borrow_mut().insert(hash.to_owned(), size);
        size
    }
}

impl Outliner {
    /// The rows of an outline, each a block `depth` levels deep, as shown in the embeds `hosts`:
    /// file blocks side by side with no children are drawn together as one gallery, the rest as
    /// blocks.
    pub(crate) fn render_rows(&self, rows: Vec<(NodeId, usize)>, hosts: &[NodeId], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let host = hosts.last().copied();
        let mut out = Vec::new();
        let mut at = 0;
        while at < rows.len() {
            let (id, depth) = rows[at];
            // A Layout Block Takes Its Subtree Along, to Draw Its Children Side by Side.
            if let Some(layout) = self.layout_of(id) {
                let end = rows[at + 1..].iter().position(|(_, level)| *level <= depth).map_or(rows.len(), |offset| at + 1 + offset);
                out.push(self.render_layout(id, depth, layout, &rows[at + 1..end], hosts, cx));
                at = end;
                continue;
            }
            if self.gallery_file(id, host, cx).is_none() {
                out.push(self.render_block_in(id, depth, hosts, cx));
                at += 1;
                continue;
            }
            // A Lone File Block Is Drawn as a Block, With Its Bullet to Drag, Menu and Indent Guides.
            let alone = rows.get(at + 1).is_none_or(|(next, level)| *level != depth || self.gallery_file(*next, host, cx).is_none());
            if alone {
                out.push(self.render_block_in(id, depth, hosts, cx));
                at += 1;
                continue;
            }
            let mut run = Vec::new();
            while let Some((block, file)) = rows
                .get(at)
                .filter(|(_, level)| *level == depth)
                .and_then(|(block, _)| Some((*block, self.gallery_file(*block, host, cx)?)))
            {
                run.push((block, file));
                at += 1;
            }
            out.push(self.render_gallery(run, depth, host, cx));
        }
        out
    }

    /// The file a block shows in a gallery: a file block with no children, not being edited, whose
    /// file can be shown. Any other block is drawn as a block.
    fn gallery_file(&self, id: NodeId, host: Option<NodeId>, cx: &mut Context<Self>) -> Option<File> {
        if self.editing == Some(id) && self.edit_host == host {
            return None;
        }
        let file = self.workspace.read(|graph| {
            let node = graph.node(id).filter(|node| node.children.is_empty())?;
            file_block::file_of(node).cloned()
        })?;
        (!crate::media::audio(&file) && self.file_problem(Some(&file), cx).is_none()).then_some(file)
    }

    /// File blocks side by side, `depth` levels deep, as one masonry, indented like their text.
    fn render_gallery(&self, run: Vec<(NodeId, File)>, depth: usize, host: Option<NodeId>, cx: &mut Context<Self>) -> AnyElement {
        let palette = self.palette;
        let lead = run[0].0;
        // A Gallery Is Placed as One, by Its First Block.
        let tiles = run.into_iter().map(|(block, file)| self.file_tile(Holder::Block(block), file, Some(lead), cx)).collect();
        div()
            .id(("gallery", key(lead)))
            .test_support()
            .relative()
            .w_full()
            .pl(px(depth as f32 * INDENT + TEXT_OFFSET))
            .children(indent_guides(depth, &palette))
            .child(self.file_masonry(host, lead, tiles, self.figure_align(lead), cx))
            .into_any_element()
    }

    /// A file block drawn as a block, such as one with children: its file as a lone tile.
    pub(crate) fn render_file_block(&self, id: NodeId, host: Option<NodeId>, cx: &mut Context<Self>) -> AnyElement {
        let file = self.workspace.read(|graph| graph.node(id).and_then(file_block::file_of).cloned());
        match file.filter(|file| self.file_problem(Some(file), cx).is_none()) {
            Some(file) => {
                if crate::media::audio(&file) {
                    let caption = self.file_name(Holder::Block(id), &file, true, cx).into_any_element();
                    return self.audio_tile(id, file, caption, cx);
                }
                let tile = self.file_tile(Holder::Block(id), file, Some(id), cx);
                self.file_masonry(host, id, vec![tile], self.figure_align(id), cx).into_any_element()
            }
            // The Error Card Under the Block Says What Is Wrong.
            None => div()
                .w_full()
                .text_size(ui(13.))
                .text_color(self.palette.faint)
                .child(h_stack().gap_2().child(icon("paperclip", self.palette.faint, 14.)).child("File"))
                .into_any_element(),
        }
    }

    /// File rows a block holds without being a file block, as tiles under it.
    pub(crate) fn render_files(&self, block: NodeId, host: Option<NodeId>, files: Vec<File>, cx: &mut Context<Self>) -> impl IntoElement {
        let tiles = files.into_iter().map(|file| self.file_tile(Holder::Row(block), file, None, cx)).collect();
        self.file_masonry(host, block, tiles, Align::Left, cx)
    }

    /// What keeps a file from being shown, or `None` when it shows. `None` for the file means the
    /// file block names no file it holds.
    pub(crate) fn file_problem(&self, file: Option<&File>, cx: &mut Context<Self>) -> Option<Problem> {
        let Some(file) = file else {
            return Some(
                Problem::new("This File Block Names No File")
                    .detail("Its text should be a file fence naming a blob it holds, as ```file, then source blob:<hash>.")
                    .step("Choose Edit Source to check the text against the fence above, or undo the edit that changed it.")
                    .step("Or delete the block and drop the file in again.")
                    .fix(Fix::EditSource),
            );
        };
        let Ok(path) = self.workspace.blobs().local_path(&file.hash) else {
            return Some(
                Problem::new("This File Is Not on This Device")
                    .detail(file.name.clone())
                    .step("If this graph syncs with a server, keep Kastalia open until the file downloads.")
                    .step("If the file was added on a device that never synced, sync from that device first.")
                    .step("Or delete the block and drop the file in again."),
            );
        };
        if shows_as_image(file) && self.attachments.image_size(&file.hash, &path).is_none() {
            return Some(
                Problem::new("This Image Cannot Be Shown")
                    .detail(format!("{} ({}) does not read as an image.", file.name, file.media_type()))
                    .step("Choose Open File to check it in another app.")
                    .step("If it opens there, save it as PNG, JPEG, GIF or WebP and drop that in instead.")
                    .fix(Fix::OpenFile),
            );
        }
        self.recording_problem(file, path, cx)
    }

    /// The tiles as a masonry led by `block`, placed at `align`, with space above and below it.
    fn file_masonry(&self, host: Option<NodeId>, block: NodeId, tiles: Vec<Tile>, align: Align, cx: &App) -> Div {
        let scale = zoom(cx);
        div().w_full().pt_2().pb_3().child(
            Masonry::new(
                ("files", key(block)),
                self.attachments.width(host, block),
                TILE_MIN_WIDTH * scale,
                TILE_MAX_WIDTH * scale,
                TILE_GAP * scale,
            )
            .align(align)
            .tiles(tiles),
        )
    }

    /// The name, size and file actions shared by tiles and the audio player.
    fn file_name(&self, holder: Holder, file: &File, available: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = self.palette;
        let id = file.id;
        let image = shows_as_image(file);
        let (opened, menu) = (file.clone(), file.clone());
        let outliner = cx.entity().downgrade();
        let editable = !self.reader;
        let annotated = holder.block().is_some_and(|block| self.annotations(block).is_some());
        let video = matches!(holder, Holder::Block(_)) && crate::media::video(file);
        let duration = video.then(|| self.media.read(cx).duration_label(file)).flatten();
        h_stack()
            .id(SharedString::from(format!("file-{id}")))
            .w_full()
            .gap_2()
            .px_2p5()
            .py_1p5()
            .text_size(ui(13.))
            .cursor_pointer()
            .hover(move |name| name.bg(palette.rule.opacity(0.5)))
            .child(icon(
                if image {
                    "image"
                } else if crate::media::audio(file) {
                    "music"
                } else if video {
                    "film"
                } else {
                    "paperclip"
                },
                palette.muted,
                14.,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if available { palette.ink } else { palette.faint })
                    .child(file.name.clone()),
            )
            .when_some(duration, |row, time| {
                row.child(div().font_family(mono_family()).text_size(ui(11.)).text_color(palette.muted).child(time))
            })
            .child(
                div().flex_shrink_0().font_family(mono_family()).text_size(ui(11.)).text_color(palette.faint).child(size_text(file.size)),
            )
            .when(!self.reader, |row| {
                row.child(
                    div()
                        .id("remove")
                        .flex_shrink_0()
                        .opacity(0.)
                        .group_hover("file", |cross| cross.opacity(1.))
                        .child(icon("x", palette.muted, 12.))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.remove_file(holder, id, window, cx);
                        })),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                // A PDF or a Book in a File Block Opens in the Reader Beside the Outline.
                match holder {
                    Holder::Block(block) if crate::pdf_view::readable(&opened) => {
                        this.open_reader(block, opened.clone(), window, cx);
                    }
                    _ => this.open_file(&opened, cx),
                }
            }))
            .context_menu(move |popup, _, _| file_menu(popup, &outliner, holder, &menu, editable, annotated))
    }

    /// One file as a tile: an image above its name, any other file as its name alone. An image's
    /// Align tool places the block `placed`, when it shows as a figure.
    fn file_tile(&self, holder: Holder, file: File, placed: Option<NodeId>, cx: &mut Context<Self>) -> Tile {
        let palette = self.palette;
        let scale = zoom(cx);
        let caption = CAPTION_HEIGHT * scale;
        let path = self.workspace.blobs().local_path(&file.hash).ok();
        let image = shows_as_image(&file);
        let id = file.id;
        let block = holder.block();
        let selected = block.is_some_and(|block| self.selected_now.contains(&block));
        let inked = block.filter(|_| image).and_then(|block| self.annotations(block));
        let annotated = inked.is_some();
        let (copied, image_menu) = (file.clone(), file.clone());
        let image_outliner = cx.entity().downgrade();
        let editable = !self.reader;
        let name = self.file_name(holder, &file, path.is_some(), cx);
        // What Is Shown, in Parts of the Image's Size: the Image, and the Space Around It Where Notes Are.
        let shown = inked.as_ref().map_or((0., 0., 1., 1.), |inked| {
            let (width, height) = (inked.drawing.width, inked.drawing.height);
            let (left, top, right, bottom) = inked.drawing.frame();
            (left / width, top / height, right / width, bottom / height)
        });
        let (across, down) = (shown.2 - shown.0, shown.3 - shown.1);
        // It Fills the Column Without Growing Past Its Own Width or a Screen's Height.
        let pixels = path.as_ref().filter(|_| image).and_then(|path| self.attachments.image_size(&file.hash, path));
        let fitted = move |column: f32| -> (f32, f32) {
            match pixels {
                Some((width, height)) => {
                    let (width, height) = (width.max(1) as f32 * across, height.max(1) as f32 * down);
                    let wide = column.min(width * scale);
                    let tall = wide * height / width;
                    // A Tall Image Is Narrowed With Its Height, So It Keeps Its Shape.
                    let most = IMAGE_MAX_HEIGHT * scale;
                    if tall > most { (most * width / height, most) } else { (wide, tall) }
                }
                None => (column, column * 0.75),
            }
        };
        let align_tool = placed.filter(|_| editable).map(|block| self.figure_align_button(block, cx));
        // Download Saves the Original File; an Annotated Image Also Exports as It Shows.
        let export = match block.filter(|_| annotated) {
            Some(block) => self.image_export_button(block, file.clone(), cx),
            None => {
                let downloaded = file.clone();
                ToolButton::new("download", "download")
                    .tooltip("Download")
                    .on_click(cx.listener(move |this, _, _, cx| this.download_file(&downloaded, cx)))
                    .into_any_element()
            }
        };
        let annotate = block.filter(|_| !self.read_only()).map(|block| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
                cx.stop_propagation();
                this.annotate_image(block, window, cx);
            })
        });
        let picture = path.filter(|_| image && pixels.is_some()).map(|path| {
            let expanded = copied.clone();
            let copy = cx.listener(move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.copy_image(block, &copied, cx);
            });
            let expand = cx.listener(move |this: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
                this.expand_image(block, expanded.clone(), window, cx)
            });
            move |column: f32| {
                let (width, height) = fitted(column);
                div()
                    .id(SharedString::from(format!("image-{id}")))
                    .flex()
                    .justify_center()
                    .bg(palette.plate)
                    .child(
                        HoverTools::new(
                            SharedString::from(format!("image-tools-{id}")),
                            // An Image With an Id Keeps Its Frame Between Renders, So an Animated GIF Plays.
                            div()
                                .relative()
                                .w(px(width))
                                .h(px(height))
                                .child(
                                    img(path)
                                        .id(SharedString::from(format!("picture-{id}")))
                                        .absolute()
                                        .left(px(-shown.0 * width / across))
                                        .top(px(-shown.1 * height / down))
                                        .w(px(width / across))
                                        .h(px(height / down))
                                        .object_fit(ObjectFit::Contain)
                                        .test_support(),
                                )
                                // Placed Over the Picture; Left Alone, It Would Come After It in the Box.
                                .children(inked.map(|inked| {
                                    div()
                                        .id(SharedString::from(format!("annotations-{id}")))
                                        .test_support()
                                        .absolute()
                                        .inset_0()
                                        .child(paint_annotations(inked, palette))
                                })),
                        )
                        .copy("Copy Image", copy)
                        .expand("Expand", expand)
                        .export(export)
                        .when_some(align_tool, |tools, align| tools.align(align))
                        .when_some(annotate, |tools, annotate| tools.annotate(annotate)),
                    )
                    .context_menu(move |popup, _, _| file_menu(popup, &image_outliner, holder, &image_menu, editable, annotated))
            }
        });
        let shows_picture = picture.is_some();
        let described = block.and_then(|block| {
            self.workspace.read(|graph| graph.node(block).and_then(|node| file_block::caption(&node.content).map(str::to_owned)))
        });
        let caption_line = if described.is_some() { CAPTION_LINE * scale } else { 0. };
        let dragged = block.map(|block| self.dragged(block));
        let select = cx.listener(move |this: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(block) = block {
                this.select(block, window, cx);
            }
        });
        let tile = move |column: f32| {
            v_stack()
                .id(SharedString::from(format!("file-tile-{id}")))
                .group("file")
                .w_full()
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(if selected { palette.accent } else { palette.rule })
                .bg(if shows_picture { palette.ground } else { palette.plate })
                .when(selected, |tile| tile.bg(palette.accent.opacity(0.14)))
                .when(block.is_some(), |tile| tile.on_click(select))
                .when_some(dragged, |tile, dragged| tile.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone())))
                .children(picture.map(|picture| picture(column)))
                .when_some(described, |tile, described| {
                    tile.child(
                        div()
                            .h(px(caption_line))
                            .flex()
                            .items_center()
                            .justify_center()
                            .px_2p5()
                            .text_size(ui(13.))
                            .italic()
                            .text_color(palette.muted)
                            .child(div().truncate().child(described)),
                    )
                })
                .child(name)
                .into_any_element()
        };
        Tile::sized(tile, move |column| if shows_picture { fitted(column).1 + caption + caption_line } else { caption + caption_line })
    }

    /// The Export tool of the annotated image `file` in `block`: the original file, or the image as
    /// it shows in each format a figure exports to.
    fn image_export_button(&self, block: NodeId, file: File, cx: &mut Context<Self>) -> AnyElement {
        let outliner = cx.entity().downgrade();
        crate::components::menu_tool(
            "export-image",
            "download",
            "Export",
            move |menu, _, _| {
                let (original, file) = (outliner.clone(), file.clone());
                let menu = menu
                    .item(PopupMenuItem::new("Download Original").on_click(move |_, _, cx| {
                        original.update(cx, |this, cx| this.download_file(&file, cx)).ok();
                    }))
                    .separator();
                figure_menu(menu, block, outliner.clone())
            },
            cx,
        )
    }

    /// Removes a shown file: deletes its file block, or detaches a file row from its block.
    fn remove_file(&mut self, holder: Holder, file: kastalia_domain::FileId, window: &mut Window, cx: &mut Context<Self>) {
        match holder {
            Holder::Block(block) => self.delete_block(block, window, cx),
            Holder::Row(block) => self.detach(block, file, cx),
        }
    }

    /// Opens the Name and Caption dialog for file block `block`, its fields holding the file's name
    /// and caption.
    pub(crate) fn open_file_details(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.workspace.read(|graph| {
            let node = graph.node(block)?;
            let file = file_block::file_of(node)?;
            Some((file.name.clone(), file_block::caption(&node.content).unwrap_or_default().to_owned()))
        });
        let Some((name, caption)) = current else { return };
        let name_field = cx.new(|cx| InputState::new(window, cx).placeholder("File name"));
        let caption_field = cx.new(|cx| InputState::new(window, cx).placeholder("Shown under the picture"));
        name_field.update(cx, |field, cx| field.set_value(name, window, cx));
        caption_field.update(cx, |field, cx| field.set_value(caption, window, cx));
        self.file_details = Some(FileDetails {
            block,
            name: name_field.clone(),
            caption: caption_field,
        });
        let outliner = cx.entity().downgrade();
        let body = outliner.clone();
        crate::dialog::Form::new("Edit Name and Caption", move |_, cx| {
            outliner.update(cx, |this, cx| this.save_file_details(cx)).ok();
        })
        .body(move |_, cx| body.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_file_details(cx)))
        .action(crate::dialog::Confirm::primary("Save"))
        .open(window, cx);
        name_field.update(cx, |field, cx| field.focus(window, cx));
    }

    fn render_file_details(&self, _: &App) -> AnyElement {
        let Some(details) = &self.file_details else { return div().into_any_element() };
        let palette = self.palette;
        let label = move |text: &'static str| div().text_size(ui(12.)).text_color(palette.muted).child(text);
        v_stack()
            .gap_2()
            .child(label("File Name"))
            .child(Input::new(&details.name).small())
            .child(label("Caption"))
            .child(Input::new(&details.caption).small())
            .into_any_element()
    }

    fn save_file_details(&mut self, cx: &mut Context<Self>) {
        let Some(details) = self.file_details.take() else { return };
        let name = details.name.read(cx).value().to_string();
        let caption = details.caption.read(cx).value().to_string();
        self.describe_file(details.block, &name, &caption, cx);
    }

    /// Renames the file of file block `block` and sets its caption, as one undoable edit.
    pub(crate) fn describe_file(&mut self, block: NodeId, name: &str, caption: &str, cx: &mut Context<Self>) {
        let edit = self.workspace.read(|graph| file_block::describe(graph, block, name, caption));
        match edit {
            Some(edit) => {
                let result = self.workspace.apply(edit);
                self.report(result);
            }
            None => self.inform("A file needs a name.".to_owned()),
        }
        cx.notify();
    }

    /// Opens the file of the file block `block`, as the Open File fix on its error card does.
    pub(crate) fn open_block_file(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.workspace.read(|graph| graph.node(block).and_then(file_block::file_of).cloned());
        match file {
            Some(file) if crate::pdf_view::readable(&file) => self.open_reader(block, file, window, cx),
            Some(file) => self.open_file(&file, cx),
            None => {}
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Whether a file shows as a picture: any image the app decodes, which leaves out SVG.
fn shows_as_image(file: &File) -> bool {
    file.media_type().starts_with("image/") && file.media_type() != "image/svg+xml"
}

/// A file's right-click menu: Expand and, in a file block, Annotate for images, then Open, Download, Copy Image for images, for a
/// file block Edit Name and Caption, Indent and Outdent, and Delete, which deletes a file block or
/// detaches a file row.
///
/// An `annotated` image also offers its exports and Remove Annotations.
fn file_menu(popup: PopupMenu, outliner: &WeakEntity<Outliner>, holder: Holder, file: &File, editable: bool, annotated: bool) -> PopupMenu {
    let (open, download, copy, delete) = (outliner.clone(), outliner.clone(), outliner.clone(), outliner.clone());
    let (to_open, to_download, to_copy, id) = (file.clone(), file.clone(), file.clone(), file.id);
    let (expand, to_expand) = (outliner.clone(), file.clone());
    let block = holder.block();
    popup
        .when(shows_as_image(file), |popup| {
            popup
                .item(PopupMenuItem::new("Expand").on_click(move |_, window, cx| {
                    expand.update(cx, |this, cx| this.expand_image(block, to_expand.clone(), window, cx)).ok();
                }))
                .when_some(block.filter(|_| editable), |popup, block| {
                    let (annotate, clear) = (outliner.clone(), outliner.clone());
                    popup
                        .item(PopupMenuItem::new("Annotate").on_click(move |_, window, cx| {
                            annotate.update(cx, |this, cx| this.annotate_image(block, window, cx)).ok();
                        }))
                        .when(annotated, |popup| {
                            popup.item(PopupMenuItem::new("Remove Annotations").on_click(move |_, _, cx| {
                                clear.update(cx, |this, cx| this.remove_annotations(block, cx)).ok();
                            }))
                        })
                })
                .separator()
        })
        .when_some(block.filter(|_| crate::pdf_view::readable(file)), |popup, block| {
            let viewer = outliner.clone();
            popup
                .item(PopupMenuItem::new("Open in Viewer").on_click(move |_, window, cx| {
                    viewer.update(cx, |this, cx| this.open_block_file(block, window, cx)).ok();
                }))
                .separator()
        })
        .item(PopupMenuItem::new(if crate::pdf_view::readable(file) { "Open Externally" } else { "Open" }).on_click(move |_, _, cx| {
            open.update(cx, |this, cx| this.open_file(&to_open, cx)).ok();
        }))
        .item(PopupMenuItem::new(if annotated { "Download Original" } else { "Download" }).on_click(move |_, _, cx| {
            download.update(cx, |this, cx| this.download_file(&to_download, cx)).ok();
        }))
        .when(crate::clipboard::is_image(file.media_type()), |popup| {
            popup.item(PopupMenuItem::new("Copy Image").on_click(move |_, _, cx| {
                copy.update(cx, |this, cx| this.copy_image(block, &to_copy, cx)).ok();
            }))
        })
        .when_some(block.filter(|_| annotated), |popup, block| figure_menu(popup.separator(), block, outliner.clone()))
        .when_some(block.filter(|_| editable), |popup, block| {
            let (details, indent, outdent) = (outliner.clone(), outliner.clone(), outliner.clone());
            popup
                .separator()
                .item(PopupMenuItem::new("Edit Name and Caption").on_click(move |_, window, cx| {
                    details.update(cx, |this, cx| this.open_file_details(block, window, cx)).ok();
                }))
                .item(PopupMenuItem::new("Indent").on_click(move |_, window, cx| {
                    indent.update(cx, |this, cx| this.shift_block(block, false, window, cx)).ok();
                }))
                .item(PopupMenuItem::new("Outdent").on_click(move |_, window, cx| {
                    outdent.update(cx, |this, cx| this.shift_block(block, true, window, cx)).ok();
                }))
        })
        .when(editable, |popup| {
            popup.separator().item(PopupMenuItem::new("Delete").on_click(move |_, window, cx| {
                delete.update(cx, |this, cx| this.remove_file(holder, id, window, cx)).ok();
            }))
        })
}

/// A byte count for people: `512 B`, `14 KB`, `3.2 MB`.
pub(crate) fn size_text(size: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if size < 1024 {
        return format!("{size} B");
    }
    let mut value = size as f64 / 1024.;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    match value < 10. {
        true => format!("{value:.1} {}", UNITS[unit]),
        false => format!("{value:.0} {}", UNITS[unit]),
    }
}

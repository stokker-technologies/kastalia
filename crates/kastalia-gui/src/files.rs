/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Files in the outline. A file is written in a block's text (see `kastalia_domain::file_block`) and
// shown there as one card, a line tall, with its icon, name and size; the editor shows the same
// card, which the caret passes, Enter moves and Backspace removes like a letter. A click on a card
// opens the file with the system's default app, or a PDF or book in the reader, and a right-click
// offers Open, Download, Edit Name and Caption, and Delete. Under the text, the block's images
// show as pictures in a masonry that fills across first, each with its caption and an Align tool
// for all of them, and its recordings as players, one to a row. File rows a block's text cannot
// take, such as those of a block of code, show the same way under it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

// Third Party Imports
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner, key};
use crate::components::{HoverTools, Masonry, Tile, ToolButton, h_stack, icon, v_stack};
use crate::drawing::paint_annotations;
use crate::figure::{FigureFormat, figure_menu};
use crate::later::Later;
use crate::problem::{Fix, Problem};
use crate::theme::{LINE_HEIGHT, mono_family, ui, zoom};
use kastalia_domain::file_block::{self, InlineFile};
use kastalia_domain::layout::Align;
use kastalia_domain::{EditBlock, File, Graph, NodeId};

/* === Constants === */

/// The narrowest a file tile gets before the masonry drops a column.
const TILE_MIN_WIDTH: f32 = 200.;
/// The widest a file tile gets, so a lone image keeps a readable size.
const TILE_MAX_WIDTH: f32 = 480.;
/// The space between file tiles, across and down.
const TILE_GAP: f32 = 12.;
/// How tall an image is shown at most; taller ones are scaled to fit.
const IMAGE_MAX_HEIGHT: f32 = 420.;
/// The height of an image's caption line under its picture.
const CAPTION_LINE: f32 = 26.;
/// What the red card of a file whose bytes are not here says.
const MISSING: &str = "This file is damaged or missing. Delete it and add it again.";

/* === Macros === */

/* === Type Aliases === */

/// Where files are shown: the embed they are drawn in, if any, and the block that leads them.
type ShownAt = (Option<NodeId>, NodeId);

/// An image in the file store: its hash and its path.
type Stored = (String, PathBuf);

/* === Structs === */

/// The files of the blocks shown: the width each masonry had when last laid out, by where it is
/// shown, and the pixel size of each image, read from its header once per blob, in the background.
#[derive(Default)]
pub struct Attachments {
    widths: RefCell<HashMap<ShownAt, Rc<Cell<f32>>>>,
    sizes: Later<Stored, Option<(u32, u32)>>,
}

/// The Name and Caption dialog's fields, and the block and hash of the file they describe.
pub struct FileDetails {
    pub block: NodeId,
    pub hash: String,
    pub name: Entity<InputState>,
    pub caption: Entity<InputState>,
}

/// A row of an outline: a block `depth` levels deep, and for a layout block the blocks it draws side
/// by side, with their depths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    block: NodeId,
    depth: usize,
    inside: Vec<(NodeId, usize)>,
}

/// Runs a command of the right-click menu of a file in the edited block's text, named by its hash.
#[derive(Action, Clone, Debug, PartialEq)]
#[action(namespace = kastalia, no_json)]
pub(crate) struct RunFileCommand {
    hash: String,
    command: FileCommand,
}

/* === Enums === */

/// What holds a shown file, and so what removing it does.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Holder {
    /// The block's text: removing the file takes it out of the text.
    Text(NodeId),

    /// A file row beside the block's text: removing it detaches the row.
    Row(NodeId),
}

/// What an item of a file's right-click menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileCommand {
    Expand,
    Annotate,
    RemoveAnnotations,
    OpenInViewer,
    Open,
    Download,
    CopyImage,
    Export(FigureFormat),
    EditDetails,
    Delete,
}

/* === Traits === */

/* === Implementations === */

impl Row {
    /// Whether the row shows `block`.
    pub fn holds(&self, block: NodeId) -> bool {
        self.block == block || self.inside.iter().any(|(id, _)| *id == block)
    }
}

impl Holder {
    /// The block whose text holds the file, when one does.
    fn text(self) -> Option<NodeId> {
        match self {
            Self::Text(block) => Some(block),
            Self::Row(_) => None,
        }
    }

    fn block(self) -> NodeId {
        match self {
            Self::Text(block) | Self::Row(block) => block,
        }
    }
}

impl Attachments {
    /// Where the masonry led by `block` and shown in the embed `host` keeps its laid-out width.
    pub fn width(&self, host: Option<NodeId>, block: NodeId) -> Rc<Cell<f32>> {
        self.widths.borrow_mut().entry((host, block)).or_default().clone()
    }

    /// The width and height in pixels of the image stored at `path`; `None` while its header is read,
    /// and `Some(None)` when it does not read.
    pub fn image_size(&self, hash: &str, path: &Path) -> Option<Option<(u32, u32)>> {
        self.sizes.get(&(hash.to_owned(), path.to_owned()))
    }

    /// Reads the headers of the images the last frame was missing.
    pub fn start(&self, cx: &mut Context<Outliner>) {
        // Blobs Are Stored Without an Extension, So the Format Is Read From the Header.
        let read = |(_, path): &Stored| {
            let file = std::fs::File::open(path).ok()?;
            kastalia_ink::picture_size(std::io::BufReader::new(file))
        };
        self.sizes.start(|this| &this.attachments.sizes, read, cx);
    }

    /// Forgets what the header of the image stored under `hash` said.
    fn forget(&self, hash: &str) {
        self.sizes.forget(|(held, _)| held == hash);
    }
}

impl Outliner {
    /// Whether the bytes of `file` are not here, as when they were damaged. Files on their way from a
    /// server are not in the graph yet, so something is wrong with such a file.
    pub(crate) fn file_missing(&self, file: &File) -> bool {
        self.workspace.blobs().local_path(&file.hash).is_err()
    }

    /// Forgets what was read from the file stored under `hash`, whose bytes went.
    pub(crate) fn forget_contents(&self, hash: &str, cx: &mut Context<Self>) {
        self.attachments.forget(hash);
        self.media.update(cx, |player, _| player.forget(hash));
    }

    /// The rows of an outline, each a block `depth` levels deep, as shown in the embeds `hosts`.
    pub(crate) fn render_rows(&self, rows: Vec<(NodeId, usize)>, hosts: &[NodeId], cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.rows(&rows).iter().map(|row| self.render_row(row, hosts, cx)).collect()
    }

    /// The rows drawn for the blocks of an outline, each `depth` levels deep.
    pub(crate) fn rows(&self, blocks: &[(NodeId, usize)]) -> Vec<Row> {
        let mut out = Vec::new();
        let mut at = 0;
        while let Some(&(block, depth)) = blocks.get(at) {
            let below = &blocks[at + 1..];
            // A Layout Block Takes Its Subtree Along, to Draw Its Children Side by Side.
            let inside = match self.layout_of(block) {
                Some(_) => below.iter().take_while(|(_, level)| *level > depth).copied().collect(),
                None => Vec::new(),
            };
            at += 1 + inside.len();
            out.push(Row { block, depth, inside });
        }
        out
    }

    pub(crate) fn render_row(&self, row: &Row, hosts: &[NodeId], cx: &mut Context<Self>) -> AnyElement {
        match self.layout_of(row.block) {
            Some(layout) => self.render_layout(row.block, row.depth, layout, &row.inside, hosts, cx),
            None => self.render_block_in(row.block, row.depth, hosts, cx),
        }
    }

    /// The files of `block`'s text or rows that show more than their card, under the text: its images
    /// as one masonry, then a player for each recording. `None` when there are none.
    pub(crate) fn render_figures(
        &self, holder: Holder, host: Option<NodeId>, files: &[InlineFile], cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let block = holder.block();
        let shown: Vec<&InlineFile> = files.iter().filter(|held| self.file_problem(Some(&held.file), cx).is_none()).collect();
        let align = self.figure_align(block);
        let tiles: Vec<Tile> = shown
            .iter()
            .enumerate()
            .filter(|(_, held)| shows_as_image(&held.file))
            .filter_map(|(at, held)| self.picture_tile(at, holder, held, cx))
            .collect();
        let recordings: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .filter(|(_, held)| crate::media::audio(&held.file))
            .map(|(at, held)| div().id(("recording", at)).w_full().child(self.audio_tile(block, held.file.clone(), cx)).into_any_element())
            .collect();
        (!tiles.is_empty() || !recordings.is_empty()).then(|| {
            v_stack()
                .w_full()
                .when(!tiles.is_empty(), |figures| figures.child(self.file_masonry(host, block, tiles, align, cx)))
                .children(recordings)
                .into_any_element()
        })
    }

    /// File rows a block's text cannot take, as cards under it, with their pictures and players.
    pub(crate) fn render_files(&self, block: NodeId, host: Option<NodeId>, files: Vec<File>, cx: &mut Context<Self>) -> impl IntoElement {
        let files: Vec<InlineFile> = files.into_iter().map(InlineFile::new).collect();
        let line = px(LINE_HEIGHT * zoom(cx));
        let cards: Vec<AnyElement> =
            files.iter().enumerate().map(|(at, held)| self.render_file(at, Holder::Row(block), held, line, cx)).collect();
        v_stack().w_full().py_1().child(h_stack().w_full().flex_wrap().gap_1p5().children(cards)).children(self.render_figures(
            Holder::Row(block),
            host,
            &files,
            cx,
        ))
    }

    /// The card of `held`, `line` tall, which opens the file; `at` tells the files of a block apart.
    /// The card of a block that is only a file drags the block, as its bullet does.
    pub(crate) fn render_file(&self, at: usize, holder: Holder, held: &InlineFile, line: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let opened = held.file.clone();
        let menu = self.file_menu(holder, held, cx);
        let dragged = holder.text().filter(|block| {
            self.workspace.read(|graph| graph.node(*block).is_some_and(|node| file_block::is_file_block(&file_block::text(node))))
        });
        let dragged = dragged.map(|block| self.dragged(block));
        self.file_card(held, line, false, cx)
            .id(("file", at))
            .test_support()
            .when(self.file_missing(&held.file), |card| card.tooltip(|window, cx| Tooltip::new(MISSING).build(window, cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_held(holder.block(), &opened, window, cx);
            }))
            .when_some(dragged, |card, dragged| card.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone())))
            .context_menu(move |popup, _, _| menu(popup))
            .into_any_element()
    }

    /// How a file looks wherever it stands in text, `line` tall: its icon, name and size, how long a
    /// video is, and the caption of a file without a picture to show it under. A file whose bytes are not
    /// here is red, with a "!" for its icon.
    pub(crate) fn file_card(&self, held: &InlineFile, line: Pixels, selected: bool, cx: &App) -> Div {
        let palette = self.palette;
        let file = &held.file;
        let missing = self.file_missing(file);
        let video = crate::media::video(file);
        let duration = video.then(|| self.media.read(cx).duration_label(file)).flatten();
        let image = shows_as_image(file);
        let caption = held.caption.clone().filter(|_| !image);
        let small =
            |text: String, color: Hsla| div().flex_shrink_0().font_family(mono_family()).text_size(ui(11.)).text_color(color).child(text);
        h_stack()
            .h(line - px(2.))
            .max_w_full()
            .flex_none()
            .overflow_hidden()
            .gap_1p5()
            .px_2()
            .rounded(px(5.))
            .border_1()
            .border_color(match (selected, missing) {
                (true, _) => palette.accent,
                (false, true) => palette.danger.opacity(0.45),
                (false, false) => palette.rule,
            })
            .bg(palette.plate)
            .when(missing, |card| card.bg(palette.danger.opacity(0.12)))
            .text_size(ui(13.))
            .font_weight(FontWeight::NORMAL)
            .cursor_pointer()
            .hover(move |card| card.border_color(if missing { palette.danger } else { palette.accent }))
            .child(icon(
                if missing {
                    "circle-alert"
                } else if image {
                    "image"
                } else if crate::media::audio(file) {
                    "music"
                } else if video {
                    "film"
                } else {
                    "paperclip"
                },
                if missing { palette.danger } else { palette.muted },
                14.,
            ))
            .child(div().min_w_0().truncate().text_color(if missing { palette.danger } else { palette.ink }).child(file.name.clone()))
            .children(duration.map(|time| small(time, palette.muted)))
            .child(small(size_text(file.size), palette.faint))
            .children(caption.map(|caption| div().min_w_0().truncate().italic().text_color(palette.muted).child(caption)))
    }

    /// The items of the right-click menu of the shown file `held`; see [`file_commands`].
    fn commands_of(&self, holder: Holder, held: &InlineFile) -> Vec<Vec<(&'static str, FileCommand)>> {
        let annotated = held.drawing.as_deref().is_some_and(|drawing| self.inked(drawing).is_some());
        file_commands(holder, &held.file, !self.read_only(), annotated)
    }

    /// The right-click menu of a shown file.
    fn file_menu(&self, holder: Holder, held: &InlineFile, cx: &mut Context<Self>) -> impl Fn(PopupMenu) -> PopupMenu + use<> {
        let (outliner, file) = (cx.entity().downgrade(), held.file.clone());
        let groups = self.commands_of(holder, held);
        move |mut popup| {
            for (at, group) in groups.iter().enumerate() {
                if at > 0 {
                    popup = popup.separator();
                }
                for &(title, command) in group {
                    let (outliner, file) = (outliner.clone(), file.clone());
                    popup = popup.item(PopupMenuItem::new(title).on_click(move |_, window, cx| {
                        outliner.update(cx, |this, cx| this.run_file_command(holder, &file, command, window, cx)).ok();
                    }));
                }
            }
            popup
        }
    }

    /// The right-click menu of the file last pressed in the edited block's text, added to `menu`.
    /// It is the system's menu, like the editor's own, so the block stays edited while it is open.
    /// `None` when the press was on no file.
    pub(crate) fn editor_file_menu(&self, mut menu: NativeMenu) -> Option<NativeMenu> {
        let held = self.pressed_file.as_ref()?;
        for (at, group) in self.commands_of(Holder::Text(self.editing?), held).into_iter().enumerate() {
            if at > 0 {
                menu = menu.separator();
            }
            for (title, command) in group {
                let hash = held.file.hash.clone();
                menu = menu.menu(title, Box::new(RunFileCommand { hash, command }));
            }
        }
        Some(menu)
    }

    /// Runs a command of a file's menu on the edited block's file.
    pub(crate) fn on_file_command(&mut self, action: &RunFileCommand, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.editing else { return };
        let held = file_block::spans(&self.editor.read(cx).value()).into_iter().find(|(_, held)| held.file.hash == action.hash);
        if let Some((_, held)) = held {
            self.run_file_command(Holder::Text(block), &held.file, action.command, window, cx);
        }
    }

    /// Does what the item `command` of the menu of the shown file `file` says.
    pub(crate) fn run_file_command(
        &mut self, holder: Holder, file: &File, command: FileCommand, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let block = holder.block();
        match command {
            FileCommand::Expand => self.expand_image(holder.text(), file.clone(), window, cx),
            FileCommand::Annotate => self.annotate_image(block, &file.hash, window, cx),
            FileCommand::RemoveAnnotations => self.remove_annotations(block, &file.hash, window, cx),
            FileCommand::OpenInViewer => self.open_reader(block, file.clone(), window, cx),
            FileCommand::Open => self.open_file(file, cx),
            FileCommand::Download => self.download_file(file, cx),
            FileCommand::CopyImage => self.copy_image(holder.text(), file, cx),
            FileCommand::Export(format) => self.export_figure(block, Some(&file.hash), format, window, cx),
            FileCommand::EditDetails => self.open_file_details(block, &file.hash, window, cx),
            FileCommand::Delete => self.remove_file(holder, file, window, cx),
        }
    }

    /// The card of the file `held` in the editor's text, the same as at rest: `line` tall and at most
    /// `width` wide. The editor owns its clicks and its menu, which asks which file was pressed.
    pub(crate) fn render_token(
        &self, held: &InlineFile, line: Pixels, width: Pixels, selected: bool, cx: &mut Context<Self>,
    ) -> AnyElement {
        let pressed = held.clone();
        self.file_card(held, line, selected, cx)
            .id("card")
            .test_support()
            .when(self.file_missing(&held.file), |card| card.tooltip(|window, cx| Tooltip::new(MISSING).build(window, cx)))
            .max_w(width)
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, _| this.pressed_file = Some(pressed.clone())))
            .into_any_element()
    }

    /// What keeps a file from being shown, or `None` when it shows. `None` for the file means a fence
    /// from before files were inline names none.
    pub(crate) fn file_problem(&self, file: Option<&File>, cx: &mut Context<Self>) -> Option<Problem> {
        let Some(file) = file else {
            return Some(
                Problem::new("This File Block Names No File")
                    .detail("Its text is a file fence, as older versions wrote files, but it names no file.")
                    .step("Choose Edit Source to check the text, or undo the edit that changed it.")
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
                    .step("Or delete the file and drop it in again."),
            );
        };
        if shows_as_image(file) && self.attachments.image_size(&file.hash, &path) == Some(None) {
            return Some(
                Problem::new("This Image Cannot Be Shown")
                    .detail(format!("{} ({}) does not read as an image.", file.name, file.media_type()))
                    .step("Choose Open File to check it in another app.")
                    .step("If it opens there, save it as PNG, JPEG, GIF or WebP and drop that in instead.")
                    .fix(Fix::OpenFile(file.hash.clone())),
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

    /// The image `held` as a tile, `at` telling the files of a block apart: its picture as it shows with
    /// its annotations, and its caption. `None` while its size is read, and when it cannot be.
    fn picture_tile(&self, at: usize, holder: Holder, held: &InlineFile, cx: &mut Context<Self>) -> Option<Tile> {
        let palette = self.palette;
        let scale = zoom(cx);
        let file = held.file.clone();
        let path = self.workspace.blobs().local_path(&file.hash).ok()?;
        let pixels = self.attachments.image_size(&file.hash, &path).flatten()?;
        let id = file.id;
        let block = holder.text();
        let selected = self.selected_now.contains(&holder.block());
        let inked = held.drawing.as_deref().and_then(|drawing| self.inked(drawing));
        let annotated = inked.is_some();
        let copied = file.clone();
        let menu = self.file_menu(holder, held, cx);
        let editable = !self.reader;
        // What Is Shown, in Parts of the Image's Size: the Image, and the Space Around It Where Notes Are.
        let shown = inked.as_ref().map_or((0., 0., 1., 1.), |inked| {
            let (width, height) = (inked.drawing.width, inked.drawing.height);
            let (left, top, right, bottom) = inked.drawing.frame();
            (left / width, top / height, right / width, bottom / height)
        });
        let (across, down) = (shown.2 - shown.0, shown.3 - shown.1);
        // It Fills the Column Without Growing Past Its Own Width or a Screen's Height.
        let fitted = move |column: f32| -> (f32, f32) {
            let (width, height) = (pixels.0.max(1) as f32 * across, pixels.1.max(1) as f32 * down);
            let wide = column.min(width * scale);
            let tall = wide * height / width;
            // A Tall Image Is Narrowed With Its Height, So It Keeps Its Shape.
            let most = IMAGE_MAX_HEIGHT * scale;
            if tall > most { (most * width / height, most) } else { (wide, tall) }
        };
        let align_tool = block.filter(|_| editable).map(|block| self.figure_align_button(block, cx));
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
            let hash = file.hash.clone();
            cx.listener(move |this: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
                cx.stop_propagation();
                this.annotate_image(block, &hash, window, cx);
            })
        });
        let picture = {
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
                    .context_menu(move |popup, _, _| menu(popup))
            }
        };
        let described = held.caption.clone();
        let caption_line = if described.is_some() { CAPTION_LINE * scale } else { 0. };
        let dragged = block.map(|block| self.dragged(block));
        let select = cx.listener(move |this: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(block) = block {
                this.select(block, window, cx);
            }
        });
        let tile = move |column: f32| {
            v_stack()
                .id(("picture", at))
                .w_full()
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(if selected { palette.accent } else { palette.rule })
                .bg(palette.ground)
                .when(selected, |tile| tile.bg(palette.accent.opacity(0.14)))
                .when(block.is_some(), |tile| tile.on_click(select))
                .when_some(dragged, |tile, dragged| tile.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone())))
                .child(picture(column))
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
                .into_any_element()
        };
        Some(Tile::sized(tile, move |column| fitted(column).1 + caption_line))
    }

    /// The Export tool of the annotated image `file` in `block`: the original file, or the image as
    /// it shows in each format a figure exports to.
    fn image_export_button(&self, block: NodeId, file: File, cx: &mut Context<Self>) -> AnyElement {
        let outliner = cx.entity().downgrade();
        let hash = file.hash.clone();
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
                figure_menu(menu, block, Some(hash.clone()), outliner.clone())
            },
            cx,
        )
    }

    /// Changes the files in `block`'s text by the edit `change` makes, as one undoable step. A block
    /// being edited is saved first and goes on being edited with its caret where it was. Returns
    /// whether there was a change to make.
    pub(crate) fn change_files(
        &mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>, change: impl FnOnce(&Graph) -> Option<EditBlock>,
    ) -> bool {
        let caret = (self.editing == Some(block)).then(|| self.editor.read(cx).cursor());
        self.commit_text(window, cx);
        let ready = self.workspace.inline_files(block);
        if self.report(ready).is_none() {
            return false;
        }
        let Some(edit) = self.workspace.read(change) else { return false };
        let result = self.workspace.apply(edit);
        self.report(result);
        if let Some(caret) = caret {
            self.edit(block, Caret::At(caret), window, cx);
        }
        cx.notify();
        true
    }

    /// Removes a shown file: takes it out of its block's text, with the block when that is all it is,
    /// or detaches a file row from its block.
    fn remove_file(&mut self, holder: Holder, file: &File, window: &mut Window, cx: &mut Context<Self>) {
        let block = match holder {
            Holder::Text(block) => block,
            Holder::Row(block) => return self.detach(block, file.id, cx),
        };
        self.commit_text(window, cx);
        let alone = self.workspace.read(|graph| {
            graph.node(block).is_some_and(|node| node.children.is_empty() && file_block::is_file_block(&file_block::text(node)))
        });
        if alone && self.editing != Some(block) {
            return self.delete_block(block, window, cx);
        }
        self.change_files(block, window, cx, |graph| {
            let content = file_block::without(graph.node(block)?, &file.hash)?;
            Some(EditBlock { block, content })
        });
    }

    /// Opens the Name and Caption dialog for the file `hash` in `block`, its fields holding the file's
    /// name and caption.
    pub(crate) fn open_file_details(&mut self, block: NodeId, hash: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let current = self.workspace.read(|graph| graph.node(block).and_then(|node| file_block::find(node, hash)));
        let Some(InlineFile { file, caption, .. }) = current else { return };
        let name_field = cx.new(|cx| InputState::new(window, cx).placeholder("File name"));
        let caption_field = cx.new(|cx| InputState::new(window, cx).placeholder("Shown with the file"));
        name_field.update(cx, |field, cx| field.set_value(file.name, window, cx));
        caption_field.update(cx, |field, cx| field.set_value(caption.unwrap_or_default(), window, cx));
        self.file_details = Some(FileDetails {
            block,
            hash: file.hash,
            name: name_field.clone(),
            caption: caption_field,
        });
        let outliner = cx.entity().downgrade();
        let body = outliner.clone();
        crate::dialog::Form::new("Edit Name and Caption", move |window, cx| {
            outliner.update(cx, |this, cx| this.save_file_details(window, cx)).ok();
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

    fn save_file_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(details) = self.file_details.take() else { return };
        let name = details.name.read(cx).value().to_string();
        let caption = details.caption.read(cx).value().to_string();
        self.describe_file(details.block, &details.hash, &name, &caption, window, cx);
    }

    /// Renames the file `hash` in `block` and sets its caption, as one undoable edit.
    pub(crate) fn describe_file(
        &mut self, block: NodeId, hash: &str, name: &str, caption: &str, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if name.trim().is_empty() {
            self.inform("A file needs a name.".to_owned());
            return cx.notify();
        }
        self.change_files(block, window, cx, |graph| file_block::describe(graph, block, hash, name, caption));
    }

    /// Opens the file `hash` in `block`, as the Open File fix on its error card does.
    pub(crate) fn open_block_file(&mut self, block: NodeId, hash: &str, window: &mut Window, cx: &mut Context<Self>) {
        let files = self.workspace.read(|graph| graph.node(block).map(file_block::files)).unwrap_or_default();
        if let Some(file) = files.into_iter().find(|file| file.hash == hash) {
            self.open_held(block, &file, window, cx);
        }
    }

    /// Opens `file`, which `block` holds: a PDF or a book in the reader beside the outline, anything
    /// else with the system's default app.
    pub(crate) fn open_held(&mut self, block: NodeId, file: &File, window: &mut Window, cx: &mut Context<Self>) {
        match crate::pdf_view::readable(file) {
            true => self.open_reader(block, file.clone(), window, cx),
            false => self.open_file(file, cx),
        }
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// Whether a file shows as a picture: any image the app decodes, which leaves out SVG.
fn shows_as_image(file: &File) -> bool {
    file.media_type().starts_with("image/") && file.media_type() != "image/svg+xml"
}

/// The items of a file's right-click menu, in groups: Expand and Annotate for images, then the ways to
/// open and save it, the exports of an annotated image, Edit Name and Caption, and Delete. A file row
/// beside a block's text has no Annotate and no caption.
fn file_commands(holder: Holder, file: &File, editable: bool, annotated: bool) -> Vec<Vec<(&'static str, FileCommand)>> {
    let written = holder.text().is_some();
    let readable = crate::pdf_view::readable(file);
    let mut picture = Vec::new();
    if shows_as_image(file) {
        picture.push(("Expand", FileCommand::Expand));
        if written && editable {
            picture.push(("Annotate", FileCommand::Annotate));
            if annotated {
                picture.push(("Remove Annotations", FileCommand::RemoveAnnotations));
            }
        }
    }
    let viewer = if readable { vec![("Open in Viewer", FileCommand::OpenInViewer)] } else { Vec::new() };
    let mut save = vec![
        (if readable { "Open Externally" } else { "Open" }, FileCommand::Open),
        (if annotated { "Download Original" } else { "Download" }, FileCommand::Download),
    ];
    if crate::clipboard::is_image(file.media_type()) {
        save.push(("Copy Image", FileCommand::CopyImage));
    }
    let export = match written && annotated {
        true => FigureFormat::ALL.map(|format| (format.title(), FileCommand::Export(format))).to_vec(),
        false => Vec::new(),
    };
    let details = if written && editable { vec![("Edit Name and Caption", FileCommand::EditDetails)] } else { Vec::new() };
    let delete = if editable { vec![("Delete", FileCommand::Delete)] } else { Vec::new() };
    [picture, viewer, save, export, details, delete].into_iter().filter(|group| !group.is_empty()).collect()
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

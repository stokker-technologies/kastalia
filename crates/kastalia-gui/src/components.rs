/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Small stateless view components the sidebar, pages and views compose: rows, sections, tool buttons, disclosures, cards, block chrome and property rows. Each reads the active palette from the app global.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

use std::cell::Cell;
use std::rc::Rc;

// Third Party Imports

use gpui_kit::component::menu::{ContextMenuExt, PopupMenu};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports

use crate::figure;
use crate::page_menu::MenuBuilder;
use crate::theme::{Palette, line_px, mono_family, serif_family, ui};
use kastalia_domain::layout::Align;

/* === Constants === */

/// The width of one nesting level: the arrow and bullet slots together.
pub const INDENT: f32 = 26.;
const ARROW: f32 = 16.;
const BULLET: f32 = 18.;
pub const TEXT_GAP: f32 = 4.;

/// Where a block's text starts, past its arrow and bullet.
pub const TEXT_OFFSET: f32 = ARROW + BULLET + TEXT_GAP;

/// The height of a `ListRow`: a title over a detail line.
pub const LIST_ROW: f32 = 48.;

/* === Macros === */

/* === Type Aliases === */

/// A click handler a parent passes down, usually made with `cx.listener`.
type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Builds the rows of a `LongList` in a range.
type Rows = Box<dyn Fn(std::ops::Range<usize>, &mut Window, &mut App) -> Vec<AnyElement>>;

/// Builds the rows of a `Table` in a range.
type TableRows = Box<dyn Fn(std::ops::Range<usize>, &mut Window, &mut App) -> Vec<TableRow>>;

/* === Structs === */

/// A list that can grow to thousands of rows, such as graphs, pages, people or devices: only the
/// rows on screen are built. Every row has the same height, `row_height`, and the list is as tall
/// as its rows up to `visible` of them, then scrolls. With no rows it shows `empty` instead.
#[derive(IntoElement)]
pub struct LongList {
    id: ElementId,
    count: usize,
    row_height: f32,
    visible: usize,
    /// When set, the list shows as many rows as fit the window less this much height.
    reserved: Option<f32>,
    empty: SharedString,
    framed: bool,
    scroll: Option<UniformListScrollHandle>,
    rows: Rows,
}

/// A row of a `LongList`: a title with an optional badge over a muted detail line, with leading
/// and trailing elements such as a star or buttons. Long text is cut off, so rows keep one height.
#[derive(IntoElement)]
pub struct ListRow {
    index: usize,
    title: SharedString,
    badge: Option<SharedString>,
    detail: Option<SharedString>,
    leading: Option<AnyElement>,
    trailing: Vec<AnyElement>,
}

/// A long list laid out in columns, such as All Pages: a header of column titles over a `LongList`
/// of rows. Header and row cells share one width per column, so titles and values line up; one
/// column without a width takes the room the others leave.
#[derive(IntoElement)]
pub struct Table {
    id: ElementId,
    columns: Vec<Column>,
    count: usize,
    row_height: f32,
    reserved: Option<f32>,
    empty: SharedString,
    rows: TableRows,
}

/// One column of a `Table`: its title, its width, and how a click on the title sorts.
pub struct Column {
    title: SharedString,
    width: Option<f32>,
    end: bool,
    sorted: Option<bool>,
    on_sort: Option<Handler>,
}

/// One row of a `Table`: a cell per column in column order, and what a click or a right-click does.
pub struct TableRow {
    id: ElementId,
    cells: Vec<AnyElement>,
    on_click: Option<Handler>,
    menu: Option<Rc<MenuBuilder>>,
}

/// A clickable list row: an icon, a label and an optional trailing element, highlighted when active.
#[derive(IntoElement)]
pub struct NavRow {
    id: ElementId,
    icon: Option<(SharedString, Option<Hsla>)>,
    label: SharedString,
    active: bool,
    dimmed: bool,
    trailing: Option<AnyElement>,
    on_click: Option<Handler>,
    menu: Option<Rc<MenuBuilder>>,
}

/// A titled sidebar group: a mono caption, its rows, and a hint when it has none.
#[derive(IntoElement)]
pub struct Section {
    title: SharedString,
    hint: SharedString,
    rows: Vec<AnyElement>,
    footer: Option<AnyElement>,
}

/// A square icon button for toolbars, dimmed and inert when disabled.
#[derive(IntoElement)]
pub struct ToolButton {
    id: ElementId,
    icon: SharedString,
    enabled: bool,
    active: bool,
    tooltip: Option<SharedString>,
    on_click: Option<Handler>,
}

/// Content with a small toolbar centred along its top that shows on hover, the same on every
/// rendered block: Copy, Expand, Export, Align, Annotate and Edit Source, each where the block has it and
/// always in that order.
#[derive(IntoElement)]
pub struct HoverTools {
    id: ElementId,
    content: AnyElement,
    /// The width of a figure narrower than the content, and where it sits across it.
    figure: Option<(f32, Align)>,
    copy: Option<AnyElement>,
    expand: Option<AnyElement>,
    export: Option<AnyElement>,
    align: Option<AnyElement>,
    annotate: Option<AnyElement>,
    edit: Option<AnyElement>,
}

/// A heading with a chevron that opens or closes the content below it.
#[derive(IntoElement)]
pub struct Disclosure {
    id: ElementId,
    open: bool,
    text: SharedString,
    on_click: Option<Handler>,
}

/// A bordered panel with a linked title, for reference groups and side-by-side pages.
#[derive(IntoElement)]
pub struct Card {
    id: ElementId,
    title: SharedString,
    title_size: f32,
    raised: bool,
    on_title: Option<Handler>,
    action: Option<AnyElement>,
    children: Vec<AnyElement>,
}

/// One tab in a row of tabs, such as the right sidebar's panels or the Settings dialog's pages:
/// its label, bold and on a plate when it is the active one.
#[derive(IntoElement)]
pub struct Tab {
    id: ElementId,
    label: SharedString,
    active: bool,
    on_click: Option<Handler>,
}

/// A bordered tag chip with a use count.
#[derive(IntoElement)]
pub struct Chip {
    id: ElementId,
    text: SharedString,
    count: usize,
    on_click: Option<Handler>,
}

/// What went wrong with a block that cannot be shown as written, such as a diagram that does not
/// draw, a formula that does not typeset, a drawing with lines this version cannot read or media
/// with no codec: a title, the error itself, numbered steps that tell the reader how to fix the
/// block, and buttons for the fixes the app can do, such as Edit Source. It sits under the block,
/// where attachments sit.
#[derive(IntoElement)]
pub struct BlockError {
    id: ElementId,
    title: SharedString,
    detail: Option<SharedString>,
    steps: Vec<SharedString>,
    actions: Vec<AnyElement>,
}

/// One tile of a `Masonry`: its element, and how tall it is at a given column width, so the tiles
/// can be shared out between the columns before they are laid out.
pub struct Tile {
    build: Box<dyn FnOnce(f32) -> AnyElement>,
    height: Box<dyn Fn(f32) -> f32>,
}

/// Tiles of different heights, such as attached images and files, in columns of one width. Tiles
/// fill the columns across first: each goes to the shortest column, the leftmost on a tie, so
/// they read left to right and top to bottom. The column count follows the width the masonry
/// had when it was last laid out, which `width` keeps between frames.
#[derive(IntoElement)]
pub struct Masonry {
    id: ElementId,
    width: Rc<Cell<f32>>,
    min_column: f32,
    max_column: f32,
    gap: f32,
    align: kastalia_domain::layout::Align,
    tiles: Vec<Tile>,
}

/// Adds behaviour to an element, such as a drag handle on a bullet.
type Decorate = Box<dyn FnOnce(Stateful<Div>) -> AnyElement>;

/// The chrome around one block's text: nesting guides, the collapse arrow on hover and the bullet.
#[derive(IntoElement)]
pub struct BlockRow {
    id: ElementId,
    depth: usize,
    has_children: bool,
    collapsed: bool,
    spacer: bool,
    on_toggle: Handler,
    body: AnyElement,
    bullet: Option<Decorate>,
    number: Option<usize>,
    line_scale: f32,
    document: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl NavRow {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon: None,
            label: label.into(),
            active: false,
            dimmed: false,
            trailing: None,
            on_click: None,
            menu: None,
        }
    }

    /// The leading icon, tinted `color`, or the accent when active and muted otherwise when `None`.
    pub fn icon(mut self, name: impl Into<SharedString>, color: Option<Hsla>) -> Self {
        self.icon = Some((name.into(), color));
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }

    /// An element at the end of the row, shown on hover of the row's group `nav`.
    pub fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// The menu a right-click on the row opens.
    pub fn context_menu(mut self, menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }
}

impl RenderOnce for NavRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let active = self.active;
        let row = row(self.id, &palette, active)
            .group("nav")
            .when(self.dimmed, |row| row.opacity(0.5))
            .when_some(self.icon, |row, (name, color)| {
                let color = color.unwrap_or(if active { palette.accent } else { palette.muted });
                row.child(icon(&name, color, 15.))
            })
            .when_some(whole_name(&self.label), |row, whole| row.tooltip(whole))
            .child(page_name(self.label).flex_1())
            .when_some(self.trailing, |row, trailing| row.child(trailing))
            .when_some(self.on_click, |row, handler| row.on_click(move |event, window, cx| handler(event, window, cx)));
        match self.menu {
            Some(menu) => row.context_menu(move |popup, window, cx| menu(popup, window, cx)).into_any_element(),
            None => row.into_any_element(),
        }
    }
}

impl Section {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            hint: SharedString::default(),
            rows: Vec::new(),
            footer: None,
        }
    }

    /// What the section says while it has no rows.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = hint.into();
        self
    }

    pub fn rows(mut self, rows: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.rows.extend(rows.into_iter().map(IntoElement::into_any_element));
        self
    }

    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }
}

impl RenderOnce for Section {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let empty = self.rows.is_empty() && !self.hint.is_empty();
        v_stack()
            .gap_0p5()
            .child(div().px_2().pb_1().child(label(&self.title, &palette)))
            .when(empty, |stack| stack.child(div().px_2().text_size(ui(13.)).text_color(palette.faint).child(self.hint)))
            .children(self.rows)
            .children(self.footer)
    }
}

impl Tab {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            active: false,
            on_click: None,
        }
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Tab {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let active = self.active;
        div()
            .id(self.id)
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .text_size(ui(13.))
            .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
            .text_color(if active { palette.ink } else { palette.muted })
            .when(active, |tab| tab.bg(palette.plate))
            .hover(|tab| tab.bg(palette.plate))
            .child(self.label)
            .when_some(self.on_click, |tab, handler| tab.on_click(move |event, window, cx| handler(event, window, cx)))
    }
}

impl ToolButton {
    pub fn new(id: impl Into<ElementId>, icon: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon: icon.into(),
            enabled: true,
            active: false,
            tooltip: None,
            on_click: None,
        }
    }

    /// The tool's name, shown when the pointer rests on it.
    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Marks the tool as the one in use, such as the chosen pen.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ToolButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let enabled = self.enabled;
        div()
            .id(self.id)
            .test_support()
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(2.))
            .when(enabled, |tool| tool.cursor_pointer().hover(move |tool| tool.bg(palette.plate)))
            .when(!enabled, |tool| tool.opacity(0.35))
            .when(self.active, |tool| tool.bg(palette.plate))
            .child(icon(&self.icon, if self.active { palette.accent } else { palette.muted }, 16.))
            .when_some(self.tooltip, |tool, tip| {
                tool.tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
            })
            .when_some(self.on_click.filter(|_| enabled), |tool, handler| {
                tool.on_click(move |event, window, cx| handler(event, window, cx))
            })
    }
}

impl HoverTools {
    pub fn new(id: impl Into<ElementId>, content: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            content: content.into_any_element(),
            figure: None,
            copy: None,
            expand: None,
            export: None,
            align: None,
            annotate: None,
            edit: None,
        }
    }

    /// Centres the tools over the figure in the content, `width` pixels wide at `align`, rather than
    /// over the whole content.
    pub fn over(mut self, width: f32, align: Align) -> Self {
        self.figure = Some((width, align));
        self
    }

    /// Copies the block, as an image or as text: `what` names it in the tooltip, such as `Copy Image`.
    pub fn copy(mut self, what: &'static str, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.copy = Some(ToolButton::new("copy", "copy").tooltip(what).on_click(handler).into_any_element());
        self
    }

    /// Shows the block over the whole window, or opens it with its own app: `what` names how.
    pub fn expand(mut self, what: &'static str, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        let icon = if what == "Expand" { "maximize-2" } else { "external-link" };
        self.expand = Some(ToolButton::new("expand", icon).tooltip(what).on_click(handler).into_any_element());
        self
    }

    /// Saves the block as a file, usually a button with a menu of formats; see [`menu_tool`].
    pub fn export(mut self, tool: impl IntoElement) -> Self {
        self.export = Some(tool.into_any_element());
        self
    }

    /// Places a figure across its column, a button with a menu of placements.
    pub fn align(mut self, tool: impl IntoElement) -> Self {
        self.align = Some(tool.into_any_element());
        self
    }

    /// Opens the block to draw on it.
    pub fn annotate(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.annotate = Some(ToolButton::new("annotate", "pen").tooltip("Annotate").on_click(handler).into_any_element());
        self
    }

    /// Opens the block's source for editing.
    pub fn edit(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.edit = Some(ToolButton::new("edit-source", "square-pen").tooltip("Edit Source").on_click(handler).into_any_element());
        self
    }
}

impl RenderOnce for HoverTools {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let tools = [self.copy, self.expand, self.export, self.align, self.annotate, self.edit].into_iter().flatten();
        let tools = h_stack()
            .id("hover-tools")
            .test_support()
            .flex_none()
            .gap_0p5()
            .p_0p5()
            .rounded_md()
            .bg(palette.ground)
            .border_1()
            .border_color(palette.rule)
            .opacity(0.)
            .group_hover("hover-tools", |tools| tools.opacity(1.))
            // A Press on a Tool Stays There, So the Content Below Does Not Also Take It and Open for Editing.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(tools);
        let row = match self.figure {
            Some((width, align)) => figure::over(width, align, tools),
            None => div().flex().justify_center().child(tools),
        };
        div().id(self.id).relative().group("hover-tools").child(self.content).child(row.absolute().top_1().left_0().right_0())
    }
}

/// A toolbar button the size of a [`ToolButton`] that opens `menu` below it, such as Export with
/// its formats.
pub fn menu_tool(
    id: impl Into<ElementId>, name: &str, tooltip: &'static str,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static, cx: &App,
) -> AnyElement {
    use gpui_kit::component::button::{Button, ButtonRounded, ButtonVariants};
    use gpui_kit::component::menu::DropdownMenu;
    let palette = Palette::get(cx);
    Button::new(id)
        .ghost()
        .rounded(ButtonRounded::Size(px(2.)))
        .tooltip(tooltip)
        .child(icon(name, palette.muted, 16.))
        .size(px(28.))
        .p_0()
        .dropdown_menu_with_anchor(Anchor::TopRight, menu)
        .into_any_element()
}

impl Disclosure {
    pub fn new(id: impl Into<ElementId>, open: bool, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            open,
            text: text.into(),
            on_click: None,
        }
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Disclosure {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        h_stack()
            .id(self.id)
            .test_support()
            .gap_2()
            .cursor_pointer()
            .child(icon(if self.open { "chevron-down" } else { "chevron-right" }, palette.muted, 14.))
            .child(div().font_family(serif_family()).text_size(ui(16.)).font_weight(FontWeight::MEDIUM).child(self.text))
            .when_some(self.on_click, |row, handler| row.on_click(move |event, window, cx| handler(event, window, cx)))
    }
}

impl Card {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            title_size: 14.,
            raised: false,
            on_title: None,
            action: None,
            children: Vec::new(),
        }
    }

    /// A display-size slab title on the page ground, for a page shown side by side.
    pub fn page(mut self) -> Self {
        self.title_size = 18.;
        self.raised = true;
        self
    }

    pub fn on_title(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_title = Some(Rc::new(handler));
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }
}

impl ParentElement for Card {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Card {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let page = self.raised;
        let title = div()
            .id("title")
            .flex_1()
            .cursor_pointer()
            .when(page, |title| title.font_family(serif_family()).text_size(ui(self.title_size)).font_weight(FontWeight::SEMIBOLD))
            .when(!page, |title| title.font_weight(FontWeight::MEDIUM).text_color(palette.link))
            .hover(move |title| if page { title.text_color(palette.link) } else { title.underline() })
            .child(self.title)
            .when_some(self.on_title, |title, handler| title.on_click(move |event, window, cx| handler(event, window, cx)));
        v_stack()
            .id(self.id)
            .gap_1()
            .px_4()
            .py_3()
            .rounded(px(2.))
            .bg(if page { palette.ground } else { palette.sidebar })
            .border_1()
            .border_color(palette.rule)
            .child(h_stack().pb_1().child(title).children(self.action))
            .children(self.children)
    }
}

impl Chip {
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>, count: usize) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            count,
            on_click: None,
        }
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        h_stack()
            .id(self.id)
            .gap_2()
            .px_3()
            .py_1()
            .rounded(px(2.))
            .border_1()
            .border_color(palette.rule)
            .cursor_pointer()
            .hover(move |chip| chip.bg(palette.plate))
            .child(div().text_color(palette.bronze).child(self.text))
            .child(div().font_family(mono_family()).text_xs().text_color(palette.faint).child(self.count.to_string()))
            .when_some(self.on_click, |chip, handler| chip.on_click(move |event, window, cx| handler(event, window, cx)))
    }
}

impl BlockError {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            detail: None,
            steps: Vec::new(),
            actions: Vec::new(),
        }
    }

    /// The error as the parser or decoder gave it, shown in the monospace font.
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// The next step of the fix, a sentence the reader can follow.
    pub fn step(mut self, step: impl Into<SharedString>) -> Self {
        self.steps.push(step.into());
        self
    }

    /// A button for a fix the app can do, such as Edit Source or Delete Block.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
}

impl RenderOnce for BlockError {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let numbered = self.steps.len() > 1;
        h_stack()
            .id(self.id)
            .items_start()
            .w_full()
            .gap_3()
            .px_4()
            .py_3()
            .rounded_md()
            .border_1()
            .border_color(palette.danger.opacity(0.45))
            .bg(palette.danger.opacity(0.06))
            .text_size(ui(13.))
            .child(div().pt(px(2.)).child(icon("circle-alert", palette.danger, 16.)))
            .child(
                v_stack()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(palette.ink).child(self.title))
                    .when_some(self.detail, |card, detail| {
                        card.child(
                            div()
                                .px_2()
                                .py_1p5()
                                .rounded(px(3.))
                                .bg(palette.plate)
                                .font_family(mono_family())
                                .text_size(ui(12.))
                                .text_color(palette.danger)
                                .child(detail),
                        )
                    })
                    .when(!self.steps.is_empty(), |card| {
                        card.child(v_stack().gap_1().text_color(palette.muted).children(self.steps.into_iter().enumerate().map(
                            |(index, step)| {
                                let marker = if numbered { format!("{}.", index + 1) } else { "•".to_owned() };
                                h_stack()
                                    .items_start()
                                    .gap_2()
                                    .child(div().w(ui(16.)).flex_shrink_0().text_color(palette.faint).child(marker))
                                    .child(div().flex_1().min_w_0().child(step))
                            },
                        )))
                    })
                    .when(!self.actions.is_empty(), |card| card.child(h_stack().flex_wrap().gap_2().pt_1().children(self.actions))),
            )
    }
}

impl Tile {
    /// A tile built for the width of its column, such as an image sized to fill it, and
    /// `height(width)` tall when its column is `width` wide.
    pub fn sized(build: impl FnOnce(f32) -> AnyElement + 'static, height: impl Fn(f32) -> f32 + 'static) -> Self {
        Self {
            build: Box::new(build),
            height: Box::new(height),
        }
    }
}

impl Masonry {
    /// Columns at least `min_column` and at most `max_column` wide, `gap` apart; `width` keeps the
    /// laid-out width between frames, so the owner keeps one per place the masonry is shown.
    pub fn new(id: impl Into<ElementId>, width: Rc<Cell<f32>>, min_column: f32, max_column: f32, gap: f32) -> Self {
        Self {
            id: id.into(),
            width,
            min_column,
            max_column,
            gap,
            align: kastalia_domain::layout::Align::Left,
            tiles: Vec::new(),
        }
    }

    /// Where the columns sit across the width when they do not fill it; left unless set.
    pub fn align(mut self, align: kastalia_domain::layout::Align) -> Self {
        self.align = align;
        self
    }

    pub fn tiles(mut self, tiles: impl IntoIterator<Item = Tile>) -> Self {
        self.tiles.extend(tiles);
        self
    }
}

impl RenderOnce for Masonry {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        // Before the First Layout the Width Is Unknown: Guess a Column's Worth, Then Lay Out Again.
        let known = self.width.get();
        let width = if known > 0. { known } else { self.max_column };
        let (columns, column) = masonry_columns(width, self.min_column, self.max_column, self.gap, self.tiles.len());
        let heights: Vec<f32> = self.tiles.iter().map(|tile| (tile.height)(column) + self.gap).collect();
        let placed = masonry_place(&heights, columns);
        let mut tiles: Vec<Option<AnyElement>> = self.tiles.into_iter().map(|tile| Some((tile.build)(column))).collect();
        let measured = self.width.clone();
        crate::figure::justify(h_stack(), self.align)
            .id(self.id)
            .relative()
            .w_full()
            .items_start()
            .gap(px(self.gap))
            .child(
                canvas(
                    move |bounds, window, _| {
                        let width = bounds.size.width.as_f32();
                        if (measured.get() - width).abs() > 0.5 {
                            measured.set(width);
                            window.refresh();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(placed.into_iter().map(|indices| {
                v_stack()
                    .w(px(column))
                    .flex_shrink_0()
                    .gap(px(self.gap))
                    .children(indices.into_iter().filter_map(|index| tiles[index].take()))
            }))
    }
}

impl BlockRow {
    pub fn new(id: impl Into<ElementId>, depth: usize, body: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            depth,
            has_children: false,
            collapsed: false,
            spacer: false,
            on_toggle: Rc::new(|_, _, _| {}),
            body: body.into_any_element(),
            bullet: None,
            number: None,
            line_scale: 1.,
            document: false,
        }
    }

    /// Lays the block out as a paragraph of a document page: no nesting guides, a bullet that shows
    /// only on hover (still a drag handle and menu), and paragraph spacing. Numbers and a collapsed
    /// block's bullet stay, since they carry meaning.
    pub fn document(mut self, document: bool) -> Self {
        self.document = document;
        self
    }

    /// How much taller than a line of body text the block's first line is, such as a heading's, so
    /// the arrow and bullet stay centred on it.
    pub fn line_scale(mut self, scale: f32) -> Self {
        self.line_scale = scale;
        self
    }

    /// Marks an item of a numbered list: its number shows in place of the bullet's dot.
    pub fn number(mut self, number: Option<usize>) -> Self {
        self.number = number;
        self
    }

    /// Adds behaviour to the bullet, such as making it a drag handle.
    pub fn bullet(mut self, decorate: impl FnOnce(Stateful<Div>) -> AnyElement + 'static) -> Self {
        self.bullet = Some(Box::new(decorate));
        self
    }

    /// Marks a block with children; `collapsed` hides them, and the arrow calls `on_toggle`.
    pub fn children(mut self, collapsed: bool, on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.has_children = true;
        self.collapsed = collapsed;
        self.on_toggle = Rc::new(on_toggle);
        self
    }

    /// Marks an empty block used for spacing: its bullet shows only on hover, so it reads as a gap.
    pub fn spacer(mut self, spacer: bool) -> Self {
        self.spacer = spacer;
        self
    }
}

impl RenderOnce for BlockRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let parent = self.has_children;
        let collapsed = parent && self.collapsed;
        let toggle = self.on_toggle;
        let guides = if self.document { Vec::new() } else { indent_guides(self.depth, &palette) };
        let hidden = self.spacer || (self.document && self.number.is_none() && !collapsed);
        let arrow =
            div().id("arrow").w(px(ARROW)).h(line_px(cx) * self.line_scale).flex().items_center().justify_center().flex_shrink_0().when(
                parent,
                |arrow| {
                    let toggle = toggle.clone();
                    arrow
                        .cursor_pointer()
                        .opacity(0.)
                        .group_hover("block", |style| style.opacity(1.))
                        .child(icon(if collapsed { "chevron-right" } else { "chevron-down" }, palette.muted, 13.))
                        .on_click(move |event, window, cx| toggle(event, window, cx))
                },
            );
        let bullet =
            div().id("bullet").w(px(BULLET)).h(line_px(cx) * self.line_scale).flex().items_center().justify_center().flex_shrink_0().child(
                div()
                    .size(px(16.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(collapsed, |halo| halo.bg(palette.plate))
                    .when(hidden, |halo| halo.opacity(0.).group_hover("block", |style| style.opacity(1.)))
                    .when(self.number.is_none(), |halo| {
                        halo.child(div().size(px(6.)).rounded_full().bg(if collapsed { palette.ink } else { palette.faint }))
                    })
                    .when_some(self.number, |halo, number| {
                        halo.child(
                            div()
                                .text_size(ui(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if collapsed { palette.ink } else { palette.muted })
                                .whitespace_nowrap()
                                .child(format!("{number}.")),
                        )
                    }),
            );
        let bullet = match self.bullet {
            Some(decorate) => decorate(bullet),
            None => bullet.into_any_element(),
        };
        div()
            .id(self.id)
            .test_support()
            .group("block")
            .relative()
            .flex()
            .flex_row()
            .items_start()
            .pl(px(self.depth as f32 * INDENT))
            .py(px(if self.document { 4. } else { 1. }))
            .children(guides)
            .child(arrow)
            .child(bullet)
            .child(div().flex_1().min_w_0().pl(px(TEXT_GAP)).child(self.body))
    }
}

impl LongList {
    /// `rows` builds the rows in a range of `0..count`; each must be `row_height` tall.
    pub fn new(
        id: impl Into<ElementId>, count: usize, row_height: f32,
        rows: impl Fn(std::ops::Range<usize>, &mut Window, &mut App) -> Vec<AnyElement> + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            count,
            row_height,
            visible: 8,
            reserved: None,
            empty: SharedString::default(),
            framed: true,
            scroll: None,
            rows: Box::new(rows),
        }
    }

    /// How many rows show before the list scrolls.
    pub fn visible(mut self, visible: usize) -> Self {
        self.visible = visible.max(1);
        self
    }

    /// Shows as many rows as fit the window's height less `reserved`, for a list that is a page's
    /// main content.
    pub fn fill_window(mut self, reserved: f32) -> Self {
        self.reserved = Some(reserved);
        self
    }

    /// What shows when there are no rows, such as "No graph matches the filter."
    pub fn empty(mut self, empty: impl Into<SharedString>) -> Self {
        self.empty = empty.into();
        self
    }

    /// Leaves out the border, for a list that is a page's main table.
    pub fn unframed(mut self) -> Self {
        self.framed = false;
        self
    }

    /// Keeps the scroll position in `scroll`, so it survives the list being rebuilt.
    pub fn track_scroll(mut self, scroll: &UniformListScrollHandle) -> Self {
        self.scroll = Some(scroll.clone());
        self
    }
}

impl RenderOnce for LongList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let visible = match self.reserved {
            Some(reserved) => {
                let rem = window.rem_size();
                let room = f32::from(window.viewport_size().height - ui(reserved).to_pixels(rem));
                (room / f32::from(ui(self.row_height).to_pixels(rem))).floor().max(3.) as usize
            }
            None => self.visible,
        };
        let rows = self.count.min(visible).max(1);
        let height = ui(self.row_height * rows as f32);
        let body = if self.count == 0 {
            div()
                .h(height)
                .flex()
                .items_center()
                .justify_center()
                .px_4()
                .text_size(ui(13.))
                .text_color(palette.muted)
                .child(self.empty)
                .into_any_element()
        } else {
            let render = self.rows;
            uniform_list(self.id, self.count, move |range, window, cx| render(range, window, cx))
                .w_full()
                .when_some(self.scroll, |list, scroll| list.track_scroll(&scroll))
                .h(height)
                .into_any_element()
        };
        div().w_full().when(self.framed, |frame| frame.border_1().border_color(palette.rule).rounded_md().overflow_hidden()).child(body)
    }
}

impl ListRow {
    /// The row at `index` of its list; rows after the first draw a rule above them.
    pub fn new(index: usize, title: impl Into<SharedString>) -> Self {
        Self {
            index,
            title: title.into(),
            badge: None,
            detail: None,
            leading: None,
            trailing: Vec::new(),
        }
    }

    pub fn badge(mut self, badge: impl Into<SharedString>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn leading(mut self, leading: impl IntoElement) -> Self {
        self.leading = Some(leading.into_any_element());
        self
    }

    pub fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing.push(trailing.into_any_element());
        self
    }
}

impl RenderOnce for ListRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let badge = self.badge.map(|badge| {
            div().flex_shrink_0().px_1p5().rounded_sm().bg(palette.plate).text_size(ui(11.)).text_color(palette.muted).child(badge)
        });
        h_stack()
            .h(ui(LIST_ROW))
            .w_full()
            .px_3()
            .gap_3()
            .when(self.index > 0, |row| row.border_t_1().border_color(palette.rule))
            .children(self.leading)
            .child(
                v_stack()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_stack()
                            .gap_2()
                            .min_w_0()
                            .child(div().min_w_0().truncate().text_size(ui(14.)).text_color(palette.ink).child(self.title))
                            .children(badge),
                    )
                    .when_some(self.detail, |text, detail| {
                        text.child(div().min_w_0().truncate().text_size(ui(12.)).text_color(palette.muted).child(detail))
                    }),
            )
            .children(self.trailing)
    }
}

impl Table {
    /// `rows` builds the rows in a range of `0..count`, each with a cell per column.
    pub fn new(
        id: impl Into<ElementId>, columns: Vec<Column>, count: usize, row_height: f32,
        rows: impl Fn(std::ops::Range<usize>, &mut Window, &mut App) -> Vec<TableRow> + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            columns,
            count,
            row_height,
            reserved: None,
            empty: SharedString::default(),
            rows: Box::new(rows),
        }
    }

    /// Shows as many rows as fit the window's height less `reserved`, for a table that is a page's
    /// main content. `reserved` counts the header row too.
    pub fn fill_window(mut self, reserved: f32) -> Self {
        self.reserved = Some(reserved);
        self
    }

    /// What shows when there are no rows.
    pub fn empty(mut self, empty: impl Into<SharedString>) -> Self {
        self.empty = empty.into();
        self
    }
}

impl RenderOnce for Table {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::get(cx);
        let layout: Rc<[(Option<f32>, bool)]> = self.columns.iter().map(|column| (column.width, column.end)).collect();
        let header = h_stack().w_full().px_1().pb_1().border_b_1().border_color(palette.rule).children(
            self.columns.into_iter().enumerate().map(|(index, column)| {
                let arrow =
                    column.sorted.map(|descending| icon(if descending { "chevron-down" } else { "chevron-up" }, palette.muted, 12.));
                table_cell(column.width, column.end)
                    .id(("column", index))
                    .gap_1()
                    .child(label(&column.title, &palette).truncate())
                    .children(arrow)
                    .when_some(column.on_sort, |title, handler| {
                        title.cursor_pointer().on_click(move |event, window, cx| handler(event, window, cx))
                    })
            }),
        );
        let (render, row_height) = (self.rows, self.row_height);
        let mut list = LongList::new(self.id, self.count, row_height, move |range, window, cx| {
            let palette = Palette::get(cx);
            render(range, window, cx).into_iter().map(|row| row.layout(&layout, row_height, &palette)).collect()
        })
        .unframed()
        .empty(self.empty);
        if let Some(reserved) = self.reserved {
            list = list.fill_window(reserved);
        }
        v_stack().w_full().child(header).child(list)
    }
}

impl Column {
    /// A column that takes the room the fixed-width columns leave.
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            width: None,
            end: false,
            sorted: None,
            on_sort: None,
        }
    }

    /// A fixed width, which grows with the text size.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Aligns the title and the cells to the column's end, for numbers.
    pub fn end(mut self) -> Self {
        self.end = true;
        self
    }

    /// Marks the column as the one the table sorts by, with `descending` picking the arrow.
    pub fn sorted(mut self, sorted: Option<bool>) -> Self {
        self.sorted = sorted;
        self
    }

    /// What a click on the title does, usually sorting by the column.
    pub fn on_sort(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_sort = Some(Rc::new(handler));
        self
    }
}

impl TableRow {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            cells: Vec::new(),
            on_click: None,
            menu: None,
        }
    }

    /// The next cell, in column order.
    pub fn cell(mut self, cell: impl IntoElement) -> Self {
        self.cells.push(cell.into_any_element());
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// The menu a right-click on the row opens.
    pub fn context_menu(mut self, menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static) -> Self {
        self.menu = Some(Rc::new(menu));
        self
    }

    /// The row with each cell in its column's width.
    fn layout(self, columns: &[(Option<f32>, bool)], height: f32, palette: &Palette) -> AnyElement {
        let palette = *palette;
        let clickable = self.on_click.is_some();
        let mut cells = self.cells.into_iter();
        let row = h_stack()
            .id(self.id)
            .w_full()
            .h(ui(height))
            .px_1()
            .border_b_1()
            .border_color(palette.rule)
            .children(columns.iter().map(|&(width, end)| table_cell(width, end).children(cells.next())))
            .when(clickable, |row| row.cursor_pointer().hover(move |row| row.bg(palette.plate)))
            .when_some(self.on_click, |row, handler| row.on_click(move |event, window, cx| handler(event, window, cx)));
        match self.menu {
            Some(menu) => row.context_menu(move |popup, window, cx| menu(popup, window, cx)).into_any_element(),
            None => row.into_any_element(),
        }
    }
}

/* === Public Functions === */

/// Whether every word of a search `query` appears in one of `fields`, ignoring case: how every
/// long list filters.
pub fn matches_words(query: &str, fields: &[&str]) -> bool {
    let haystack = fields.join(" ").to_lowercase();
    query.split_whitespace().all(|word| haystack.contains(&word.to_lowercase()))
}

/// How many columns a masonry `width` wide shows, and how wide each is: as many as fit at least
/// `min` wide with `gap` between them, never more than there are `tiles`, each at most `max` wide.
pub fn masonry_columns(width: f32, min: f32, max: f32, gap: f32, tiles: usize) -> (usize, f32) {
    let fit = ((width + gap) / (min + gap)).floor().max(1.) as usize;
    let columns = fit.min(tiles.max(1));
    let column = ((width - gap * (columns - 1) as f32) / columns as f32).min(max).max(1.);
    (columns, column)
}

/// Shares tiles of these `heights` out between `columns`, across first: each tile goes to the
/// column that is shortest so far, the leftmost on a tie. Returns the tile indices per column.
pub fn masonry_place(heights: &[f32], columns: usize) -> Vec<Vec<usize>> {
    let columns = columns.max(1);
    let mut placed = vec![Vec::new(); columns];
    let mut tall = vec![0f32; columns];
    for (index, height) in heights.iter().enumerate() {
        let shortest = (0..columns).fold(0, |best, column| if tall[column] < tall[best] - 0.01 { column } else { best });
        placed[shortest].push(index);
        tall[shortest] += height;
    }
    placed
}

/// The nesting guides of a row `depth` levels deep: a line under each ancestor's bullet. Rows
/// that are not drawn by `BlockRow`, such as a gallery of file blocks, draw them to line up.
pub fn indent_guides(depth: usize, palette: &Palette) -> Vec<Div> {
    (0..depth)
        .map(|level| div().absolute().top_0().bottom_0().left(px(level as f32 * INDENT + ARROW + BULLET / 2.)).w_px().bg(palette.rule))
        .collect()
}

/// A Lucide icon from the bundled assets, tinted.
pub fn icon(name: &str, color: Hsla, size: f32) -> Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).size(ui(size)).flex_shrink_0().text_color(color)
}

/// What stands between two steps of a breadcrumb: the toolbar's and a zoomed block's trail both use
/// it. It is the namespace divider, a `/` with a space on each side, the spaces coming from the gap of
/// the row it sits in.
pub fn crumb_separator(palette: &Palette) -> Div {
    div().flex_shrink_0().text_color(palette.faint).child(kastalia_domain::namespace::SEPARATOR.to_string())
}

/// A small mono caption in the technical-label register.
/// A small caption, shown as written: interface captions are in Title Case.
pub fn label(text: &str, palette: &Palette) -> Div {
    div().text_size(ui(12.)).font_weight(FontWeight::MEDIUM).text_color(palette.faint).child(text.to_owned())
}

pub fn h_stack() -> Div {
    div().flex().flex_row().items_center()
}

pub fn v_stack() -> Div {
    div().flex().flex_col()
}

/* === Private Functions === */

/// The toolbar over a PDF or a book: the contents button, the title and the controls on one row, which
/// go under the title only where the pane is too narrow for both.
pub(crate) fn reader_toolbar(contents: ToolButton, title: impl Into<SharedString>, controls: Vec<AnyElement>) -> Div {
    h_stack()
        .w_full()
        .flex_wrap()
        .gap_x_2()
        .px_2()
        .py_1()
        .child(
            h_stack()
                .flex_1()
                .min_w(ui(120.))
                .gap_1()
                .child(contents)
                .child(div().flex_1().min_w_0().truncate().text_size(ui(13.)).font_weight(FontWeight::MEDIUM).child(title.into())),
        )
        .child(h_stack().flex_wrap().max_w_full().gap_0p5().children(controls))
}

/// The find row that opens under a reader's toolbar: the field, what was found and the steps through it.
pub(crate) fn reader_find(input: AnyElement, found: Option<String>, steps: [ToolButton; 3], palette: &Palette) -> Div {
    h_stack()
        .w_full()
        .gap_2()
        .px_2()
        .pb_1p5()
        .child(div().flex_1().min_w_0().child(input))
        .children(found.map(|found| div().text_size(ui(12.)).text_color(palette.muted).whitespace_nowrap().child(found)))
        .children(steps)
}

/// A page's shown title on one line. Where it does not fit, a namespaced title is cut at its start, as
/// `…Stations / Telemetry`, since the pages filed under one parent differ only at their end.
pub(crate) fn page_name(title: impl Into<SharedString>) -> Div {
    let title = title.into();
    let namespaced = is_namespaced(&title);
    div().min_w_0().truncate().when(namespaced, |name| name.text_ellipsis_start()).child(title)
}

/// The tooltip that shows a namespaced title whole, for where [`page_name`] may cut it.
pub(crate) fn whole_name(title: &SharedString) -> Option<impl Fn(&mut Window, &mut App) -> AnyView + 'static> {
    let title = is_namespaced(title).then(|| title.clone())?;
    Some(move |window: &mut Window, cx: &mut App| gpui_kit::component::tooltip::Tooltip::new(title.clone()).build(window, cx))
}

fn is_namespaced(title: &str) -> bool {
    title.contains(kastalia_domain::namespace::DIVIDER)
}

/// The shared shape of clickable rows.
fn row(id: ElementId, palette: &Palette, active: bool) -> Stateful<Div> {
    let palette = *palette;
    h_stack()
        .id(id)
        .gap_2()
        .px_2()
        .h(px(30.))
        .rounded(px(2.))
        .cursor_pointer()
        .text_size(ui(13.5))
        .when(active, |row| row.bg(palette.plate).font_weight(FontWeight::MEDIUM))
        .hover(move |row| row.bg(palette.plate))
}

/// The box of one table cell, in a header or a row: a fixed width or the room left, padded the same
/// in both so titles line up with values.
fn table_cell(width: Option<f32>, end: bool) -> Div {
    h_stack()
        .h_full()
        .px_2()
        .overflow_hidden()
        .map(|cell| match width {
            Some(width) => cell.w(ui(width)).flex_none(),
            None => cell.flex_1().min_w_0(),
        })
        .when(end, |cell| cell.justify_end())
}

/* === Tests === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn masonry_fits_columns_to_the_width_and_the_tiles() {
        // Three 200-wide columns fit 640 with 12 between them; two tiles need only two.
        assert_eq!(masonry_columns(640., 200., 480., 12., 9).0, 3);
        assert_eq!(masonry_columns(640., 200., 480., 12., 2), (2, 314.));
        // One tile stays at most the widest column, and a narrow masonry still has one column.
        assert_eq!(masonry_columns(1000., 200., 480., 12., 1), (1, 480.));
        assert_eq!(masonry_columns(120., 200., 480., 12., 4), (1, 120.));
    }

    #[::core::prelude::v1::test]
    fn masonry_fills_across_first_then_the_shortest_column() {
        // The first row reads left to right; the fourth tile goes under the shortest, the second.
        assert_eq!(masonry_place(&[300., 100., 200., 50.], 3), vec![vec![0], vec![1, 3], vec![2]]);
        // Equal tiles wrap row by row.
        assert_eq!(masonry_place(&[10.; 5], 2), vec![vec![0, 2, 4], vec![1, 3]]);
        assert_eq!(masonry_place(&[], 0), vec![Vec::<usize>::new()]);
    }

    #[::core::prelude::v1::test]
    fn only_a_namespaced_name_is_cut_at_its_start() {
        assert!(is_namespaced("Projects / Parnassus Stations / Telemetry"));
        assert!(!is_namespaced("and/or") && !is_namespaced("Parnassus Stations"));
        assert!(whole_name(&"Projects / Telemetry".into()).is_some() && whole_name(&"Telemetry".into()).is_none());
    }
}

/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Graph View: every page as a circle, and lines for references, tags and namespaces, over the whole
// main column. It is a board like the others (see `board`): the wheel zooms around the pointer, a
// drag pans and Fit shows everything. The bar above it holds the filters, remembered per graph: a
// filter line in the query language for anything the graph itself names, and switches for the kinds
// every graph has: journal days, tags and pages without links. A circle opens its page, and its
// right-click menu hides it or its namespace by adding a term to that line.
//
// Hovering a circle lights the lines that lead away from it like the myelin sheath of a nerve: light
// runs outwards line by line, thinner and fainter with each, and rests after the last. The canvas
// paints it all, so a resting graph costs nothing.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

// Third Party Imports
use gpui_kit::component::Sizable;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use crate::board::{self, View};
use crate::components::{h_stack, v_stack};
use crate::graph_layout::{GraphLayout, Kind};
use crate::page_list::Filter;
use crate::page_menu::{page_items, plural};
use crate::settings::GraphFilter;
use crate::theme::{Palette, mono_family, sans_family, ui, zoom};
use kastalia_domain::NodeId;
use kastalia_domain::query::{self, Field};

/* === Constants === */

/// Room around the outermost circles for their labels, in layout units.
const MARGIN: (f32, f32) = (50., 24.);

/// The closest a graph is fitted: a few pages fill the window without turning into a poster.
const MOST_ZOOM: f32 = 2.2;

/// A label's size and line height at normal text size, and the space between it and its circle.
const LABEL_SIZE: f32 = 12.;
const LABEL_LINE: f32 = 17.;
const LABEL_GAP: f32 = 3.;

/// The most characters of a label, unless its circle is under the pointer.
const LABEL_CHARS: usize = 32;

/// The most labels drawn at once.
const MOST_LABELS: usize = 400;

/// How far outside a circle the pointer still finds it.
const GRAB: f32 = 5.;

/// The side of the squares that sort what labels must not cover.
const CELL: f32 = 64.;

/// How many lines are stroked as one path.
const BATCH: usize = 512;

/// How many lines the light of a hovered circle travels, how long each takes, and how bright a
/// circle is that many lines away.
const STEPS: usize = 3;
const HOP: Duration = Duration::from_millis(150);
const GLOW: [f32; STEPS + 1] = [1., 0.5, 0.26, 0.14];

/// The length of a sheath's pieces and of the gaps between them.
const PIECE: f32 = 20.;
const GAP: f32 = 8.;

/// The most pieces drawn at once: beyond them, as around a page everything links to, lines light up
/// without a sheath.
const MOST_PIECES: usize = 4000;

/// How many brightnesses pieces are drawn in, each of them one pair of strokes.
const SHADES: usize = 24;

/* === Macros === */

/* === Type Aliases === */

/// A line's ends in the window.
type Line = (Point<Pixels>, Point<Pixels>);

/// A rectangle (left, top, right, bottom) from the canvas's corner.
type Area = (f32, f32, f32, f32);

/// A line the light runs along: where it starts from the canvas's corner, its direction, its length
/// and the share of it that is lit.
type LitLine = ((f32, f32), (f32, f32), f32, f32);

/* === Structs === */

/// What Graph View keeps between renders.
pub(crate) struct GraphBoard {
    pub filter: Entity<InputState>,
    pub view: Rc<Cell<View>>,

    /// The page under the pointer.
    pub hover: Rc<Cell<Option<NodeId>>>,

    /// When the pointer reached that page, which the light around it runs from.
    since: Rc<Cell<Option<Instant>>>,

    /// The page the left button went down on.
    pressed: Rc<Cell<Option<NodeId>>>,

    /// The layout's extent as last painted, to fit the view again when it changes.
    extent: Rc<Cell<(f32, f32, f32, f32)>>,
}

/// What circles and labels cover of the canvas, sorted into squares, so that a label's place is
/// checked against its surroundings alone.
#[derive(Clone)]
struct Covered {
    size: (f32, f32),
    columns: usize,
    cells: Vec<Vec<Area>>,
}

/// The light around the hovered circle.
struct Light {
    /// The hovered node's position in the layout.
    from: usize,

    /// How many lines away each node is, up to [`STEPS`].
    away: Vec<Option<usize>>,

    /// How many lines the light has travelled.
    front: f32,

    tone: Hsla,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl GraphBoard {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            filter: cx.new(|cx| InputState::new(window, cx).placeholder("Filter: #tag, not namespace: Projects, title words")),
            view: Rc::default(),
            hover: Rc::default(),
            since: Rc::default(),
            pressed: Rc::default(),
            extent: Rc::default(),
        }
    }

    /// Shows the whole graph again at the next paint.
    pub fn refit(&self) {
        let mut view = self.view.get();
        (view.fitted, view.touched) = (false, false);
        self.view.set(view);
    }
}

impl Covered {
    fn new(size: (f32, f32)) -> Self {
        let columns = (size.0 / CELL) as usize + 1;
        let rows = (size.1 / CELL) as usize + 1;
        Self {
            size,
            columns,
            cells: vec![Vec::new(); columns * rows],
        }
    }

    /// The squares `area` reaches into; what lies outside the canvas counts to those at its edge.
    fn around(&self, area: Area) -> impl Iterator<Item = usize> + use<> {
        let (columns, rows) = (self.columns, self.cells.len() / self.columns);
        let square = |at: f32, count: usize| ((at / CELL).max(0.) as usize).min(count - 1);
        let (left, right) = (square(area.0, columns), square(area.2, columns));
        (square(area.1, rows)..=square(area.3, rows)).flat_map(move |row| (left..=right).map(move |column| row * columns + column))
    }

    fn add(&mut self, area: Area) {
        for cell in self.around(area) {
            self.cells[cell].push(area);
        }
    }

    /// Whether nothing covers `area` and it lies inside the canvas.
    fn is_free(&self, area: Area) -> bool {
        self.crowding(area) == 0
    }

    /// How much is in the way of a label at `area`, the canvas's edge included.
    fn crowding(&self, area: Area) -> usize {
        let outside = area.0 < 0. || area.1 < 0. || area.2 > self.size.0 || area.3 > self.size.1;
        usize::from(outside)
            + self.around(area).map(|cell| self.cells[cell].iter().filter(|other| overlap(area, **other)).count()).sum::<usize>()
    }
}

impl Light {
    /// How bright the node is: fainter with every line from the hovered one, and dark until the light
    /// has reached it.
    fn glow(&self, node: usize) -> f32 {
        self.away[node].filter(|away| self.front >= *away as f32).map_or(0., |away| GLOW[away])
    }

    /// For a line between two nodes: whether the light enters it at the second, how many lines away
    /// that end is, and how much of the line is lit.
    fn along(&self, a: usize, b: usize) -> Option<(bool, usize, f32)> {
        let (first, second) = (self.away[a].unwrap_or(usize::MAX), self.away[b].unwrap_or(usize::MAX));
        let away = first.min(second);
        let reach = if away < STEPS { (self.front - away as f32).clamp(0., 1.) } else { 0. };
        (reach > 0.).then_some((second < first, away, reach))
    }
}

impl Outliner {
    /// The open graph's Graph View filters.
    pub(crate) fn graph_filter(&self) -> GraphFilter {
        self.settings.graph_view.get(&self.graph_name).cloned().unwrap_or_default()
    }

    /// Changes the open graph's Graph View filters, remembers them and shows the whole result.
    pub(crate) fn change_graph_filter(&mut self, change: impl FnOnce(&mut GraphFilter), cx: &mut Context<Self>) {
        let mut filter = self.graph_filter();
        change(&mut filter);
        if filter == self.graph_filter() {
            return;
        }
        if filter == GraphFilter::default() {
            self.settings.graph_view.remove(&self.graph_name);
        } else {
            self.settings.graph_view.insert(self.graph_name.clone(), filter);
        }
        self.save_settings();
        self.graph_board.refit();
        cx.notify();
    }

    /// Follows what is typed in the filter line.
    pub(crate) fn on_graph_filter(&mut self, cx: &mut Context<Self>) {
        // The Field Still Holds the Last Graph's Line Until Graph View Opens Again.
        if self.route != Route::Graph {
            return;
        }
        let line = self.graph_board.filter.read(cx).value().to_string();
        self.change_graph_filter(|filter| filter.line = line, cx);
    }

    /// Puts the open graph's remembered filter line in its field, as when Graph View opens.
    pub(crate) fn fill_graph_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.graph_filter().line;
        self.graph_board.hover.set(None);
        self.graph_board.filter.update(cx, |input, cx| {
            if input.value().as_ref() != line.as_str() {
                input.set_value(line, window, cx);
            }
        });
    }

    /// Hides a page, or with [`Field::Namespace`] everything filed under it too, by a term in the
    /// filter line, where it can be read, changed and taken out again.
    fn hide_in_graph(&mut self, field: &Field, page: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.workspace.read(|graph| graph.page_title(page));
        let term = format!("not {} = {}", field.name(), query::page_value(&title));
        self.change_graph_filter(|filter| filter.line = query::narrow(&filter.line, &term), cx);
        self.fill_graph_filter(window, cx);
    }

    /// Clears every filter and shows all pages, journal days included.
    fn show_whole_graph(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change_graph_filter(|filter| *filter = GraphFilter { journals: true, ..GraphFilter::default() }, cx);
        self.fill_graph_filter(window, cx);
    }

    fn zoom_graph(&mut self, factor: Option<f32>, cx: &mut Context<Self>) {
        match factor {
            Some(_) => {
                let mut view = self.graph_board.view.get();
                view.step(factor, self.graph_board.extent.get());
                self.graph_board.view.set(view);
            }
            None => self.graph_board.refit(),
        }
        cx.notify();
    }

    pub(crate) fn render_graph(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let filter = self.graph_filter();
        let line = Filter::parse(&filter.line);
        let layout = self.derived.graph_layout(&self.workspace, &filter, &line);
        let empty = layout.nodes.is_empty();
        let kinds: Vec<(Kind, &'static str)> = [(Kind::Page, "Pages"), (Kind::Tag, "Tags"), (Kind::Journal, "Journals")]
            .into_iter()
            .filter(|(kind, _)| layout.nodes.iter().any(|node| node.kind == *kind))
            .collect();
        let legend = h_stack().absolute().left_4().bottom_3().gap_4().children(kinds.into_iter().map(|(kind, caption)| {
            h_stack()
                .gap_1p5()
                .child(div().size(px(8.)).rounded_full().bg(colour(kind, &palette)))
                .child(div().text_size(ui(12.)).text_color(palette.muted).child(caption))
        }));
        let tools = board::toolbar(palette).absolute().right_4().bottom_3().occlude().child(board::zoom_tools(
            self.graph_board.view.get().zoom,
            palette,
            cx,
            Self::zoom_graph,
        ));
        let (hover, outliner) = (self.graph_board.hover.clone(), cx.entity().downgrade());
        let surface = div()
            .id("graph-surface")
            .test_support()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(self.paint_graph(layout.clone(), cx))
            .child(legend)
            .child(tools)
            .when(empty, |surface| {
                surface.child(
                    v_stack()
                        .absolute()
                        .inset_0()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .child(div().text_size(ui(14.)).text_color(palette.muted).child(if layout.total == 0 {
                            "Pages you create show up here."
                        } else {
                            "The filters hide every page."
                        }))
                        .when(layout.total > 0, |note| {
                            note.child(
                                Button::new("graph-show-all")
                                    .label("Show Everything")
                                    .small()
                                    .outline()
                                    .on_click(cx.listener(|this, _, window, cx| this.show_whole_graph(window, cx))),
                            )
                        }),
                )
            })
            .context_menu(move |menu, _, cx| graph_menu(menu, hover.get(), &outliner, cx));
        v_stack().size_full().child(self.render_graph_bar(&filter, line.problem, &layout, cx)).child(surface)
    }

    /// The bar of filters above the graph.
    fn render_graph_bar(&self, filter: &GraphFilter, problem: Option<String>, layout: &GraphLayout, cx: &mut Context<Self>) -> Div {
        let palette = self.palette;
        let caption = if layout.nodes.len() == layout.total {
            format!("{}, {}", plural(layout.total, "page"), plural(layout.edges.len(), "link"))
        } else {
            format!("{} of {}, {}", layout.nodes.len(), plural(layout.total, "page"), plural(layout.edges.len(), "link"))
        };
        let (journals, untagged, linked_only) = (filter.journals, filter.hide_tags, filter.hide_unlinked);
        v_stack()
            .flex_none()
            .px_4()
            .py_2()
            .gap_1()
            .border_b_1()
            .border_color(palette.rule)
            .child(
                h_stack()
                    .flex_wrap()
                    .gap_x_3()
                    .gap_y_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(ui(240.))
                            .max_w(ui(560.))
                            .child(Input::new(&self.graph_board.filter).small().cleanable(true).text_size(ui(13.))),
                    )
                    .child(
                        Switch::new("graph-journals")
                            .label("Journals")
                            .checked(journals)
                            .small()
                            .on_click(cx.listener(|this, on: &bool, _, cx| this.change_graph_filter(|filter| filter.journals = *on, cx))),
                    )
                    .child(
                        Switch::new("graph-tags")
                            .label("Tags")
                            .checked(!untagged)
                            .small()
                            .on_click(cx.listener(|this, on: &bool, _, cx| this.change_graph_filter(|filter| filter.hide_tags = !*on, cx))),
                    )
                    .child(
                        Switch::new("graph-unlinked").label("Unlinked Pages").checked(!linked_only).small().on_click(
                            cx.listener(|this, on: &bool, _, cx| this.change_graph_filter(|filter| filter.hide_unlinked = !*on, cx)),
                        ),
                    )
                    .child(
                        div()
                            .id("graph-count")
                            .test_support()
                            .ml_auto()
                            .font_family(mono_family())
                            .text_size(ui(12.))
                            .text_color(palette.muted)
                            .child(caption),
                    ),
            )
            .when_some(problem, |bar, problem| bar.child(div().text_size(ui(12.)).text_color(palette.danger).child(problem)))
    }

    /// The canvas: the lines, then the circles, then as many labels as fit without covering each
    /// other. Hovering a circle lights what it leads to, up to [`STEPS`] lines away, and dims the rest.
    fn paint_graph(&self, layout: Rc<GraphLayout>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = self.palette;
        let outliner = cx.entity().downgrade();
        let (view, hover, since, pressed, extent) = (
            self.graph_board.view.clone(),
            self.graph_board.hover.clone(),
            self.graph_board.since.clone(),
            self.graph_board.pressed.clone(),
            self.graph_board.extent.clone(),
        );
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, cx| {
                let mut shown = view.get();
                let (left, top, right, bottom) = layout.extent();
                let around = (left - MARGIN.0, top - MARGIN.1, right + MARGIN.0, bottom + MARGIN.1);
                if extent.replace(around) != around && !shown.touched {
                    shown.fitted = false;
                }
                if shown.follow_up_to((bounds.size.width.as_f32(), bounds.size.height.as_f32()), around, MOST_ZOOM) {
                    // The Toolbar Shows the Zoom the Fit Chose.
                    let outliner = outliner.clone();
                    cx.defer(move |cx| {
                        outliner.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
                view.set(shown);
                let light = hover.get().and_then(|page| {
                    let from = layout.nodes.iter().position(|node| node.page == page)?;
                    let travelled = since.get().map_or(Duration::MAX, |since| since.elapsed());
                    let front = if cx.reduce_motion() { f32::MAX } else { travelled.as_secs_f32() / HOP.as_secs_f32() };
                    Some(Light {
                        from,
                        away: layout.distances(from, STEPS),
                        front,
                        tone: colour(layout.nodes[from].kind, &palette),
                    })
                });
                // Frames Follow Each Other Only While the Light Still Travels.
                if light.as_ref().is_some_and(|light| light.front < STEPS as f32) {
                    window.request_animation_frame();
                }
                let spots = Rc::new(paint(&layout, shown, light.as_ref(), bounds, palette, window, cx));
                board::pointer_pans(window, &hitbox, &view, true);
                board::on_scroll(window, hitbox.clone(), view.clone(), bounds.origin, outliner.clone());
                if hover.get().is_some() && view.get().pan.is_none() {
                    window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                }
                // Registered After the Pan, So a Press on a Circle Reaches These First and Does Not Pan.
                let (moved, moved_view, over) = (hover.clone(), view.clone(), hitbox.clone());
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                    if phase != DispatchPhase::Bubble || moved_view.get().pan.is_some() {
                        return;
                    }
                    let found = if over.is_hovered(window) { spot_at(&spots, event.position) } else { None };
                    if moved.replace(found) != found {
                        since.set(Some(Instant::now()));
                        window.refresh();
                    }
                });
                let (down, down_hover, over) = (pressed.clone(), hover.clone(), hitbox);
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left && over.is_hovered(window) {
                        down.set(down_hover.get());
                        if down_hover.get().is_some() {
                            cx.stop_propagation();
                        }
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                        return;
                    }
                    let Some(page) = pressed.take().filter(|page| hover.get() == Some(*page)) else { return };
                    cx.stop_propagation();
                    outliner
                        .update(cx, |this, cx| {
                            if event.modifiers.shift {
                                this.open_aside(page, cx);
                            } else {
                                this.open(page, window, cx);
                            }
                        })
                        .ok();
                });
            },
        )
        .absolute()
        .size_full()
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// The right-click menu: for a circle, hiding it or its namespace and then its page menu; for the
/// space between, the view.
fn graph_menu(menu: PopupMenu, page: Option<NodeId>, outliner: &WeakEntity<Outliner>, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let Some(page) = page else {
        let (fit, all) = (outliner.clone(), outliner.clone());
        return menu
            .item(PopupMenuItem::new("Fit").on_click(move |_, _, cx| {
                fit.update(cx, |this, cx| this.zoom_graph(None, cx)).ok();
            }))
            .item(PopupMenuItem::new("Show Everything").on_click(move |_, window, cx| {
                all.update(cx, |this, cx| this.show_whole_graph(window, cx)).ok();
            }));
    };
    // The Namespace a Page Heads, Else the One It Is Filed Under.
    let space = outliner.upgrade().and_then(|outliner| {
        outliner.read(cx).workspace.read(|graph| {
            let space = if graph.page_children(page).is_empty() { graph.page_parent(page)? } else { page };
            Some((space, graph.display_title(space)))
        })
    });
    let hide = outliner.clone();
    let menu = menu.item(PopupMenuItem::new("Hide From Graph View").on_click(move |_, window, cx| {
        hide.update(cx, |this, cx| this.hide_in_graph(&Field::Page, page, window, cx)).ok();
    }));
    let menu = match space {
        Some((space, title)) => {
            let hide = outliner.clone();
            menu.item(PopupMenuItem::new(format!("Hide Namespace “{title}”")).on_click(move |_, window, cx| {
                hide.update(cx, |this, cx| this.hide_in_graph(&Field::Namespace, space, window, cx)).ok();
            }))
        }
        None => menu,
    };
    page_items(menu.separator(), page, outliner, cx)
}

fn colour(kind: Kind, palette: &Palette) -> Hsla {
    match kind {
        Kind::Journal => palette.journal,
        Kind::Page => palette.page,
        Kind::Tag => palette.tag,
    }
}

/// A circle's radius: larger with more lines, and growing slower than the zoom, so circles stay
/// readable far out and small close up.
fn radius(degree: usize, zoom: f32) -> f32 {
    (3.6 + (degree as f32).sqrt() * 1.9) * zoom.sqrt().clamp(0.45, 1.5)
}

/// The page whose circle or label is under `at`, the last painted first.
fn spot_at(spots: &[(Bounds<Pixels>, NodeId)], at: Point<Pixels>) -> Option<NodeId> {
    spots.iter().rev().find(|(bounds, _)| bounds.contains(&at)).map(|(_, page)| *page)
}

/// `label` cut to [`LABEL_CHARS`]: a namespaced title at its start, since pages filed under one
/// parent differ only at their end.
fn cut(label: &str) -> SharedString {
    let count = label.chars().count();
    if count <= LABEL_CHARS {
        return label.to_owned().into();
    }
    if label.contains(kastalia_domain::namespace::DIVIDER) {
        return format!("…{}", label.chars().skip(count + 1 - LABEL_CHARS).collect::<String>()).into();
    }
    format!("{}…", label.chars().take(LABEL_CHARS - 1).collect::<String>().trim_end()).into()
}

/// The pieces of the sheath around a line `length` long, lit from its start up to `reach` of it and
/// fading from the glow `from` to the glow `to`: where each starts and ends, and its glow.
fn sheath(length: f32, (from, to): (f32, f32), reach: f32) -> impl Iterator<Item = (f32, f32, f32)> {
    let count = ((length + GAP) / (PIECE + GAP)).round().max(1.);
    let unit = length / count;
    (0..count as usize).map_while(move |piece| {
        let piece = piece as f32;
        let (start, end) = (piece * unit + GAP / 2., ((piece + 1.) * unit - GAP / 2.).min(length * reach));
        (end > start).then_some((start, end, from + (to - from) * (piece + 0.5) / count))
    })
}

/// Paints `layout` at `view` over `bounds`, and returns where each page can be hit: labels, then the
/// circles above them.
fn paint(
    layout: &GraphLayout, view: View, light: Option<&Light>, bounds: Bounds<Pixels>, palette: Palette, window: &mut Window, cx: &mut App,
) -> Vec<(Bounds<Pixels>, NodeId)> {
    let (width, height) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
    // Places From the Canvas's Corner, and Each Circle's Radius.
    let places: Vec<(f32, f32, f32)> = layout
        .nodes
        .iter()
        .map(|node| (view.offset.0 + node.at.0 * view.zoom, view.offset.1 + node.at.1 * view.zoom, radius(node.degree, view.zoom)))
        .collect();
    let to_window = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
    let hovered = light.map(|light| light.from);
    let glow = |node: usize| light.map_or(1., |light| light.glow(node));
    let mut lines = Vec::new();
    // Lit Lines by How Far They Are: Their Lit Start, Direction, Length and Lit Share.
    let mut lit: [Vec<LitLine>; STEPS] = Default::default();
    for &(a, b) in &layout.edges {
        let (from, to) = (places[a], places[b]);
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let length = dx.hypot(dy);
        // Lines End at Each Circle's Edge; Overlapping Circles and Lines Out of Sight Need None.
        let unseen = from.0.max(to.0) < 0. || from.1.max(to.1) < 0. || from.0.min(to.0) > width || from.1.min(to.1) > height;
        let (start, end) = (from.2 + 1.5, to.2 + 1.5);
        if unseen || length <= start + end {
            continue;
        }
        let unit = (dx / length, dy / length);
        let ends = ((from.0 + unit.0 * start, from.1 + unit.1 * start), (to.0 - unit.0 * end, to.1 - unit.1 * end));
        lines.push((to_window(ends.0.0, ends.0.1), to_window(ends.1.0, ends.1.1)));
        if let Some((turned, away, reach)) = light.and_then(|light| light.along(a, b)) {
            let (start_at, unit) = if turned { (ends.1, (-unit.0, -unit.1)) } else { (ends.0, unit) };
            lit[away].push((start_at, unit, length - start - end, reach));
        }
    }
    let mut spots = Vec::new();
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        stroke(window, &lines, 1., LineCap::Butt, palette.faint.opacity(if light.is_some() { 0.2 } else { 0.6 }));
        if let Some(light) = light {
            paint_light(&lit, light.tone, bounds, window);
        }
        let inside = |(x, y, r): (f32, f32, f32)| x + r >= 0. && y + r >= 0. && x - r <= width && y - r <= height;
        let mut circles = Vec::new();
        let mut covered = Covered::new((width, height));
        for (index, node) in layout.nodes.iter().enumerate() {
            let place = places[index];
            if !inside(place) {
                continue;
            }
            let (x, y, r) = place;
            let circle = |r: f32| Bounds::new(to_window(x - r, y - r), size(px(2. * r), px(2. * r)));
            let mut disc = |r: f32, tint: Hsla| window.paint_quad(fill(circle(r), tint).corner_radii(px(r)));
            let bright = glow(index);
            if let Some(light) = light.filter(|_| bright > 0.) {
                disc(r + 6. * bright + 2., light.tone.opacity(0.22 * bright));
                disc(r + 1.5, palette.ground);
            }
            if hovered == Some(index) {
                disc(r + 2., palette.ink);
            }
            disc(r, colour(node.kind, &palette).opacity(0.28 + 0.72 * (bright * 1.5).min(1.)));
            circles.push((circle(r + GRAB), node.page));
            covered.add((x - r, y - r, x + r, y + r));
        }
        let line = LABEL_LINE * zoom(cx);
        for (index, spot, label) in place_labels(layout, &places, light, covered, palette, window, cx) {
            // A Label Sits on the Page Colour, So No Line Crosses Its Text; Lit Lines Shine Through a Little.
            let plate = Bounds::new(to_window(spot.0, spot.1), size(px(spot.2 - spot.0), px(spot.3 - spot.1)));
            window.paint_quad(fill(plate, palette.ground.opacity(if light.is_some() { 0.7 } else { 0.85 })).corner_radii(px(4.)));
            label.paint(to_window(spot.0 + 3., spot.1), px(line), TextAlign::Left, None, window, cx).ok();
            spots.push((plate, layout.nodes[index].page));
        }
        spots.append(&mut circles);
    });
    spots
}

/// The labels to draw, in painting order: whose each is, where it goes and its text, for nodes at
/// `places` whose circles `covered` holds. Every label takes the place it has with nothing hovered, so
/// none moves as the pointer goes from page to page; the hovered page's whole title then goes where
/// it hides least, over the labels it must hide, and its neighbours without a label get one where
/// there is room.
fn place_labels(
    layout: &GraphLayout, places: &[(f32, f32, f32)], light: Option<&Light>, mut covered: Covered, palette: Palette, window: &Window,
    cx: &App,
) -> Vec<(usize, Area, ShapedLine)> {
    let (width, height) = covered.size;
    let scale = zoom(cx);
    let (text, line) = (LABEL_SIZE * scale, LABEL_LINE * scale);
    // Below Its Circle, Else Above, Right or Left of It; Below and Above Stay Inside Sideways.
    let spots_for = |index: usize, wide: f32| {
        let (x, y, r) = places[index];
        let left = (x - wide / 2.).min(width - wide - 4.).max(4.) - 3.;
        let (below, above, beside) = (y + r + LABEL_GAP, y - r - LABEL_GAP - line, y - line / 2.);
        [(left, below), (left, above), (x + r + LABEL_GAP, beside), (x - r - LABEL_GAP - wide - 6., beside)]
            .map(|(left, top)| (left, top, left + wide + 6., top + line))
    };
    let shape = |index: usize, label: SharedString, weight: FontWeight, window: &Window| {
        // The Hovered Page and Its Neighbours Read in Ink, Pages Further Away Fainter.
        let bright = light.map_or(1., |light| light.glow(index));
        let ink = if light.is_some() && bright >= GLOW[1] { palette.ink } else { palette.muted };
        let run = TextRun {
            len: label.len(),
            font: Font { weight, ..font(sans_family()) },
            color: ink.opacity(0.4 + 0.6 * (bright * 1.6).min(1.)),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window.text_system().shape_line(label, px(text), &[run], None)
    };
    let fit = |index: usize, covered: &Covered, window: &Window| {
        let (x, y, r) = places[index];
        if x + r < 0. || y + r < 0. || x - r > width || y - r > height {
            return None;
        }
        let label = cut(&layout.nodes[index].label);
        // A Guess at the Width Rules Out Most Labels of a Crowded Graph Before Any Is Shaped.
        let guess = label.chars().count() as f32 * text * 0.4;
        if !spots_for(index, guess).into_iter().any(|spot| covered.is_free(spot)) {
            return None;
        }
        let shaped = shape(index, label, FontWeight::NORMAL, window);
        let spot = spots_for(index, shaped.width.as_f32()).into_iter().find(|spot| covered.is_free(*spot))?;
        Some((index, spot, shaped))
    };
    let circles = light.map(|_| covered.clone());
    let mut placed: Vec<(usize, Area, ShapedLine)> = Vec::new();
    for &index in &layout.order {
        if placed.len() >= MOST_LABELS {
            break;
        }
        if let Some(label) = fit(index, &covered, window) {
            covered.add(label.1);
            placed.push(label);
        }
    }
    let (Some(light), Some(circles)) = (light, circles) else { return placed };
    placed.retain(|(index, ..)| *index != light.from);
    let title = shape(light.from, layout.nodes[light.from].title.clone(), FontWeight::MEDIUM, window);
    let hides = |spot: Area| (circles.crowding(spot), placed.iter().filter(|(_, other, _)| overlap(spot, *other)).count());
    let Some(spot) = spots_for(light.from, title.width.as_f32()).into_iter().min_by_key(|spot| hides(*spot)) else { return placed };
    placed.retain(|(_, other, _)| !overlap(spot, *other));
    covered.add(spot);
    let mut labelled = vec![false; layout.nodes.len()];
    for (index, ..) in &placed {
        labelled[*index] = true;
    }
    for &index in &layout.order {
        if placed.len() >= MOST_LABELS {
            break;
        }
        if light.away[index] == Some(1)
            && !labelled[index]
            && let Some(label) = fit(index, &covered, window)
        {
            covered.add(label.1);
            placed.push(label);
        }
    }
    placed.push((light.from, spot, title));
    placed
}

fn overlap(a: Area, b: Area) -> bool {
    a.0 < b.2 && a.2 > b.0 && a.1 < b.3 && a.3 > b.1
}

/// Paints the light along `lit` lines: a thin core each, and the pieces of the sheath around it,
/// wider and stronger the brighter they are. The nearest lines get theirs first.
fn paint_light(lit: &[Vec<LitLine>; STEPS], tone: Hsla, bounds: Bounds<Pixels>, window: &mut Window) {
    let mut shades: Vec<Vec<Line>> = vec![Vec::new(); SHADES + 1];
    let mut pieces = 0;
    let seen = bounds.dilate(px(PIECE));
    for (away, lines) in lit.iter().enumerate() {
        let glow = (GLOW[away], GLOW[away + 1]);
        let mut cores = Vec::with_capacity(lines.len());
        for &((x, y), unit, length, reach) in lines {
            let at = |along: f32| bounds.origin + point(px(x + unit.0 * along), px(y + unit.1 * along));
            cores.push((at(0.), at(length * reach)));
            for (start, end, glow) in sheath(length, glow, reach) {
                if pieces >= MOST_PIECES {
                    break;
                }
                // Round Ends Reach Past Each Piece by Half Its Width, So It Is Drawn That Much Shorter.
                let inset = ((2.5 + 5.5 * glow) / 2.).min((end - start) / 2. - 0.25).max(0.);
                let piece = (at(start + inset), at(end - inset));
                if seen.contains(&piece.0) {
                    shades[((glow * SHADES as f32).round() as usize).clamp(1, SHADES)].push(piece);
                    pieces += 1;
                }
            }
        }
        stroke(window, &cores, 1.2, LineCap::Butt, tone.opacity(0.25 + 0.6 * glow.0));
    }
    for (rim, strength) in [(4., 0.26), (0., 0.62)] {
        for (shade, pieces) in shades.iter().enumerate() {
            let glow = shade as f32 / SHADES as f32;
            stroke(window, pieces, 2.5 + 5.5 * glow + rim, LineCap::Round, tone.opacity(strength * glow));
        }
    }
}

/// Strokes `lines` in one colour, many to a path.
fn stroke(window: &mut Window, lines: &[Line], width: f32, line_cap: LineCap, tint: Hsla) {
    for batch in lines.chunks(BATCH) {
        let mut path = PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(StrokeOptions {
            line_width: width,
            line_cap,
            ..StrokeOptions::default()
        }));
        for (from, to) in batch {
            path.move_to(*from);
            path.line_to(*to);
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, tint);
        }
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    // Named One by One: a Glob Would Bring In `gpui_kit::test` in Place of the Standard `#[test]`.
    use super::{
        Covered, Field, Filter, GLOW, GraphFilter, GraphLayout, Kind, LABEL_CHARS, Light, Route, STEPS, cut, overlap, place_labels, sheath,
    };
    use crate::app::tests::{act, open};
    use crate::graph_layout::Node;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Hsla, Modifiers, Point, TestAppContext, VisualTestContext, px};
    use kastalia_domain::NodeId;

    #[::core::prelude::v1::test]
    fn long_labels_keep_the_end_of_a_namespaced_title() {
        assert_eq!(cut("Telemetry").as_ref(), "Telemetry");
        let nested = cut("Projects / Parnassus Stations / Telemetry of the Summit");
        assert!(nested.starts_with('…') && nested.ends_with("of the Summit"), "{nested}");
        assert_eq!(nested.chars().count(), LABEL_CHARS);
        assert!(cut(&"word ".repeat(12)).ends_with('…'));
    }

    #[gpui_kit::test]
    fn graph_view_fills_the_column_and_remembers_its_filters(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let page = outliner.update(cx, |this, _| this.workspace.page("Projects/Acme").unwrap());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.navigate(Route::Graph, window, cx)));
        act(window, cx, |window, _| {
            let surface = window.find("graph-surface").bounds();
            assert!(surface.size.height > px(600.) && surface.size.width > px(700.), "{surface:?}");
        });
        let shown = |cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| {
                let filter = this.graph_filter();
                this.derived.graph_layout(&this.workspace, &filter, &Filter::parse(&filter.line)).nodes.len()
            })
        };
        assert_eq!(shown(cx), 2, "the namespace and its page, without today's journal");
        outliner.update(cx, |this, cx| this.change_graph_filter(|filter| filter.journals = true, cx));
        assert_eq!(shown(cx), 3);
        // Hiding Adds a Term to the Line, Where It Shows and Can Be Taken Out.
        let line = |cx: &mut TestAppContext| outliner.read_with(cx, |this, cx| this.graph_board.filter.read(cx).value().to_string());
        let parent = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.page_parent(page).unwrap()));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.hide_in_graph(&Field::Page, page, window, cx)));
        assert_eq!((shown(cx), line(cx).as_str()), (2, "not page = [[Projects/Acme]]"));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.hide_in_graph(&Field::Namespace, parent, window, cx)));
        assert_eq!((shown(cx), line(cx).as_str()), (1, "not page = [[Projects/Acme]] not namespace = [[Projects]]"));
        // The Filter Line Is Kept Too, and Comes Back With the View.
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                this.change_graph_filter(
                    |filter| {
                        *filter = GraphFilter {
                            line: "acme".into(),
                            ..GraphFilter::default()
                        }
                    },
                    cx,
                );
                this.navigate(Route::Pages, window, cx);
                this.navigate(Route::Graph, window, cx);
            })
        });
        outliner.read_with(cx, |this, cx| assert_eq!(this.graph_board.filter.read(cx).value().as_ref(), "acme"));
        assert_eq!(shown(cx), 1);
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.show_whole_graph(window, cx)));
        assert_eq!(shown(cx), 3);
        outliner.read_with(cx, |this, cx| assert_eq!(this.graph_board.filter.read(cx).value().as_ref(), ""));
    }

    #[::core::prelude::v1::test]
    fn labels_find_what_is_in_their_way() {
        let mut covered = Covered::new((300., 200.));
        covered.add((50., 50., 150., 70.));
        assert!(covered.is_free((50., 71., 150., 90.)));
        assert!(!covered.is_free((140., 60., 200., 80.)));
        assert!(!covered.is_free((280., 100., 310., 120.)), "the canvas ends there");
        assert!(covered.crowding((0., 0., 300., 200.)) >= 1);
    }

    #[::core::prelude::v1::test]
    fn light_runs_outwards_and_fades() {
        // A Chain of Four Lines, Hovered at Its Start, With the Light Halfway Along the Second.
        let light = Light {
            from: 0,
            away: vec![Some(0), Some(1), Some(2), Some(3), None],
            front: 1.5,
            tone: Hsla::default(),
        };
        assert_eq!([0, 1, 2, 3, 4].map(|node| light.glow(node)), [1., GLOW[1], 0., 0., 0.]);
        assert_eq!(light.along(0, 1), Some((false, 0, 1.)));
        assert_eq!(light.along(2, 1), Some((true, 1, 0.5)), "light enters at the nearer end");
        assert_eq!(light.along(2, 3), None);
        let rested = Light { front: f32::MAX, ..light };
        assert_eq!(rested.glow(3), GLOW[3]);
        assert_eq!(rested.along(3, 4), None, "the last step lights no further line");

        let whole: Vec<_> = sheath(220., (1., 0.5), 1.).collect();
        assert_eq!(whole.len(), 8);
        assert!(whole.windows(2).all(|pair| pair[0].1 < pair[1].0 && pair[0].2 > pair[1].2), "{whole:?}");
        assert!(whole[0].0 > 0. && whole[7].1 < 220.);
        let half: Vec<_> = sheath(220., (1., 0.5), 0.5).collect();
        assert!(half.len() == 4 && half[3].1 <= 110., "{half:?}");
        assert_eq!(sheath(4., (1., 0.5), 1.).count(), 0, "a line shorter than a gap has none");
    }

    #[gpui_kit::test]
    fn labels_stay_put_as_the_pointer_moves(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let palette = outliner.read_with(cx, |this, _| this.palette);
        // Forty Pages in a Chain, Set So Close That Labels Must Give Way.
        let node = |index: usize| Node {
            page: NodeId::generate(),
            kind: Kind::Page,
            label: format!("Station {index}").into(),
            title: format!("Projects / Parnassus / Station {index}").into(),
            at: (0., 0.),
            degree: 2,
        };
        let layout = GraphLayout {
            nodes: (0..40).map(node).collect(),
            edges: (1..40).map(|index| (index - 1, index)).collect(),
            order: (0..40).collect(),
            total: 40,
        };
        let places: Vec<(f32, f32, f32)> =
            (0..40).map(|index| (60. + (index % 8) as f32 * 55., 40. + (index / 8) as f32 * 38., 6.)).collect();
        let mut circles = Covered::new((520., 260.));
        for (x, y, r) in &places {
            circles.add((x - r, y - r, x + r, y + r));
        }
        act(window, cx, |window, cx| {
            let rest = place_labels(&layout, &places, None, circles.clone(), palette, window, cx);
            assert!(rest.len() > 5 && rest.len() < 40, "some labels give way: {}", rest.len());
            for from in 0..layout.nodes.len() {
                let light = Light {
                    from,
                    away: layout.distances(from, STEPS),
                    front: f32::MAX,
                    tone: Hsla::default(),
                };
                let lit = place_labels(&layout, &places, Some(&light), circles.clone(), palette, window, cx);
                let title = lit.last().unwrap();
                assert_eq!(title.0, from, "the hovered title is drawn over the rest");
                for (index, spot, _) in &rest {
                    let now = lit.iter().find(|label| label.0 == *index).map(|label| label.1);
                    let hidden = overlap(*spot, title.1);
                    assert!(*index == from || hidden || now == Some(*spot), "label {index} moved while {from} was hovered");
                }
            }
        });
    }

    #[gpui_kit::test]
    fn a_click_on_a_circle_opens_its_page(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let page = outliner.update(cx, |this, _| this.workspace.page("Alone").unwrap());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.navigate(Route::Graph, window, cx)));
        // The Only Page Sits in the Middle.
        let mut middle = Point::default();
        act(window, cx, |window, _| middle = window.find("graph-surface").bounds().center());
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.simulate_mouse_move(middle, None, Modifiers::default());
        visual.simulate_click(middle, Modifiers::default());
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Page(page)));
    }
}

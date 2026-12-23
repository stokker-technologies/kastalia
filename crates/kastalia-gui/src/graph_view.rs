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
// drag pans and Fit shows everything. The bar above it holds the filters, remembered per graph:
// a filter line in the query language, namespaces, tags, journal days and pages without links. A
// circle opens its page, and its right-click menu hides it or its namespace. The canvas paints it
// all, so panning, zooming and hovering need no render.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

// Third Party Imports
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable};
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
use kastalia_domain::{NodeId, metadata};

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

/// How many lines are stroked as one path.
const BATCH: usize = 512;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What Graph View keeps between renders.
pub(crate) struct GraphBoard {
    pub filter: Entity<InputState>,
    pub view: Rc<Cell<View>>,

    /// The page under the pointer.
    pub hover: Rc<Cell<Option<NodeId>>>,

    /// The page the left button went down on.
    pressed: Rc<Cell<Option<NodeId>>>,

    /// The layout's extent as last painted, to fit the view again when it changes.
    extent: Rc<Cell<(f32, f32, f32, f32)>>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl GraphBoard {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            filter: cx.new(|cx| InputState::new(window, cx).placeholder("Filter: #tag, not #tag, title words")),
            view: Rc::default(),
            hover: Rc::default(),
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
        // Top-Level Namespaces, and Deeper Ones That Were Hidden From a Circle's Menu.
        let hierarchy = self.derived.hierarchy(&self.workspace);
        let mut spaces: Vec<NodeId> = hierarchy.roots.iter().copied().filter(|page| !hierarchy.children_of(*page).is_empty()).collect();
        spaces.extend(filter.namespaces.iter().filter_map(|page| NodeId::parse(page)).filter(|page| !hierarchy.roots.contains(page)));
        let named = |pages: Vec<NodeId>, hidden: &BTreeSet<String>| -> Vec<Choice> {
            self.workspace.read(|graph| {
                pages
                    .into_iter()
                    .filter(|page| graph.node(*page).is_some())
                    .map(|page| (page.to_string(), graph.display_title(page), !hidden.contains(&page.to_string())))
                    .collect()
            })
        };
        let spaces = named(spaces, &filter.namespaces);
        let pages = named(filter.pages.iter().filter_map(|page| NodeId::parse(page)).collect(), &filter.pages);
        let mut tags = self.derived.tags(&self.workspace).to_vec();
        tags.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let tags: Vec<Choice> = tags
            .into_iter()
            .map(|(tag, _)| {
                let key = metadata::tag_key(&tag);
                let shown = !filter.tags.contains(&key);
                (key, format!("#{tag}"), shown)
            })
            .collect();
        let (journals, linked_only) = (filter.journals, filter.hide_unlinked);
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
                    .child(div().w(ui(280.)).child(Input::new(&self.graph_board.filter).small().cleanable(true).text_size(ui(13.))))
                    .child(choices("graph-namespaces", "Namespaces", spaces, |filter| &mut filter.namespaces, cx))
                    .child(choices("graph-tags", "Tags", tags, |filter| &mut filter.tags, cx))
                    .when(!pages.is_empty(), |bar| bar.child(choices("graph-pages", "Hidden Pages", pages, |filter| &mut filter.pages, cx)))
                    .child(
                        Switch::new("graph-journals")
                            .label("Journals")
                            .checked(journals)
                            .small()
                            .on_click(cx.listener(|this, on: &bool, _, cx| this.change_graph_filter(|filter| filter.journals = *on, cx))),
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
    /// other. Hovering a circle lights it and its neighbours and dims the rest.
    fn paint_graph(&self, layout: Rc<GraphLayout>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let palette = self.palette;
        let outliner = cx.entity().downgrade();
        let (view, hover, pressed, extent) = (
            self.graph_board.view.clone(),
            self.graph_board.hover.clone(),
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
                let spots = Rc::new(paint(&layout, shown, hover.get(), bounds, palette, window, cx));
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

/// One entry of a filter menu: what the settings keep for it, its name, and whether it is shown.
type Choice = (String, String, bool);

/// A menu of what the graph shows, each entry checked while it is shown; a click hides it or shows
/// it again. `hidden` is the set the settings keep the hidden ones in.
fn choices(
    id: &'static str, name: &'static str, entries: Vec<Choice>, hidden: fn(&mut GraphFilter) -> &mut BTreeSet<String>,
    cx: &mut Context<Outliner>,
) -> impl IntoElement + use<> {
    let outliner = cx.entity().downgrade();
    let shown = entries.iter().filter(|(_, _, shown)| *shown).count();
    let label = if shown == entries.len() { name.to_owned() } else { format!("{name} ({shown} of {})", entries.len()) };
    Button::new(id).label(label).small().outline().dropdown_caret(true).disabled(entries.is_empty()).dropdown_menu_with_anchor(
        Anchor::TopLeft,
        move |menu, _, _| {
            let menu = menu.scrollable(true).max_h(px(420.));
            let all = outliner.clone();
            let menu = menu
                .item(PopupMenuItem::new("Show All").disabled(shown == entries.len()).on_click(move |_, _, cx| {
                    all.update(cx, |this, cx| this.change_graph_filter(|filter| hidden(filter).clear(), cx)).ok();
                }))
                .separator();
            entries.iter().fold(menu, |menu, (key, title, shown)| {
                let (outliner, key) = (outliner.clone(), key.clone());
                menu.item(PopupMenuItem::new(title.clone()).checked(*shown).on_click(move |_, _, cx| {
                    let key = key.clone();
                    let toggle = move |filter: &mut GraphFilter| {
                        let hidden = hidden(filter);
                        if !hidden.remove(&key) {
                            hidden.insert(key);
                        }
                    };
                    outliner.update(cx, |this, cx| this.change_graph_filter(toggle, cx)).ok();
                }))
            })
        },
    )
}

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
    let menu = menu.item(PopupMenuItem::new("Hide From Graph View").on_click(move |_, _, cx| {
        hide.update(cx, |this, cx| this.change_graph_filter(|filter| _ = filter.pages.insert(page.to_string()), cx)).ok();
    }));
    let menu = match space {
        Some((space, title)) => {
            let hide = outliner.clone();
            menu.item(PopupMenuItem::new(format!("Hide Namespace “{title}”")).on_click(move |_, _, cx| {
                hide.update(cx, |this, cx| this.change_graph_filter(|filter| _ = filter.namespaces.insert(space.to_string()), cx)).ok();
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

/// Paints `layout` at `view` over `bounds`, and returns where each page can be hit: labels, then the
/// circles above them.
fn paint(
    layout: &GraphLayout, view: View, hover: Option<NodeId>, bounds: Bounds<Pixels>, palette: Palette, window: &mut Window, cx: &mut App,
) -> Vec<(Bounds<Pixels>, NodeId)> {
    let (width, height) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
    // Places From the Canvas's Corner, and Each Circle's Radius.
    let places: Vec<(f32, f32, f32)> = layout
        .nodes
        .iter()
        .map(|node| (view.offset.0 + node.at.0 * view.zoom, view.offset.1 + node.at.1 * view.zoom, radius(node.degree, view.zoom)))
        .collect();
    let to_window = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
    let hovered = hover.and_then(|page| layout.nodes.iter().position(|node| node.page == page));
    let mut lit = vec![hovered.is_none(); layout.nodes.len()];
    let (mut quiet, mut bright) = (Vec::new(), Vec::new());
    for &(a, b) in &layout.edges {
        let touches = hovered.is_some_and(|node| node == a || node == b);
        if touches {
            (lit[a], lit[b]) = (true, true);
        }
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
        let line = (to_window(from.0 + unit.0 * start, from.1 + unit.1 * start), to_window(to.0 - unit.0 * end, to.1 - unit.1 * end));
        if touches { bright.push(line) } else { quiet.push(line) }
    }
    if let Some(node) = hovered {
        lit[node] = true;
    }
    let mut spots = Vec::new();
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        stroke(window, &quiet, 1., palette.faint.opacity(if hovered.is_some() { 0.2 } else { 0.6 }));
        if let Some(node) = hovered {
            stroke(window, &bright, 1.5, colour(layout.nodes[node].kind, &palette).opacity(0.9));
        }
        let inside = |(x, y, r): (f32, f32, f32)| x + r >= 0. && y + r >= 0. && x - r <= width && y - r <= height;
        let mut circles = Vec::new();
        for (index, node) in layout.nodes.iter().enumerate() {
            let place = places[index];
            if !inside(place) {
                continue;
            }
            let (x, y, r) = place;
            let circle = |r: f32| Bounds::new(to_window(x - r, y - r), size(px(2. * r), px(2. * r)));
            if hovered == Some(index) {
                window.paint_quad(fill(circle(r + 2.), palette.ink).corner_radii(px(r + 2.)));
            }
            let tint = colour(node.kind, &palette).opacity(if lit[index] { 1. } else { 0.25 });
            window.paint_quad(fill(circle(r), tint).corner_radii(px(r)));
            circles.push((circle(r + GRAB), node.page));
        }
        // The Hovered Circle's Label Goes First, Then Its Neighbours', Then Those With Most Lines.
        let first = hovered.into_iter();
        let near = layout.order.iter().copied().filter(|&node| hovered.is_some() && lit[node] && hovered != Some(node));
        let rest = layout.order.iter().copied().filter(|&node| hovered.is_none() || !lit[node]);
        let scale = zoom(cx);
        let (text, line) = (LABEL_SIZE * scale, LABEL_LINE * scale);
        let mut taken: Vec<(f32, f32, f32, f32)> = Vec::new();
        for index in first.chain(near).chain(rest) {
            if taken.len() >= MOST_LABELS {
                break;
            }
            let (x, y, r) = places[index];
            if !inside((x, y, r)) {
                continue;
            }
            let node = &layout.nodes[index];
            let whole = hovered == Some(index);
            let label = if whole { node.title.clone() } else { cut(&node.label) };
            let top = y + r + LABEL_GAP;
            // Labels Stay Inside the Canvas Sideways, Beside Circles at Its Edge.
            let place = |width_of: f32| {
                let left = (x - width_of / 2.).min(width - width_of - 4.).max(4.);
                (left - 3., top, left + width_of + 3., top + line)
            };
            let clear = |spot: (f32, f32, f32, f32), taken: &[(f32, f32, f32, f32)]| {
                !taken.iter().any(|other| spot.0 < other.2 && spot.2 > other.0 && spot.1 < other.3 && spot.3 > other.1)
            };
            // A Guess at the Width Rules Out Most Labels of a Crowded Graph Before Any Is Shaped.
            if !whole && !clear(place(label.chars().count() as f32 * text * 0.4), &taken) {
                continue;
            }
            let ink = if whole || (hovered.is_some() && lit[index]) { palette.ink } else { palette.muted };
            let run = TextRun {
                len: label.len(),
                font: Font {
                    weight: if whole { FontWeight::MEDIUM } else { FontWeight::NORMAL },
                    ..font(sans_family())
                },
                color: if lit[index] { ink } else { ink.opacity(0.3) },
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window.text_system().shape_line(label, px(text), &[run], None);
            let spot = place(shaped.width.as_f32());
            if !whole && !clear(spot, &taken) {
                continue;
            }
            // A Label Sits on the Page Colour, So No Line Crosses Its Text.
            let plate = Bounds::new(to_window(spot.0, spot.1), size(px(spot.2 - spot.0), px(line)));
            window.paint_quad(fill(plate, palette.ground.opacity(0.85)).corner_radii(px(2.)));
            shaped.paint(to_window(spot.0 + 3., spot.1), px(line), TextAlign::Left, None, window, cx).ok();
            taken.push(spot);
            spots.push((plate, node.page));
        }
        spots.append(&mut circles);
    });
    spots
}

/// Strokes `lines` in one colour, many to a path.
fn stroke(window: &mut Window, lines: &[(Point<Pixels>, Point<Pixels>)], width: f32, tint: Hsla) {
    for batch in lines.chunks(BATCH) {
        let mut path = PathBuilder::stroke(px(width));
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
    use super::{Filter, GraphFilter, LABEL_CHARS, Route, cut};
    use crate::app::tests::{act, open};
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Modifiers, Point, TestAppContext, VisualTestContext, px};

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
        let parent = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.page_parent(page).unwrap()));
        outliner.update(cx, |this, cx| this.change_graph_filter(|filter| _ = filter.namespaces.insert(parent.to_string()), cx));
        assert_eq!(shown(cx), 1);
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

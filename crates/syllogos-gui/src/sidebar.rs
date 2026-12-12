/* ***
 *
 * syllogos
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The left sidebar: the graph switcher, search and create, navigation entries the user can hide,
// favorites, recent pages and the theme toggle.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::Sizable;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route, key};
use crate::settings;
use crate::theme::{MONO, Palette, SLAB};

/* === Constants === */

const WIDTH: f32 = 252.;

/// The navigation entries: settings key, label, icon and route.
const NAVIGATION: [(&str, &str, &str, Route); 6] = [
    ("journals", "Journals", "calendar-days", Route::Journals),
    ("flashcards", "Flashcards", "layers", Route::Flashcards),
    ("graph", "Graph view", "waypoints", Route::Graph),
    ("pages", "Pages", "file-text", Route::Pages),
    ("tags", "Tags", "hash", Route::Tags),
    ("properties", "Properties", "sliders-horizontal", Route::Properties),
];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    pub(crate) fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        v_stack()
            .id("sidebar")
            .w(px(WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(palette.sidebar)
            .border_r_1()
            .border_color(palette.rule)
            .child(self.render_switcher(cx))
            .child(
                v_stack()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_3()
                    .pb_3()
                    .gap_4()
                    .child(div().pt_1().child(Input::new(&self.finder).small()))
                    .child(self.render_navigation(cx))
                    .child(self.render_favorites(cx))
                    .child(self.render_recent(cx)),
            )
            .child(self.render_footer(cx))
    }

    fn render_switcher(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let open = self.graph_menu;
        let graphs = settings::graphs(&self.data_dir);
        v_stack()
            .px_3()
            .pt_3()
            .pb_2()
            .gap_1()
            .child(
                h_stack()
                    .id("graph-switcher")
                    .gap_2()
                    .px_2()
                    .py_1p5()
                    .rounded(px(2.))
                    .cursor_pointer()
                    .hover(|row| row.bg(palette.plate))
                    .child(
                        div()
                            .size(px(26.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(2.))
                            .bg(palette.ink)
                            .text_color(palette.ground)
                            .font_family(SLAB)
                            .font_weight(FontWeight::BOLD)
                            .child("Σ"),
                    )
                    .child(
                        v_stack()
                            .flex_1()
                            .child(
                                div().font_family(SLAB).font_weight(FontWeight::SEMIBOLD).text_size(px(15.)).child(self.graph_name.clone()),
                            )
                            .child(label("graph", &palette)),
                    )
                    .child(icon(if open { "chevron-down" } else { "chevron-right" }, palette.faint, 14.))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.graph_menu = !this.graph_menu;
                        cx.notify();
                    })),
            )
            .when(open, |menu| {
                menu.child(
                    v_stack()
                        .gap_0p5()
                        .p_1()
                        .border_1()
                        .border_color(palette.rule)
                        .rounded(px(2.))
                        .bg(palette.ground)
                        .children(graphs.into_iter().map(|name| {
                            let current = name == self.graph_name;
                            let target = name.clone();
                            row(SharedString::from(format!("graph-{name}")), &palette, current)
                                .child(icon("database", palette.faint, 14.))
                                .child(div().flex_1().child(name))
                                .on_click(cx.listener(move |this, _, window, cx| this.switch_graph(&target, window, cx)))
                        }))
                        .child(div().pt_1().child(Input::new(&self.new_graph).small())),
                )
            })
    }

    fn render_navigation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let hidden = self.settings.hidden.len();
        let showing_hidden = self.settings.hidden.contains("*");
        v_stack()
            .gap_0p5()
            .child(section("Navigations", &palette))
            .children(NAVIGATION.iter().filter(|(name, ..)| showing_hidden || !self.settings.hidden.contains(*name)).map(
                |(name, title, glyph, route)| {
                    let name = *name;
                    let route = *route;
                    let active = self.route == route;
                    let is_hidden = self.settings.hidden.contains(name);
                    row(SharedString::from(format!("nav-{name}")), &palette, active)
                        .group("nav")
                        .when(is_hidden, |row| row.opacity(0.5))
                        .child(icon(glyph, if active { palette.accent } else { palette.muted }, 16.))
                        .child(div().flex_1().child(*title))
                        .child(
                            div()
                                .id(SharedString::from(format!("hide-{name}")))
                                .opacity(0.)
                                .group_hover("nav", |style| style.opacity(1.))
                                .child(icon(if is_hidden { "eye" } else { "eye-off" }, palette.faint, 14.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_hidden(name, cx);
                                })),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if route == Route::Journals {
                                this.open_today(window, cx);
                            } else {
                                this.navigate(route, window, cx);
                            }
                        }))
                },
            ))
            .when(hidden > usize::from(showing_hidden), |stack| {
                let count = hidden - usize::from(showing_hidden);
                stack.child(
                    div()
                        .id("show-hidden")
                        .px_2()
                        .pt_1()
                        .text_xs()
                        .text_color(palette.faint)
                        .cursor_pointer()
                        .hover(|text| text.text_color(palette.ink))
                        .child(if showing_hidden { "Done".to_owned() } else { format!("Show {count} hidden") })
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_hidden("*", cx))),
                )
            })
    }

    fn render_favorites(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let graph = self.workspace.graph();
        let favorites = graph.favorites();
        v_stack()
            .gap_0p5()
            .child(section("Favorites", &palette))
            .when(favorites.is_empty(), |stack| stack.child(hint("Star a page to pin it here.", &palette)))
            .children(favorites.into_iter().filter_map(|page| {
                let title = graph.node(page)?.title.clone();
                let active = self.route == Route::Page(page);
                Some(
                    row(("favorite", key(page)), &palette, active)
                        .child(icon("star", palette.bronze, 14.))
                        .child(div().flex_1().truncate().child(title))
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.modifiers().shift {
                                this.open_aside(page, cx);
                            } else {
                                this.open(page, window, cx);
                            }
                        })),
                )
            }))
    }

    fn render_recent(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let graph = self.workspace.graph();
        let recent: Vec<_> =
            self.settings.recent.get(&self.graph_name).into_iter().flatten().filter_map(|title| graph.find_page(title)).collect();
        v_stack()
            .gap_0p5()
            .child(section("Recent", &palette))
            .when(recent.is_empty(), |stack| stack.child(hint("Pages you open appear here.", &palette)))
            .children(recent.into_iter().filter_map(|page| {
                let title = graph.node(page)?.title.clone();
                let active = self.route == Route::Page(page);
                Some(
                    row(("recent", key(page)), &palette, active)
                        .child(icon("clock", palette.faint, 14.))
                        .child(div().flex_1().truncate().child(title))
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.modifiers().shift {
                                this.open_aside(page, cx);
                            } else {
                                this.open(page, window, cx);
                            }
                        })),
                )
            }))
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        v_stack()
            .px_3()
            .py_2()
            .gap_1()
            .border_t_1()
            .border_color(palette.rule)
            .child(
                h_stack()
                    .id("create")
                    .gap_2()
                    .px_2()
                    .py_1p5()
                    .rounded(px(2.))
                    .cursor_pointer()
                    .bg(palette.ink)
                    .text_color(palette.ground)
                    .hover(|button| button.bg(palette.accent))
                    .child(icon("plus", palette.ground, 16.))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Create page"))
                    .on_click(cx.listener(|this, _, window, cx| this.create_page(window, cx))),
            )
            .child(
                row("theme", &palette, false)
                    .child(icon("sun-moon", palette.muted, 14.))
                    .child(div().flex_1().text_sm().child(self.theme_label()))
                    .child(div().font_family(MONO).text_xs().text_color(palette.faint).child("theme"))
                    .on_click(cx.listener(|this, _, window, cx| this.cycle_theme(window, cx))),
            )
    }
}

/* === Public Functions === */

/// A Lucide icon from the bundled assets, tinted.
pub fn icon(name: &str, color: Hsla, size: f32) -> Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).size(px(size)).flex_shrink_0().text_color(color)
}

/// A clickable sidebar or list row, highlighted when active.
pub fn row(id: impl Into<ElementId>, palette: &Palette, active: bool) -> Stateful<Div> {
    let palette = *palette;
    h_stack()
        .id(id)
        .gap_2()
        .px_2()
        .h(px(30.))
        .rounded(px(2.))
        .cursor_pointer()
        .text_size(px(13.5))
        .when(active, |row| row.bg(palette.plate).font_weight(FontWeight::MEDIUM))
        .hover(move |row| row.bg(palette.plate))
}

/// A small mono caption in the technical-label register.
pub fn label(text: &str, palette: &Palette) -> Div {
    div().font_family(MONO).text_size(px(10.5)).text_color(palette.faint).child(text.to_uppercase())
}

pub fn h_stack() -> Div {
    div().flex().flex_row().items_center()
}

pub fn v_stack() -> Div {
    div().flex().flex_col()
}

/* === Private Functions === */

fn section(title: &str, palette: &Palette) -> Div {
    div().px_2().pb_1().child(label(title, palette))
}

fn hint(text: &str, palette: &Palette) -> Div {
    div().px_2().text_size(px(13.)).text_color(palette.faint).child(text.to_owned())
}

/* === Tests === */

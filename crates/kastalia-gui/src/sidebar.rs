/* ***
 *
 * kastalia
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
use crate::components::{NavRow, Section, h_stack, icon, label, v_stack};
use crate::theme::SLAB;
use kastalia_domain::NodeId;

/* === Constants === */

const WIDTH: f32 = 252.;

/// The navigation entries: settings key, label, icon and route.
pub(crate) const NAVIGATION: [(&str, &str, &str, Route); 6] = [
    ("journals", "Journals", "calendar-days", Route::Journals),
    ("graph", "Graph View", "waypoints", Route::Graph),
    ("pages", "Pages", "file-text", Route::Pages),
    ("tasks", "Tasks", "list-todo", Route::Tasks),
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
        let graphs: Vec<String> = self.registry.graphs.iter().map(|graph| graph.name.clone()).collect();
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
                            .child(label("Graph", &palette)),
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
                            NavRow::new(SharedString::from(format!("graph-{name}")), name)
                                .icon("database", Some(palette.faint))
                                .active(current)
                                .on_click(cx.listener(move |this, _, window, cx| this.switch_graph(&target, window, cx)))
                        }))
                        .child(div().pt_1().child(Input::new(&self.new_graph).small()))
                        .child(
                            NavRow::new("manage-graphs", "Manage Graphs…")
                                .icon("settings-2", Some(palette.faint))
                                .on_click(cx.listener(|this, _, window, cx| this.navigate(Route::Graphs, window, cx))),
                        ),
                )
            })
    }

    fn render_navigation(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hidden = self.settings.hidden.len();
        let showing_hidden = self.settings.hidden.contains("*");
        let rows = NAVIGATION.iter().filter(|(name, ..)| showing_hidden || !self.settings.hidden.contains(*name)).map(
            |&(name, title, glyph, route)| {
                let is_hidden = self.settings.hidden.contains(name);
                NavRow::new(SharedString::from(format!("nav-{name}")), title)
                    .icon(glyph, None)
                    .active(self.route == route)
                    .dimmed(is_hidden)
                    .trailing(self.hide_toggle(name, is_hidden, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if route == Route::Journals {
                            this.open_today(window, cx);
                        } else {
                            this.navigate(route, window, cx);
                        }
                    }))
            },
        );
        let count = hidden - usize::from(showing_hidden);
        Section::new("Navigation").rows(rows).when(count > 0 || showing_hidden, |section| {
            section.footer(
                div()
                    .id("show-hidden")
                    .px_2()
                    .pt_1()
                    .text_xs()
                    .text_color(self.palette.faint)
                    .cursor_pointer()
                    .hover(|text| text.text_color(self.palette.ink))
                    .child(if showing_hidden { "Done".to_owned() } else { format!("Show {count} hidden") })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_hidden("*", cx))),
            )
        })
    }

    /// The eye button that hides or shows a navigation entry, visible on hover of its row.
    fn hide_toggle(&self, name: &'static str, is_hidden: bool, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(SharedString::from(format!("hide-{name}")))
            .opacity(0.)
            .group_hover("nav", |style| style.opacity(1.))
            .child(icon(if is_hidden { "eye" } else { "eye-off" }, self.palette.faint, 14.))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_hidden(name, cx);
            }))
    }

    fn render_favorites(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let favorites = self.derived.favorites(&self.workspace);
        let rows: Vec<_> =
            favorites.iter().filter_map(|&page| self.page_row("favorite", page, "star", Some(self.palette.bronze), cx)).collect();
        Section::new("Favorites").hint("Star a page to pin it here.").rows(rows)
    }

    fn render_recent(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let index = self.workspace.index();
        let recent: Vec<_> =
            self.settings.recent.get(&self.graph_name).into_iter().flatten().filter_map(|title| index.find_page(title)).collect();
        let rows: Vec<_> =
            recent.into_iter().filter_map(|page| self.page_row("recent", page, "clock", Some(self.palette.faint), cx)).collect();
        Section::new("Recent").hint("Pages you open appear here.").rows(rows)
    }

    /// A row that opens `page`, or opens it beside the main column on shift-click.
    fn page_row(
        &self, kind: &'static str, page: NodeId, glyph: &'static str, color: Option<Hsla>, cx: &mut Context<Self>,
    ) -> Option<NavRow> {
        let title = self.workspace.read(|graph| graph.node(page).map(|node| node.title.clone()))?;
        Some(NavRow::new((kind, key(page)), title).icon(glyph, color).active(self.route == Route::Page(page)).on_click(cx.listener(
            move |this, event: &ClickEvent, window, cx| {
                if event.modifiers().shift {
                    this.open_aside(page, cx);
                } else {
                    this.open(page, window, cx);
                }
            },
        )))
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
                    .child(div().font_weight(FontWeight::MEDIUM).child("Create Page"))
                    .on_click(cx.listener(|this, _, window, cx| this.create_page(window, cx))),
            )
            .child(
                NavRow::new("theme", self.theme_label())
                    .icon("sun-moon", Some(palette.muted))
                    .trailing(div().text_xs().text_color(palette.faint).child("Theme"))
                    .on_click(cx.listener(|this, _, window, cx| this.cycle_theme(window, cx))),
            )
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

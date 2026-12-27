/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The left sidebar: the product banner, the graph switcher, search and create, navigation entries the user can hide,
// favorites, recent pages, Settings and the theme toggle.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::kbd::Kbd;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route, key};
use crate::components::{NavRow, Section, h_stack, icon, v_stack};
use crate::keymap::Shortcuts;
use crate::theme::{serif_family, ui};
use kastalia_domain::NodeId;

/* === Constants === */

const WIDTH: f32 = 252.;

/// The side of the banner's square logo.
const BANNER_LOGO: Pixels = px(34.);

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
            .w(ui(WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(palette.sidebar)
            .border_r_1()
            .border_color(palette.rule)
            .child(self.render_banner(cx))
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
                    .child(self.render_search_button(cx))
                    .child(self.render_navigation(cx))
                    .child(self.render_favorites(cx))
                    .child(self.render_recent(cx)),
            )
            .child(self.render_footer(cx))
    }

    /// The row that opens the search palette, with its shortcut.
    fn render_search_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let bound = cx
            .try_global::<Shortcuts>()
            .and_then(|shortcuts| shortcuts.0.iter().find(|shortcut| shortcut.command == "FocusSearch" && shortcut.context == "Global"));
        let shortcut = bound.map(|shortcut| shortcut.keys.iter().map(Kbd::format).collect::<Vec<_>>().join(" "));
        h_stack()
            .id("search-button")
            .mt_1()
            .gap_2()
            .px_2()
            .py_1()
            .rounded(px(3.))
            .border_1()
            .border_color(palette.rule)
            .bg(palette.ground)
            .cursor_pointer()
            .hover(|row| row.bg(palette.plate))
            .child(icon("search", palette.muted, 14.))
            .child(div().flex_1().text_size(ui(13.)).text_color(palette.muted).child("Search"))
            .child(div().font_family(crate::theme::mono_family()).text_size(ui(11.)).text_color(palette.faint).children(shortcut))
            .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx)))
    }

    /// The organization pack's logo and name across the top of the sidebar.
    fn render_banner(&self, cx: &App) -> impl IntoElement {
        let palette = self.palette;
        let pack = crate::pack::Pack::get(cx);
        let logo = pack.crisp_logo(crate::pack::Treatment::Transparent, palette.dark, BANNER_LOGO);
        h_stack()
            .id("sidebar-banner")
            .justify_center()
            .gap_2p5()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(palette.rule)
            .children(logo.map(|logo| img(logo).size(BANNER_LOGO).flex_none()))
            .child(
                div()
                    .font_family(serif_family())
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(18.))
                    .text_color(palette.ink)
                    .child(pack.name()),
            )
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
                        v_stack().flex_1().child(
                            div()
                                .font_family(serif_family())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(ui(15.))
                                .child(self.graph_name.clone()),
                        ),
                    )
                    .children(
                        self.registry
                            .get(&self.graph_name)
                            .and_then(|graph| crate::security::encryption_badge("graph-encrypted", graph, &palette)),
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
                                .active(current)
                                .on_click(cx.listener(move |this, _, window, cx| this.switch_graph(&target, window, cx)))
                        }))
                        .child(
                            NavRow::new("manage-graphs", "Manage Graphs…")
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

    /// A row that opens `page`, or opens it beside the main column on shift-click; a right-click opens
    /// the page menu.
    fn page_row(
        &self, kind: &'static str, page: NodeId, glyph: &'static str, color: Option<Hsla>, cx: &mut Context<Self>,
    ) -> Option<NavRow> {
        let title = self.workspace.read(|graph| graph.node(page).map(|_| graph.display_title(page)))?;
        Some(
            NavRow::new((kind, key(page)), title)
                .icon(glyph, color)
                .active(self.route == Route::Page(page))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.modifiers().shift {
                        this.open_aside(page, cx);
                    } else {
                        this.open(page, window, cx);
                    }
                }))
                .context_menu(self.page_menu(page, cx)),
        )
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        v_stack()
            .px_3()
            .py_2()
            .gap_1()
            .border_t_1()
            .border_color(palette.rule)
            .child(NavRow::new("settings", "Settings").icon("settings", Some(palette.muted)).on_click(cx.listener(|_, _, window, cx| {
                let outliner = cx.entity().downgrade();
                crate::settings_dialog::open(window, cx, outliner, None);
            })))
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

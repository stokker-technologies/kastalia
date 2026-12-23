/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Two of the sidebar's destinations, tags and properties, and the parts its other views share.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;

// Third Party Imports
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, key};
use crate::components::{Chip, h_stack, v_stack};
use crate::page::column;
use crate::theme::{Palette, mono_family, serif_family, ui};
use kastalia_domain::NodeId;

/* === Type Aliases === */

/// One node's value for a property, with the page it is on and that page's title.
type PropertyUse = (NodeId, Option<(NodeId, String)>, String);

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    pub(crate) fn render_tags(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let tags = self.derived.tags(&self.workspace);
        column(cx)
            .pt_10()
            .child(heading("Tags", &format!("{} tags", tags.len())))
            .when(tags.is_empty(), |page| page.child(empty("Write #tag in a block to file it under a tag.", &palette)))
            .child(div().flex().flex_row().flex_wrap().gap_2().children(tags.iter().map(|(title, count)| {
                let target = title.clone();
                Chip::new(SharedString::from(format!("tag-{title}")), format!("#{title}"), *count).on_click(
                    cx.listener(move |this, event: &ClickEvent, window, cx| this.open_title(&target, event.modifiers().shift, window, cx)),
                )
            })))
    }

    pub(crate) fn render_properties(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let keys = self.workspace.read(|graph| {
            // Each Use With the Page It Is On, Which the Row Links To.
            let mut keys: BTreeMap<String, Vec<PropertyUse>> = BTreeMap::new();
            for (id, node) in &graph.nodes {
                // The Page the Typst Files Sync On Is Not the Person's.
                if graph.is_project(*id) {
                    continue;
                }
                let page = graph.page_of(*id).and_then(|page| graph.node(page).is_some().then(|| (page, graph.display_title(page))));
                // A Member of a Multi-Valued Property, Such as One Time Log Entry, Is Listed Under Its Key.
                for (name, property) in node.visible_properties() {
                    let name = name.split_once('/').map_or(name.as_str(), |(key, _)| key);
                    keys.entry(name.to_owned()).or_default().push((*id, page.clone(), property.value.clone()));
                }
            }
            keys
        });
        column(cx)
            .pt_10()
            .child(heading("Properties", &format!("{} keys", keys.len())))
            .when(keys.is_empty(), |page| {
                page.child(empty("Add an attribute to a page in its Page Settings, from the cog beside its title.", &palette))
            })
            .children(keys.into_iter().map(|(name, uses)| {
                v_stack()
                    .pb_5()
                    .gap_1()
                    .child(
                        h_stack()
                            .gap_2()
                            .child(div().font_family(mono_family()).text_size(ui(13.)).child(name.clone()))
                            .child(numeral(uses.len(), &palette)),
                    )
                    .children(uses.into_iter().filter_map(|(id, page, value)| {
                        let (page, title) = page?;
                        Some(
                            h_stack()
                                .id(SharedString::from(format!("use-{name}-{id}")))
                                .gap_3()
                                .pl_3()
                                .text_size(ui(14.))
                                .cursor_pointer()
                                .hover(|row| row.bg(palette.plate))
                                .child(div().w(px(220.)).truncate().text_color(palette.link).child(title))
                                .child(div().text_color(palette.muted).child(value))
                                .on_click(cx.listener(move |this, _, window, cx| this.open(page, window, cx))),
                        )
                    }))
            }))
    }
}

/* === Public Functions === */

/* === Private Functions === */

pub(crate) fn heading(title: &str, caption: &str) -> Div {
    h_stack()
        .pb_6()
        .gap_3()
        // Centered on the Title, Since Text Baselines of Two Sizes Do Not Line Up in a Flex Row Here.
        .items_center()
        .child(div().font_family(serif_family()).text_size(ui(30.)).font_weight(FontWeight::SEMIBOLD).child(title.to_owned()))
        .child(div().font_family(mono_family()).text_size(ui(12.)).opacity(0.6).child(caption.to_owned()))
}

fn numeral(value: usize, palette: &Palette) -> Div {
    div().w(px(90.)).font_family(mono_family()).text_size(ui(12.5)).text_color(palette.muted).child(value.to_string())
}

pub(crate) fn empty(text: &str, palette: &Palette) -> Div {
    div().py_4().text_size(ui(14.)).text_color(palette.faint).child(text.to_owned())
}

/* === Tests === */

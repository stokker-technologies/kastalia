/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Templates in the outliner: `/make-template` names the edited block as a template in a dialog,
// a template block shows its name under its text with a button that makes it a plain block again,
// and the palette's Templates commands insert a template at the edited block as one undoable edit.
// Pages become templates through their `template` property, like any other page property.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::Sizable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;

// Local Imports
use crate::app::{Caret, Outliner};
use crate::components::{h_stack, icon, v_stack};
use crate::theme::{MONO, ui};
use kastalia_domain::template::{TEMPLATE, instantiate};
use kastalia_domain::{NodeId, Property, PropertyKind, SetProperty};
use kastalia_runtime::journal;

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Opens the Make Template dialog for `block`, its name field holding the block's first line.
    pub(crate) fn name_template(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let suggested = self.workspace.read(|graph| {
            let node = graph.node(block)?;
            let current = node.properties.get(TEMPLATE).map(|value| value.value.clone());
            Some(current.unwrap_or_else(|| node.content.lines().next().unwrap_or_default().trim().chars().take(60).collect()))
        });
        let Some(suggested) = suggested else { return };
        self.template_target = Some(block);
        self.template_name.update(cx, |input, cx| input.set_value(suggested, window, cx));
        let outliner = cx.entity().downgrade();
        crate::dialog::open(window, cx, "Make Template", move |_, cx| {
            outliner.upgrade().map_or_else(|| div().into_any_element(), |this| this.read(cx).render_name_template(this.downgrade(), cx))
        });
        self.template_name.update(cx, |input, cx| input.focus(window, cx));
    }

    fn render_name_template(&self, outliner: WeakEntity<Self>, _: &App) -> AnyElement {
        let palette = self.palette;
        v_stack()
            .gap_2()
            .child(
                div()
                    .text_size(ui(14.))
                    .child("The block's children become the template. Type / and its name, or /template, to insert it anywhere."),
            )
            .child(Input::new(&self.template_name).small())
            .child(
                div()
                    .text_size(ui(12.))
                    .text_color(palette.faint)
                    .child("Variables fill in on insert: <% today %>, <% yesterday %>, <% tomorrow %>, <% time %> and <% current page %>."),
            )
            .child(h_stack().pt_1().justify_end().child(Button::new("template-save").label("Make Template").small().primary().on_click(
                move |_, window, cx| {
                    outliner.update(cx, |this, cx| this.save_template_name(window, cx)).ok();
                },
            )))
            .into_any_element()
    }

    pub(crate) fn on_template_name(&mut self, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let InputEvent::PressEnter { .. } = event {
            self.save_template_name(window, cx);
        }
    }

    /// Names the dialog's block as a template, or makes it a plain block again with an empty name.
    fn save_template_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.template_target.take() else { return };
        let name = self.template_name.read(cx).value().trim().to_owned();
        window.close_dialog(cx);
        self.set_template(block, (!name.is_empty()).then_some(name), cx);
    }

    /// Names `node` as a template, or with `None` makes it an ordinary block or page again.
    pub(crate) fn set_template(&mut self, node: NodeId, name: Option<String>, cx: &mut Context<Self>) {
        let value = name.map(|value| Property { kind: PropertyKind::Text, value });
        let result = self.workspace.apply(SetProperty { node, key: TEMPLATE.into(), value });
        self.report(result);
        cx.notify();
    }

    /// Inserts `template` at the edited `block` as one edit, and goes on editing the block with the
    /// caret at the end of its new text.
    pub(crate) fn insert_template(&mut self, template: NodeId, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value().to_string();
        let paste = self.workspace.read(|graph| {
            let page = graph.page_of(block).and_then(|page| graph.node(page)).map(|page| page.title.clone()).unwrap_or_default();
            instantiate(graph, template, block, &text, &journal::variables(&page), kastalia_domain::NodeId::generate).map_err(Into::into)
        });
        let Some(paste) = self.report(paste) else { return };
        let result = self.workspace.apply(paste);
        if self.report(result).is_some() {
            self.layout = None;
            self.edit(block, Caret::End, window, cx);
        }
        cx.notify();
    }

    /// The name of a template block under its text, with a button that makes it a plain block again.
    pub(crate) fn render_template_badge(&self, block: NodeId, name: String, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        h_stack()
            .id(("template", crate::app::key(block)))
            .group("template")
            .gap_1p5()
            .pt_0p5()
            .text_size(ui(12.))
            .text_color(palette.muted)
            .child(icon("layout-template", palette.muted, 12.))
            .child(div().font_family(MONO).child("template"))
            .child(div().text_color(palette.ink).child(name))
            .child(
                div()
                    .id("untemplate")
                    .cursor_pointer()
                    .opacity(0.)
                    .group_hover("template", |style| style.opacity(1.))
                    .child(icon("x", palette.faint, 12.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_template(block, None, cx);
                    })),
            )
    }
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */

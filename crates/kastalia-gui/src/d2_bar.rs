/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The toolbar over a D2 code box: the diagram's settings, and help for people new to D2.
//
// Layout, Direction, Theme and Sketch show and change the settings the source names, through
// `kastalia_diagram::config`, so a setting is written into the block text as D2 itself spells it.
// Insert adds a whole starter diagram to begin from or a small piece at the caret, and Help opens
// a short guide to the syntax with a link to the D2 tour. Every change goes through the code box,
// so it is mirrored into the block and committed and undone as any other edit of its text.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, v_stack};
use crate::theme::{mono_family, ui};
use kastalia_diagram::config::{self, DIRECTIONS, LAYOUT_ENGINES, Settings};
use kastalia_diagram::starter::{GUIDE, PIECES, STARTERS, TOUR, add_starter};

/* === Constants === */

/// The tallest the theme menu grows before it scrolls.
const MENU_HEIGHT: f32 = 360.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Replaces the code box's D2 with `change` of it, keeping the caret by the text it was at.
    pub(crate) fn change_d2(&mut self, change: impl FnOnce(&str) -> String, window: &mut Window, cx: &mut Context<Self>) {
        let (before, cursor) = {
            let code = self.code.read(cx);
            (code.value().to_string(), code.cursor())
        };
        let after = change(&before);
        if after == before {
            return;
        }
        let caret = shifted(&before, &after, cursor);
        self.set_d2(after, caret, window, cx);
    }

    /// Adds `piece` on a line of its own after the caret's line, and puts the caret at its end.
    pub(crate) fn insert_d2(&mut self, piece: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (before, cursor) = {
            let code = self.code.read(cx);
            (code.value().to_string(), code.cursor().min(code.value().len()))
        };
        let (text, caret) = with_piece(&before, cursor, piece);
        self.set_d2(text, caret, window, cx);
    }

    fn set_d2(&mut self, text: String, caret: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.code.update(cx, |code, cx| {
            code.set_value(text, window, cx);
            code.set_selected_range(caret..caret, cx);
            code.focus(window, cx);
        });
        self.mirror_code(window, cx);
        self.schedule_autosave(window, cx);
    }

    /// Opens or closes the D2 guide under the toolbar.
    fn toggle_d2_help(&mut self, cx: &mut Context<Self>) {
        if let Some(coding) = &mut self.coding {
            coding.help = !coding.help;
            cx.notify();
        }
    }

    /// The toolbar for the D2 in the code box.
    pub(crate) fn render_d2_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let settings = config::settings(&self.code.read(cx).value());
        let help = self.coding.as_ref().is_some_and(|coding| coding.help);
        let outliner = cx.entity().downgrade();
        let engine = settings.layout_engine.clone().unwrap_or_else(|| "dagre".into());
        let direction = settings.direction.clone().unwrap_or_else(|| "down".into());
        let theme = theme_title(&settings);
        h_stack()
            .id("d2-bar")
            .flex_1()
            .flex_wrap()
            .gap_1()
            .child(choice_button("d2-layout", format!("Layout: {}", title_of(&LAYOUT_ENGINES, &engine)), {
                let outliner = outliner.clone();
                move |menu, _, _| {
                    LAYOUT_ENGINES.iter().fold(menu, |menu, (name, title)| {
                        let (outliner, name) = (outliner.clone(), *name);
                        // Dagre Is D2's Default, So Choosing It Removes the Setting.
                        let value = (name != "dagre").then_some(name);
                        menu.item(PopupMenuItem::new(*title).checked(engine == name).on_click(move |_, window, cx| {
                            outliner
                                .update(cx, |this, cx| {
                                    this.change_d2(|source| config::set_config(source, config::LAYOUT_ENGINE, value), window, cx)
                                })
                                .ok();
                        }))
                    })
                }
            }))
            .child(choice_button("d2-direction", format!("Direction: {}", title_of(&DIRECTIONS, &direction)), {
                let outliner = outliner.clone();
                move |menu, _, _| {
                    DIRECTIONS.iter().fold(menu, |menu, (name, title)| {
                        let (outliner, name) = (outliner.clone(), *name);
                        let value = (name != "down").then_some(name);
                        menu.item(PopupMenuItem::new(*title).checked(direction == name).on_click(move |_, window, cx| {
                            outliner.update(cx, |this, cx| this.change_d2(|source| config::set_direction(source, value), window, cx)).ok();
                        }))
                    })
                }
            }))
            .child(choice_button("d2-theme", format!("Theme: {theme}"), {
                let (outliner, chosen) = (outliner.clone(), settings.theme_id);
                move |menu, _, _| theme_menu(menu, chosen, outliner.clone())
            }))
            .child(div().px_1().child(
                Checkbox::new("d2-sketch").label("Sketch").small().checked(settings.sketch).tooltip("Hand-Drawn Style").on_click({
                    let outliner = outliner.clone();
                    move |sketch, window, cx| {
                        let value = sketch.then_some("true");
                        outliner
                            .update(cx, |this, cx| this.change_d2(|source| config::set_config(source, config::SKETCH, value), window, cx))
                            .ok();
                    }
                }),
            ))
            .child(div().flex_1())
            .child(choice_button("d2-insert", "Insert".into(), {
                let outliner = outliner.clone();
                move |menu, _, _| insert_menu(menu, outliner.clone())
            }))
            .child(Button::new("d2-help").label("Help").small().ghost().selected(help).tooltip("D2 Syntax Guide").on_click(
                move |_, _, cx| {
                    outliner.update(cx, |this, cx| this.toggle_d2_help(cx)).ok();
                },
            ))
    }

    /// The D2 guide: a line of source and what it does, for each common construct.
    pub(crate) fn render_d2_help(&self) -> impl IntoElement + use<> {
        let palette = self.palette;
        v_stack()
            .id("d2-help-guide")
            .px_2()
            .py_1()
            .gap_0p5()
            .rounded_md()
            .border_1()
            .border_color(palette.rule)
            .bg(palette.ground)
            .text_size(ui(12.))
            .children(GUIDE.iter().map(|(source, meaning)| {
                h_stack()
                    .gap_3()
                    .child(div().w(px(200.)).flex_none().font_family(mono_family()).text_color(palette.syntax.keyword).child(*source))
                    .child(div().flex_1().text_color(palette.muted).child(*meaning))
            }))
            .child(
                h_stack().pt_1().child(
                    div()
                        .id("d2-tour")
                        .text_color(palette.link)
                        .cursor_pointer()
                        .child("Open the D2 Tour")
                        .on_click(|_, _, cx| cx.open_url(TOUR)),
                ),
            )
    }
}

/* === Public Functions === */

/* === Private Functions === */

/// A small toolbar button that opens the menu `menu`.
fn choice_button(
    id: &'static str, label: String, menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> impl IntoElement {
    Button::new(id).label(label).small().ghost().dropdown_caret(true).dropdown_menu_with_anchor(Anchor::TopLeft, menu)
}

/// The Insert menu: whole diagrams to start from, then small pieces to add at the caret.
fn insert_menu(menu: PopupMenu, outliner: WeakEntity<Outliner>) -> PopupMenu {
    let menu = STARTERS.iter().fold(menu.label("Starter Diagrams"), |menu, starter| {
        let (outliner, source) = (outliner.clone(), starter.source);
        menu.item(PopupMenuItem::new(starter.title).on_click(move |_, window, cx| {
            outliner.update(cx, |this, cx| this.change_d2(|before| add_starter(before, source), window, cx)).ok();
        }))
    });
    PIECES.iter().fold(menu.separator().label("Pieces"), |menu, piece| {
        let (outliner, source) = (outliner.clone(), piece.source);
        menu.item(PopupMenuItem::new(piece.title).on_click(move |_, window, cx| {
            outliner.update(cx, |this, cx| this.insert_d2(source, window, cx)).ok();
        }))
    })
}

/// The menu of themes: the app's own, then D2's.
fn theme_menu(menu: PopupMenu, chosen: Option<i64>, outliner: WeakEntity<Outliner>) -> PopupMenu {
    let menu = menu.scrollable(true).max_h(px(MENU_HEIGHT)).item(PopupMenuItem::new("App Theme").checked(chosen.is_none()).on_click({
        let outliner = outliner.clone();
        move |_, window, cx| {
            outliner.update(cx, |this, cx| this.change_d2(|source| config::set_config(source, config::THEME_ID, None), window, cx)).ok();
        }
    }));
    config::themes().into_iter().fold(menu.separator(), |menu, (id, name)| {
        let outliner = outliner.clone();
        menu.item(PopupMenuItem::new(name).checked(chosen == Some(id)).on_click(move |_, window, cx| {
            let value = id.to_string();
            outliner
                .update(cx, |this, cx| this.change_d2(|source| config::set_config(source, config::THEME_ID, Some(&value)), window, cx))
                .ok();
        }))
    })
}

/// The title of the source name `name` in `choices`, or the name itself when it is not one of them.
fn title_of(choices: &[(&str, &'static str)], name: &str) -> String {
    choices.iter().find(|(known, _)| *known == name).map_or_else(|| name.to_owned(), |(_, title)| (*title).to_owned())
}

/// The title of the theme `settings` name.
fn theme_title(settings: &Settings) -> String {
    match settings.theme_id {
        None => "App".into(),
        Some(id) => {
            config::themes().into_iter().find(|(known, _)| *known == id).map_or_else(|| id.to_string(), |(_, name)| name.to_owned())
        }
    }
}

/// Where the caret at `cursor` in `before` stands in `after`: in place before the first change, and
/// moved by the change in length after it.
fn shifted(before: &str, after: &str, cursor: usize) -> usize {
    let common = before.bytes().zip(after.bytes()).take_while(|(a, b)| a == b).count();
    let mut caret = if cursor <= common { cursor } else { (cursor + after.len()).saturating_sub(before.len()).max(common) };
    caret = caret.min(after.len());
    while !after.is_char_boundary(caret) {
        caret -= 1;
    }
    caret
}

/// `source` with `piece` on a line of its own after the line holding `cursor`, or in place of an
/// empty line, and the caret at the end of `piece`.
fn with_piece(source: &str, cursor: usize, piece: &str) -> (String, usize) {
    let line_start = source[..cursor].rfind('\n').map_or(0, |found| found + 1);
    let line_end = source[cursor..].find('\n').map_or(source.len(), |found| cursor + found);
    let line = &source[line_start..line_end];
    let indent = &line[..line.len() - line.trim_start().len()];
    let piece = piece.replace('\n', &format!("\n{indent}"));
    if line.trim().is_empty() {
        let text = format!("{}{indent}{piece}{}", &source[..line_start], &source[line_end..]);
        return (text, line_start + indent.len() + piece.len());
    }
    let text = format!("{}\n{indent}{piece}{}", &source[..line_end], &source[line_end..]);
    (text, line_end + 1 + indent.len() + piece.len())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_caret_keeps_its_place_across_a_change() {
        let before = "a -> b";
        let after = config::set_direction(before, Some("right"));
        assert_eq!(&after[shifted(before, &after, 6)..], "", "a caret at the end stays at the end");
        assert_eq!(&after[shifted(before, &after, 5)..], "b");
        assert_eq!(shifted("direction: right\na", "direction: left\na", 2), 2, "a caret before the change stays");
    }

    #[::core::prelude::v1::test]
    fn pieces_go_on_their_own_line() {
        assert_eq!(with_piece("", 0, "a -> b"), ("a -> b".into(), 6));
        assert_eq!(with_piece("x\ny", 1, "a"), ("x\na\ny".into(), 3));
        let (text, caret) = with_piece("g: {\n  x\n}", 7, "c: {\n  d\n}");
        assert_eq!(text, "g: {\n  x\n  c: {\n    d\n  }\n}");
        assert_eq!(&text[..caret], "g: {\n  x\n  c: {\n    d\n  }");
    }

    #[::core::prelude::v1::test]
    fn titles_name_the_settings() {
        assert_eq!(title_of(&LAYOUT_ENGINES, "elk"), "ELK");
        assert_eq!(title_of(&LAYOUT_ENGINES, "custom"), "custom");
        assert_eq!(theme_title(&Settings::default()), "App");
        assert_eq!(
            theme_title(&Settings {
                theme_id: Some(200),
                ..Settings::default()
            }),
            "Dark Mauve"
        );
    }
}

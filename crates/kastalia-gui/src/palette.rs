/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The command palette: Ctrl+Shift+P opens a box over the window that lists every menu command with
// its menu path and shortcut, filtered as it is typed. Up and Down pick, Enter runs and Escape
// closes. The commands come from the menus themselves, so a command added to a menu, or by a plugin
// later, appears here without a second list to keep.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, icon, v_stack};
use crate::keymap::Shortcuts;
use crate::menu::Menus;
use crate::theme::{mono_family, ui};

/* === Constants === */

/// Bindings that override the palette's box's own, such as Up and Down picking a row.
pub const PALETTE_INPUT: &str = "CommandPalette > Input";

/// The palette's width.
const WIDTH: f32 = 560.;

/* === Macros === */

gpui_kit::actions!(kastalia, [OpenCommandPalette, PaletteUp, PaletteDown, ClosePalette]);

/* === Type Aliases === */

/* === Structs === */

/// The palette's state: whether it is open, its box, every command and the ones the query keeps.
pub struct Palette {
    pub open: bool,
    pub input: Entity<InputState>,
    pub commands: Vec<Command>,
    pub rows: Vec<usize>,
    pub selected: usize,
    pub scroll: ScrollHandle,
}

/// One command: its menu path, the action it runs and the keys bound to it.
pub struct Command {
    pub title: String,
    pub path: String,
    pub action: Box<dyn Action>,
    pub keys: Option<String>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Palette {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            open: false,
            input: cx.new(|cx| InputState::new(window, cx).placeholder("Type a Command")),
            commands: Vec::new(),
            rows: Vec::new(),
            selected: 0,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Outliner {
    /// Opens the palette with every command listed.
    pub(crate) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let shortcuts = cx.try_global::<Shortcuts>().map(|shortcuts| shortcuts.0.clone()).unwrap_or_default();
        let mac = cfg!(target_os = "macos");
        self.palette_state.commands = Menus::standard(&self.settings)
            .commands()
            .into_iter()
            .chain(Menus::block_commands())
            // The Palette Does Not List Itself.
            .filter(|(_, _, action)| action.name() != OpenCommandPalette.name())
            .map(|(title, path, action)| {
                let command = action.name().rsplit("::").next().unwrap_or_default().to_owned();
                let keys = shortcuts
                    .iter()
                    .find(|shortcut| shortcut.command == command && (shortcut.context == "Global" || shortcut.context == "Editor"))
                    .map(|shortcut| crate::shortcuts::keys_label(&shortcut.keys, mac));
                Command { title, path, action, keys }
            })
            .chain(self.plugins.commands.iter().filter(|plugin| plugin.surfaces.contains(&crate::plugins::Surface::Palette)).map(
                |plugin| Command {
                    title: plugin.title.clone(),
                    path: format!("Plugins › {}", plugin.plugin),
                    action: Box::new(crate::plugins::RunPluginCommand {
                        package: plugin.package.clone(),
                        command: plugin.command.clone(),
                    }),
                    keys: None,
                },
            ))
            .collect();
        self.palette_state.open = true;
        self.palette_state.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.refresh_palette(cx);
        cx.notify();
    }

    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.palette_state.open {
            return;
        }
        self.palette_state.open = false;
        if self.editing.is_some() && self.commit_text(window, cx) {
            self.stop_editing();
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(crate) fn on_palette(&mut self, _: &Entity<InputState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                self.refresh_palette(cx);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => self.run_palette(None, window, cx),
            _ => {}
        }
    }

    fn refresh_palette(&mut self, cx: &App) {
        let query = self.palette_state.input.read(cx).value().to_string();
        let titles: Vec<String> = self.palette_state.commands.iter().map(|command| format!("{} {}", command.path, command.title)).collect();
        self.palette_state.rows = filter(&titles, &query);
        self.palette_state.selected = 0;
        self.palette_state.scroll.scroll_to_item(0);
    }

    pub(crate) fn move_palette(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.palette_state.rows.len() as isize;
        if count > 0 {
            self.palette_state.selected = (self.palette_state.selected as isize + delta).rem_euclid(count) as usize;
            self.palette_state.scroll.scroll_to_item(self.palette_state.selected);
        }
        cx.notify();
    }

    /// Runs the picked command, or the one in row `index`, once the palette has closed.
    pub(crate) fn run_palette(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let row = index.unwrap_or(self.palette_state.selected);
        let Some(command) = self.palette_state.rows.get(row).and_then(|at| self.palette_state.commands.get(*at)) else { return };
        let action = command.action.boxed_clone();
        #[cfg(feature = "media")]
        if action.partial_eq(&crate::media::InsertTimestamp) && self.editing.is_some() {
            self.palette_state.open = false;
            let focus = if self.coding.is_some() { self.code.focus_handle(cx) } else { self.editor.focus_handle(cx) };
            window.focus(&focus, cx);
            window.dispatch_action(action, cx);
            cx.notify();
            return;
        }
        if let Some((command, request)) = self.palette_plugin_request(action.as_ref(), window, cx) {
            self.close_palette(window, cx);
            if let Some(request) = request {
                self.send_plugin_command(command, request, window, cx);
            }
            return;
        }
        self.close_palette(window, cx);
        window.dispatch_action(action, cx);
    }

    /// The palette over the window, when open.
    pub(crate) fn render_palette(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.palette_state.open {
            return None;
        }
        let palette = self.palette;
        let rows: Vec<AnyElement> = self
            .palette_state
            .rows
            .iter()
            .enumerate()
            .filter_map(|(row, at)| {
                let command = self.palette_state.commands.get(*at)?;
                let selected = row == self.palette_state.selected;
                Some(
                    h_stack()
                        .id(("palette-row", row))
                        .gap_2()
                        .px_2()
                        .py_1p5()
                        .rounded(px(3.))
                        .cursor_pointer()
                        .when(selected, |item| item.bg(palette.plate))
                        .hover(move |item| item.bg(palette.plate))
                        .child(div().flex_none().text_size(ui(12.)).text_color(palette.faint).child(command.path.clone()))
                        .child(div().flex_1().min_w_0().truncate().text_size(ui(14.)).text_color(palette.ink).child(command.title.clone()))
                        .children(command.keys.clone().map(|keys| {
                            div().flex_none().font_family(mono_family()).text_size(ui(11.)).text_color(palette.muted).child(keys)
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.run_palette(Some(row), window, cx);
                            }),
                        )
                        .into_any_element(),
                )
            })
            .collect();
        let empty = rows.is_empty();
        Some(
            div()
                .id("palette-overlay")
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .pt(px(72.))
                .bg(palette.ink.opacity(0.18))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_palette(window, cx)))
                .child(
                    v_stack()
                        .id("command-palette")
                        .key_context("CommandPalette")
                        .on_action(cx.listener(|this, _: &PaletteUp, _, cx| this.move_palette(-1, cx)))
                        .on_action(cx.listener(|this, _: &PaletteDown, _, cx| this.move_palette(1, cx)))
                        .on_action(cx.listener(|this, _: &ClosePalette, window, cx| this.close_palette(window, cx)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .w(ui(WIDTH))
                        .max_h(px(480.))
                        .rounded_md()
                        .bg(palette.ground)
                        .border_1()
                        .border_color(palette.rule)
                        .shadow_lg()
                        .child(
                            h_stack()
                                .gap_2()
                                .px_3()
                                .py_2()
                                .border_b_1()
                                .border_color(palette.rule)
                                .child(icon("command", palette.muted, 16.))
                                .child(div().flex_1().child(Input::new(&self.palette_state.input).appearance(false).text_size(ui(15.)))),
                        )
                        .child(
                            v_stack()
                                .id("palette-rows")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .track_scroll(&self.palette_state.scroll)
                                .p_1()
                                .children(rows)
                                .when(empty, |list| {
                                    list.child(
                                        div().px_2().py_3().text_size(ui(13.)).text_color(palette.faint).child("No Matching Commands"),
                                    )
                                }),
                        ),
                ),
        )
    }
}

/* === Public Functions === */

/// The indices of `titles` that hold every word of `query`, in any case: first those that hold the
/// query's words one after the other, then those whose words start with them, then the rest, each
/// group in menu order.
pub fn filter(titles: &[String], query: &str) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut ranked: Vec<(u8, usize)> = Vec::new();
    for (index, title) in titles.iter().enumerate() {
        let lower = title.to_lowercase();
        if !words.iter().all(|word| lower.contains(word.as_str())) {
            continue;
        }
        let parts: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|part| !part.is_empty()).collect();
        let in_a_row =
            parts.windows(words.len().max(1)).any(|run| run.iter().zip(&words).all(|(part, word)| part.starts_with(word.as_str())));
        let starts = words.iter().all(|word| parts.iter().any(|part| part.starts_with(word.as_str())));
        ranked.push((u8::from(!in_a_row) + u8::from(!starts), index));
    }
    ranked.sort_unstable();
    ranked.into_iter().map(|(_, index)| index).collect()
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn every_word_must_match_and_word_starts_come_first() {
        let titles: Vec<String> =
            ["View Full Screen", "Edit Find…", "Edit Find and Replace…", "Go Back", "View Theme Dark"].map(String::from).to_vec();
        assert_eq!(filter(&titles, "find rep"), [2]);
        assert_eq!(filter(&titles, "ack"), [3], "a word may match inside");
        assert_eq!(filter(&titles, "e"), [1, 2, 0, 4], "word starts first, then matches inside");
        assert_eq!(filter(&titles, "").len(), titles.len());
        let titles = ["File Add Graph From Server", "File Publish Graph to Server", "File Add Server"].map(String::from);
        assert_eq!(filter(&titles, "add server"), [2, 0], "the words in a row come first");
        assert_eq!(filter(&titles, "server add"), [0, 2]);
    }
}

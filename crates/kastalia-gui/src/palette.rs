/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The command palette: Ctrl+Shift+P opens a box over the window that lists every command that can run
// now with its menu path and keys, and every page of Settings, filtered as it is typed. Up and Down
// pick, Enter runs and Escape closes, and the focus returns to where it was, so a command acts on the
// block still being edited. The commands come from the menus themselves, so a command added to a menu,
// or by a plugin later, appears here without a second list to keep.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::command::{Command as CommandList, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::{IndexPath, Sizable as _};
use gpui_kit::*;

// Local Imports
use crate::app::{Outliner, Route};
use crate::components::h_stack;
use crate::keymap::Shortcuts;
use crate::menu::{Menus, command_name};
use crate::settings_dialog::Page;
use crate::theme::ui;

/* === Constants === */

/// Bindings that override the palette's box's own, such as Up and Down picking a row.
pub const PALETTE_INPUT: &str = "CommandPalette > Input";

/// The palette's width and the most its list grows to; a smaller window shrinks them.
const WIDTH: f32 = 560.;
const HEIGHT: f32 = 420.;

/// The room left beside the palette, and above and below its list, when the window is small.
const MARGIN: f32 = 48.;
const LIST_MARGIN: f32 = 170.;

/* === Macros === */

gpui_kit::actions!(kastalia, [OpenCommandPalette, PaletteUp, PaletteDown, ClosePalette]);

/* === Type Aliases === */

/* === Structs === */

/// The open palette: its box and list, every command it offers and what had the focus before it.
pub struct Palette {
    pub state: Entity<CommandState>,
    pub commands: Vec<Command>,
    previous: Option<FocusHandle>,
}

/// One command: its title and menu path, what it runs and the keystrokes bound to it.
pub struct Command {
    pub title: String,
    pub path: String,
    pub run: Run,
    pub keys: Vec<Keystroke>,
}

/* === Enums === */

/// What picking a command does.
pub enum Run {
    Action(Box<dyn Action>),
    /// Opens Settings on a page.
    Settings(Page),
}

/* === Traits === */

/* === Implementations === */

impl Outliner {
    /// Opens the palette with every command that can run now.
    pub(crate) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_state.is_some() {
            return;
        }
        self.commit_text(window, cx);
        let shortcuts = cx.try_global::<Shortcuts>().map(|shortcuts| shortcuts.0.clone()).unwrap_or_default();
        let commands = Menus::standard(&self.settings)
            .commands()
            .into_iter()
            .chain(Menus::block_commands())
            .filter(|(_, _, action)| self.available(action.as_ref(), window, cx))
            .map(|(title, path, action)| {
                let command = command_name(action.as_ref());
                let bound = |context: &str| shortcuts.iter().find(|shortcut| shortcut.command == command && shortcut.context == context);
                let keys = bound("Global").or_else(|| bound("Editor")).map(|shortcut| shortcut.keys.clone()).unwrap_or_default();
                Command {
                    title,
                    path,
                    run: Run::Action(action),
                    keys,
                }
            })
            .chain(self.plugins.commands.iter().filter(|plugin| plugin.surfaces.contains(&crate::plugins::Surface::Palette)).map(
                |plugin| Command {
                    title: plugin.title.clone(),
                    path: format!("Plugins › {}", plugin.plugin),
                    run: Run::Action(Box::new(crate::plugins::RunPluginCommand {
                        package: plugin.package.clone(),
                        command: plugin.command.clone(),
                    })),
                    keys: Vec::new(),
                },
            ))
            .chain(Page::all().map(|page| Command {
                title: page.title().to_owned(),
                path: "Settings".to_owned(),
                run: Run::Settings(page),
                keys: Vec::new(),
            }))
            .collect();
        let state = cx.new(|cx| CommandState::new(window, cx));
        self.palette_state = Some(Palette {
            state: state.clone(),
            commands,
            previous: window.focused(cx),
        });
        state.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    /// Whether the command `action` would do something now, by the same rules its handler has.
    fn available(&self, action: &dyn Action, window: &Window, cx: &App) -> bool {
        let locked = |key: &str| crate::policy::get().locked(key).is_some();
        let block = || self.editing.is_some() || !self.selected_roots().is_empty();
        match command_name(action) {
            // The Palette Does Not List Itself.
            "OpenCommandPalette" => false,
            "GoBack" => self.can_travel(true),
            "GoForward" => self.can_travel(false),
            "ZoomIn" => block(),
            "ZoomOut" => matches!(self.route, Route::Block(_)),
            "TurnIntoPage" => block() && !self.read_only(),
            "CollapseAll" | "ExpandAll" => matches!(self.route, Route::Page(_) | Route::Block(_) | Route::Journals),
            "ToggleDocumentLayout" => matches!(self.route, Route::Page(_)) && !self.read_only(),
            "OpenPageSettings" => self.shown_page().is_some(),
            "FillMissingAudio" => self.shown_page().is_some() && !self.read_only(),
            "TextToSpeech" | "Translate" | "SpeechToText" | "Dictate" => self.editing.is_some() && !self.read_only(),
            "InsertTimestamp" => {
                self.editing.is_some() && self.has_recording(cx) && !self.code_box.language.focus_handle(cx).is_focused(window)
            }
            "ExportFigurePng" | "ExportFigureSvg" | "ExportFigurePdf" => self.figure_target().is_some(),
            "PublishGraph" => self.registry.get(&self.graph_name).is_some_and(|graph| self.publishable(&graph.name, &graph.path).is_ok()),
            "RenameGraph" => self.registry.get(&self.graph_name).is_some(),
            "BackUpGraph" | "ShowBackups" => self.workspace.path().is_some(),
            "AddBibliographySource" => self.graph_typst_folder().is_some() && self.config_dir.is_some() && !self.read_only(),
            "OpenTypstFolder" => self.graph_typst_folder().is_some(),
            "OpenUserTypstFolder" => self.user_typst_folder().is_some(),
            "ThemeSystem" | "ThemeLight" | "ThemeDark" | "NextTheme" => !locked("theme"),
            "IncreaseTextSize" | "DecreaseTextSize" | "ResetTextSize" => !locked("zoom"),
            "ToggleWideMode" => !locked("wide_mode"),
            "ToggleVimMode" => !locked("editor.vim"),
            "ToggleRightSidebar" => !locked("right_sidebar"),
            _ => true,
        }
    }

    /// Closes the palette and gives the focus back to what had it, so an edit goes on where it was.
    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = self.palette_state.take() else { return };
        match palette.previous.filter(|previous| self.focus.contains(previous, window)) {
            Some(previous) => window.focus(&previous, cx),
            None => {
                window.focus(&self.focus, cx);
                self.end_left_edit(window, cx);
            }
        }
        cx.notify();
    }

    fn move_palette(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(palette) = &self.palette_state else { return };
        palette.state.update(cx, |state, cx| {
            let count = state.matched_count() as isize;
            if count > 0 {
                let from = state.selected_index().map_or(0, |index| index.row as isize);
                state.set_selected_index(Some(IndexPath::new((from + delta).rem_euclid(count) as usize)), window, cx);
            }
        });
    }

    /// Runs the command at `index`, once the palette has closed and the focus is back.
    fn run_palette(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(command) = self.palette_state.as_ref().and_then(|palette| palette.commands.get(index)) else { return };
        match &command.run {
            Run::Settings(page) => {
                let (outliner, page) = (cx.entity().downgrade(), *page);
                self.close_palette(window, cx);
                window.defer(cx, move |window, cx| crate::settings_dialog::open(window, cx, outliner, Some(page)));
            }
            Run::Action(action) => {
                let action = action.boxed_clone();
                let plugin = self.palette_plugin_request(action.as_ref(), window, cx);
                self.close_palette(window, cx);
                match plugin {
                    Some((command, Some(request))) => self.send_plugin_command(command, request, window, cx),
                    Some((_, None)) => {}
                    None => window.dispatch_action(action, cx),
                }
            }
        }
        // What the Command Opened May Have Taken the Focus Before the Block Was Drawn With It Again, So
        // the Block Never Saw It Leave.
        cx.spawn_in(window, async move |this, cx| {
            this.update_in(cx, |this, window, cx| {
                if this.palette_state.is_none() {
                    this.end_left_edit(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The palette over the window, when open.
    pub(crate) fn render_palette(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let open = self.palette_state.as_ref()?;
        let palette = self.palette;
        let titles: Vec<String> = open.commands.iter().map(|command| format!("{} {}", command.path, command.title)).collect();
        let picks = filter(&titles, &open.state.read(cx).query(cx));
        let items = picks.iter().map(|&index| {
            let Command { title, path, keys, .. } = &open.commands[index];
            let (label, path, keys) = (SharedString::from(title), SharedString::from(path), keys.clone());
            CommandItem::new().label(label.clone()).child(move |_, _| {
                h_stack()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(div().flex_none().text_size(ui(12.)).text_color(palette.faint).child(path.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_size(ui(14.)).text_color(palette.ink).child(label.clone()))
                    .child(crate::shortcuts::keys(&keys))
            })
        });
        let (viewport, rem) = (window.viewport_size(), window.rem_size());
        let outliner = cx.entity().downgrade();
        let list = CommandList::new(&open.state)
            .filterable(false)
            .large()
            .placeholder("Type a Command")
            .aria_label("Command Palette")
            .max_h(ui(HEIGHT).to_pixels(rem).min(viewport.height - px(LIST_MARGIN)))
            .group(CommandGroup::new().items(items))
            .on_query(cx.listener(|_, _, _, cx| cx.notify()))
            .on_confirm(move |index, window, cx| {
                let Some(&pick) = picks.get(index.row) else { return };
                outliner.update(cx, |this, cx| this.run_palette(pick, window, cx)).ok();
            })
            .empty(move |_, _, _| div().px_2().py_3().text_size(ui(13.)).text_color(palette.faint).child("No Matching Commands"));
        Some(
            div()
                .id("palette-overlay")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(72.))
                .bg(palette.ink.opacity(0.18))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_palette(window, cx);
                    }),
                )
                .child(
                    div()
                        .id("command-palette")
                        .key_context("CommandPalette")
                        .on_action(cx.listener(|this, _: &PaletteUp, window, cx| this.move_palette(-1, window, cx)))
                        .on_action(cx.listener(|this, _: &PaletteDown, window, cx| this.move_palette(1, window, cx)))
                        .on_action(cx.listener(|this, _: &ClosePalette, window, cx| this.close_palette(window, cx)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .w(ui(WIDTH).to_pixels(rem).min(viewport.width - px(MARGIN)))
                        .shadow_lg()
                        .child(list),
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

/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The application menu bar: File, Edit, View, Go, Graph and Help, open to additions.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::component::GlobalState;
use gpui_kit::{App, Menu, MenuItem};

// Local Imports
use crate::app::{RedoEdit, UndoEdit};
use crate::find::{Find, FindAndReplace, FindNext, FindPrevious};
use crate::settings::{Choice, Panel, Settings};
use crate::zoom::{CollapseAll, ExpandAll, ZoomIn, ZoomOut};

/* === Constants === */

/* === Macros === */

gpui_kit::actions!(
    kastalia,
    [
        NewGraph,
        OpenGraph,
        ConnectToServer,
        ManageGraphs,
        PublishGraph,
        RenameGraph,
        AddServer,
        ImportLogseq,
        ImportMarkdown,
        BackUpGraph,
        RestoreBackup,
        ShowBackups,
        ExportPdf,
        ExportPdfA,
        ExportMarkdown,
        ExportGraphMarkdown,
        ExportWebsite,
        OpenSettings,
        Quit,
        ToggleRightSidebar,
        ToggleWideMode,
        ShowPagesPanel,
        ShowAgentEdits,
        ShowOutline,
        ThemeSystem,
        ThemeLight,
        ThemeDark,
        NextTheme,
        IncreaseTextSize,
        DecreaseTextSize,
        ResetTextSize,
        ToggleFullScreen,
        FocusSearch,
        GoJournals,
        GoPages,
        GoTags,
        GoProperties,
        GoTasks,
        GoGraph,
        GoBack,
        GoForward,
        ShowShortcuts,
        About,
        CheckForUpdates
    ]
);

/* === Type Aliases === */

/* === Structs === */

/// The menus in order, each with its items. Built from the standard set, then extended with `add`,
/// so a later contribution such as a plugin's lands in the menu it names.
pub struct Menus(Vec<Menu>);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Menus {
    /// File, Edit, View, Go, Graph and Help, with the current settings checked under View.
    pub fn standard(settings: &Settings) -> Self {
        let (theme, panel) = (&settings.theme, settings.panel);
        let named = |name: &str| matches!(theme, Choice::Named(current) if current == name);
        let file = Menu::new("File").items([
            MenuItem::action("New Graph…", NewGraph),
            MenuItem::action("Open Graph…", OpenGraph),
            MenuItem::action("Add Graph From Server…", ConnectToServer),
            MenuItem::action("Publish Graph to Server…", PublishGraph),
            MenuItem::action("Rename Graph…", RenameGraph),
            MenuItem::action("Manage Graphs…", ManageGraphs),
            MenuItem::separator(),
            MenuItem::action("Add Server…", AddServer),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::submenu(Menu::new("Import").items([
                MenuItem::action("Logseq DB Graph…", ImportLogseq),
                MenuItem::action("Markdown Folder (Logseq, Obsidian)…", ImportMarkdown),
            ])),
            MenuItem::submenu(Menu::new("Export").items([
                MenuItem::action("Pages as PDF…", ExportPdf),
                MenuItem::action("Pages as Markdown…", ExportMarkdown),
                MenuItem::action("Graph as Markdown…", ExportGraphMarkdown),
                MenuItem::action("Public Pages as Website…", ExportWebsite),
            ])),
            MenuItem::submenu(Menu::new("Backups").items([
                MenuItem::action("Back Up Graph…", BackUpGraph),
                MenuItem::action("Restore From Backup…", RestoreBackup),
                MenuItem::action("Show Backups Folder", ShowBackups),
            ])),
            MenuItem::action("Unused Files…", crate::unused::ShowUnusedFiles),
            MenuItem::separator(),
            MenuItem::action("Quit", Quit),
        ]);
        let mut menus = Self(vec![
            file,
            Menu::new("Edit").items([
                MenuItem::action("Undo", UndoEdit),
                MenuItem::action("Redo", RedoEdit),
                MenuItem::separator(),
                MenuItem::action("Find…", Find),
                MenuItem::action("Find and Replace…", FindAndReplace),
                MenuItem::action("Find Next", FindNext),
                MenuItem::action("Find Previous", FindPrevious),
            ]),
            Menu::new("View").items([
                MenuItem::action("Right Sidebar", ToggleRightSidebar),
                MenuItem::submenu(Menu::new("Panels").items(Panel::ALL.map(|each| match each {
                    Panel::Pages => checked(each.title(), ShowPagesPanel, panel == each),
                    Panel::AgentEdits => checked(each.title(), ShowAgentEdits, panel == each),
                    Panel::Outline => checked(each.title(), ShowOutline, panel == each),
                }))),
                MenuItem::separator(),
                MenuItem::action("Collapse All Blocks", CollapseAll),
                MenuItem::action("Expand All Blocks", ExpandAll),
                MenuItem::action("Document Layout", crate::document::ToggleDocumentLayout),
                checked("Wide Mode", ToggleWideMode, settings.wide_mode),
                MenuItem::action("Page Settings…", crate::page_settings::OpenPageSettings),
                MenuItem::separator(),
                checked("Vim Mode", crate::vim::ToggleVimMode, settings.editor.vim),
                MenuItem::separator(),
                MenuItem::action("Increase Text Size", IncreaseTextSize),
                MenuItem::action("Decrease Text Size", DecreaseTextSize),
                MenuItem::action("Reset Text Size", ResetTextSize),
                MenuItem::separator(),
                MenuItem::action("Full Screen", ToggleFullScreen),
                MenuItem::separator(),
                MenuItem::submenu(Menu::new("Theme").items([
                    checked("System", ThemeSystem, *theme == Choice::System),
                    checked("Light", ThemeLight, named("Light")),
                    checked("Dark", ThemeDark, named("Dark")),
                    MenuItem::separator(),
                    MenuItem::action("Next Theme", NextTheme),
                ])),
            ]),
            Menu::new("Go").items([
                MenuItem::action("Back", GoBack),
                MenuItem::action("Forward", GoForward),
                MenuItem::separator(),
                MenuItem::action("Search…", FocusSearch),
                MenuItem::separator(),
                MenuItem::action("Journals", GoJournals),
                MenuItem::action("Pages", GoPages),
                MenuItem::action("Tags", GoTags),
                MenuItem::action("Properties", GoProperties),
                MenuItem::action("Tasks", GoTasks),
                MenuItem::action("Graph View", GoGraph),
            ]),
            Menu::new("Graph").items([
                MenuItem::action("Add Bibliography Source…", crate::sources::AddBibliographySource),
                MenuItem::action("Text to Speech…", crate::voice::TextToSpeech),
                MenuItem::action("Translate…", crate::voice::Translate),
                MenuItem::action("Speech to Text…", crate::voice::SpeechToText),
                MenuItem::action("Dictate…", crate::voice::Dictate),
                MenuItem::action("Fill Missing Audio", crate::voice::FillMissingAudio),
                MenuItem::separator(),
                MenuItem::action("Open Typst Folder", crate::typst_folder::OpenTypstFolder),
                MenuItem::action("Open My Typst Folder", crate::typst_folder::OpenUserTypstFolder),
            ]),
            Menu::new("Help").items([
                MenuItem::action("Command Palette…", crate::palette::OpenCommandPalette),
                MenuItem::action(crate::welcome::TITLE, crate::welcome::ShowWelcome),
                MenuItem::action("What's New", crate::whats_new::ShowWhatsNew),
                MenuItem::action("Keyboard Shortcuts", ShowShortcuts),
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action(format!("About {}", crate::pack::label()), About),
            ]),
        ]);
        // macOS Takes the First Menu as the Application Menu, Named After the App.
        if cfg!(target_os = "macos") {
            menus.0.insert(
                0,
                Menu::new(crate::pack::label()).items([
                    MenuItem::action(format!("About {}", crate::pack::label()), About),
                    MenuItem::action("Check for Updates…", CheckForUpdates),
                    MenuItem::action("Settings…", OpenSettings),
                    MenuItem::separator(),
                    MenuItem::action(format!("Quit {}", crate::pack::label()), Quit),
                ]),
            );
        }
        menus
    }

    /// Appends `items` to the menu called `name`, or adds that menu before Help.
    #[allow(dead_code, reason = "the extension point for plugins, which do not exist yet")]
    pub fn add(mut self, name: &str, items: impl IntoIterator<Item = MenuItem>) -> Self {
        match self.0.iter_mut().find(|menu| menu.name.as_ref() == name) {
            Some(menu) => menu.items.extend(items),
            None => {
                let at = self.0.iter().position(|menu| menu.name.as_ref() == "Help").unwrap_or(self.0.len());
                self.0.insert(at, Menu::new(name.to_owned()).items(items));
            }
        }
        self
    }

    /// Every command in the menus, once each, as its name, its menu path and its action.
    pub fn commands(&self) -> Vec<(String, String, Box<dyn gpui_kit::Action>)> {
        fn walk(items: &[MenuItem], path: &str, out: &mut Vec<(String, String, Box<dyn gpui_kit::Action>)>) {
            for item in items {
                match item {
                    MenuItem::Action { name, action, .. } => {
                        if !out.iter().any(|(_, _, seen)| seen.partial_eq(action.as_ref())) {
                            out.push((name.trim_end_matches('…').to_owned(), path.to_owned(), action.boxed_clone()));
                        }
                    }
                    MenuItem::Submenu(menu) => walk(&menu.items, &format!("{path} › {}", menu.name), out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        for menu in &self.0 {
            walk(&menu.items, &menu.name, &mut out);
        }
        out
    }

    /// Commands that act on the block being edited or selected. The menu bar holds only app, graph
    /// and page commands, so these are offered by the command palette, by their keys and by the
    /// block's own toolbar and menus, never by the bar.
    pub fn block_commands() -> Vec<(String, String, Box<dyn gpui_kit::Action>)> {
        let commands: Vec<(&str, Box<dyn gpui_kit::Action>)> = vec![
            ("Turn Block Into Page", Box::new(crate::restructure::TurnIntoPage)),
            ("Zoom Into Block", Box::new(ZoomIn)),
            ("Zoom Out of Block", Box::new(ZoomOut)),
            ("Export Drawing or Diagram as PNG", Box::new(crate::figure::ExportFigurePng)),
            ("Export Drawing or Diagram as SVG", Box::new(crate::figure::ExportFigureSvg)),
            ("Export Drawing or Diagram as PDF", Box::new(crate::figure::ExportFigurePdf)),
            ("Insert Timestamp", Box::new(crate::media::InsertTimestamp)),
        ];
        commands.into_iter().map(|(title, action)| (title.to_owned(), "Block".to_owned(), action)).collect()
    }

    /// The menus' names in order.
    #[cfg(test)]
    pub fn names(&self) -> Vec<String> {
        self.0.iter().map(|menu| menu.name.to_string()).collect()
    }

    /// Hands the menus to the system menu bar on macOS, and to the in-window bar elsewhere.
    pub fn install(self, cx: &mut App) {
        if cfg!(target_os = "macos") {
            cx.set_menus(self.0);
        } else {
            GlobalState::global_mut(cx).set_app_menus(self.0.into_iter().map(Menu::owned).collect());
        }
    }
}

/* === Public Functions === */

/// The name keybinding files give `action`: `GoBack` for `kastalia::GoBack`.
pub fn command_name(action: &dyn gpui_kit::Action) -> &'static str {
    action.name().rsplit("::").next().unwrap_or_default()
}

/* === Private Functions === */

fn checked(name: &str, action: impl gpui_kit::Action, checked: bool) -> MenuItem {
    match MenuItem::action(name.to_owned(), action) {
        MenuItem::Action { name, action, os_action, disabled, .. } => MenuItem::Action {
            name,
            action,
            os_action,
            checked,
            disabled,
        },
        item => item,
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn additions_join_their_menu_or_go_before_help() {
        let menus = Menus::standard(&Settings::default()).add("Go", [MenuItem::separator()]).add("Plugins", []);
        let expected = ["File", "Edit", "View", "Go", "Graph", "Plugins", "Help"];
        assert_eq!(menus.names().iter().rev().take(expected.len()).rev().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn the_menu_bar_holds_no_block_commands() {
        let bar = Menus::standard(&Settings::default()).commands();
        for (title, _, action) in Menus::block_commands() {
            assert!(!bar.iter().any(|(_, _, shown)| shown.partial_eq(action.as_ref())), "{title} is a block command");
        }
    }
}

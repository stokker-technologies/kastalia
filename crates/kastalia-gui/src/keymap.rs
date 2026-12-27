/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Keybindings from TOML: the shipped defaults, then the user's overrides.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

// Third Party Imports
use gpui_kit::{App, Global, KeyBinding, KeyBindingContextPredicate, Keystroke, OperatingSystem};

// Local Imports
use crate::app::{BLOCK_INPUT, DRAWING_TEXT, OUTLINER};

/* === Constants === */

/// The shipped bindings, a mix of Logseq and VS Code conventions.
pub const DEFAULT: &str = include_str!("../keybindings/default.toml");

const USER: &str = "# Your keybindings. A binding here replaces the same keys in default.toml, and \"\" turns one\n# off. Copy a table header and a line from default.toml to start, for example:\n#\n# [Global]\n# \"secondary-shift-p\" = \"FocusSearch\"\n";

/* === Macros === */

/* === Type Aliases === */

/// Bindings by context, then keys, to command names.
type Table = BTreeMap<String, BTreeMap<String, String>>;

/* === Structs === */

/// One binding in effect, for the shortcuts sheet and the command palette: its context table, the
/// keystrokes pressed one after the other, and its command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub context: String,
    pub keys: Vec<Keystroke>,
    pub command: String,
}

/// The bindings in effect, defaults and the user's together.
#[derive(Default)]
pub struct Shortcuts(pub Vec<Shortcut>);

/// What went wrong reading the keybindings, for the window to show.
#[derive(Default)]
pub struct Problems(pub Vec<String>);

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Global for Problems {}

impl Global for Shortcuts {}

/* === Public Functions === */

/// Binds the default keybindings and, with a `folder`, writes `default.toml` there for reference and
/// layers `user.toml` over it. Problems are kept in the [`Problems`] global.
pub fn bind(folder: Option<&Path>, cx: &mut App) {
    let os = cx.platform_info().os;
    let mut problems = Vec::new();
    let mut table: Table = toml::from_str(DEFAULT).expect("the shipped keybindings parse");
    if let Some(folder) = folder {
        if let Err(error) = write_files(folder, DEFAULT) {
            problems.push(format!("Cannot write the keybindings folder: {error}"));
        }
        match std::fs::read_to_string(folder.join("user.toml")).map(|text| toml::from_str::<Table>(&text)) {
            Ok(Ok(user)) => merge(&mut table, user, os),
            Ok(Err(error)) => problems.push(format!("user.toml is not valid TOML: {error}")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => problems.push(format!("Cannot read user.toml: {error}")),
        }
    }
    let mut bindings = Vec::new();
    let mut shown = Vec::new();
    for (context, keys) in &table {
        let predicate = match predicate(context) {
            Ok(predicate) => predicate,
            Err(problem) => {
                problems.push(problem);
                continue;
            }
        };
        for (keystrokes, command) in keys {
            let action = match cx.build_action(&format!("kastalia::{command}"), None) {
                Ok(action) => action,
                Err(_) => {
                    problems.push(format!("Unknown command {command:?} for {keystrokes}"));
                    continue;
                }
            };
            match KeyBinding::load(keystrokes, action, predicate.clone(), false, None, cx) {
                Ok(binding) => {
                    if context == "Editor" && command == "InsertTimestamp" {
                        let code = Some(Rc::new(KeyBindingContextPredicate::parse("CodeBlock > Input").unwrap()));
                        bindings
                            .push(KeyBinding::load(keystrokes, Box::new(crate::media::InsertTimestamp), code, false, None, cx).unwrap());
                    }
                    bindings.push(binding);
                    shown.push(Shortcut {
                        context: context.clone(),
                        keys: chord(keystrokes, os).unwrap_or_default(),
                        command: command.clone(),
                    });
                }
                Err(_) => problems.push(format!("Cannot read the keys {keystrokes:?}")),
            }
        }
    }
    cx.bind_keys(bindings);
    for problem in &problems {
        tracing::warn!(%problem, "keybindings");
    }
    cx.set_global(Problems(problems));
    cx.set_global(Shortcuts(shown));
}

/* === Private Functions === */

/// Lays `user` over `table`: the same keys in the same context are replaced, however either file
/// writes them, and `""` removes them.
fn merge(table: &mut Table, user: Table, os: OperatingSystem) {
    for (context, keys) in user {
        let target = table.entry(context).or_default();
        for (keystrokes, command) in keys {
            match chord(&keystrokes, os) {
                Some(pressed) => target.retain(|known, _| chord(known, os).as_ref() != Some(&pressed)),
                None => {
                    target.remove(&keystrokes);
                }
            }
            if !command.is_empty() {
                target.insert(keystrokes, command);
            }
        }
    }
}

/// The keystrokes of `keys`, such as `g g`, as `os` reads them: `secondary-k` and `ctrl-k` are the same
/// on Windows. `None` when one cannot be read.
fn chord(keys: &str, os: OperatingSystem) -> Option<Vec<Keystroke>> {
    keys.split_whitespace().map(|stroke| Keystroke::parse_with_os(stroke, os).ok()).collect()
}

/// The key context a table names: `Global` matches everywhere.
fn predicate(context: &str) -> Result<Option<Rc<KeyBindingContextPredicate>>, String> {
    let source = match context {
        "Global" => return Ok(None),
        "Outliner" => OUTLINER,
        "Editor" => BLOCK_INPUT,
        "DrawingText" => DRAWING_TEXT,
        "Search" => crate::search::SEARCH_INPUT,
        "Find" => crate::find::FIND_INPUT,
        "Palette" => crate::palette::PALETTE_INPUT,
        "Selection" => crate::selection::SELECTION_PREDICATE,
        "VimNormal" => crate::vim::VIM_NORMAL_PREDICATE,
        "Title" => crate::rename::TITLE_INPUT,
        other => other,
    };
    KeyBindingContextPredicate::parse(source)
        .map(|predicate| Some(Rc::new(predicate)))
        .map_err(|_| format!("Unknown keybinding context {context:?}"))
}

fn write_files(folder: &Path, defaults: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let default = folder.join("default.toml");
    if std::fs::read_to_string(&default).ok().as_deref() != Some(defaults) {
        std::fs::write(default, defaults)?;
    }
    let user = folder.join("user.toml");
    if !user.exists() {
        std::fs::write(user, USER)?;
    }
    Ok(())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn timestamp_command_is_a_block_command(cx: &mut gpui_kit::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            bind(Some(dir.path()), cx);
            assert!(cx.build_action("kastalia::InsertTimestamp", None).is_ok());
            let keys = chord("secondary-shift-t", cx.platform_info().os);
            assert!(
                cx.global::<Shortcuts>()
                    .0
                    .iter()
                    .any(|s| s.command == "InsertTimestamp" && s.context == "Editor" && Some(&s.keys) == keys.as_ref())
            );
            assert!(std::fs::read_to_string(dir.path().join("default.toml")).unwrap().contains("InsertTimestamp"));
            // A Block Command: Offered by the Command Palette, Never by the Menu Bar.
            let menus = crate::menu::Menus::standard(&Default::default());
            assert!(!menus.commands().iter().any(|(name, _, _)| name == "Insert Timestamp"));
            assert!(crate::menu::Menus::block_commands().iter().any(|(name, _, _)| name == "Insert Timestamp"));
        });
    }

    #[::core::prelude::v1::test]
    fn user_bindings_replace_and_remove_defaults() {
        let mut table: Table = toml::from_str(DEFAULT).unwrap();
        let user: Table = toml::from_str("[Global]\n\"secondary-q\" = \"\"\n\"secondary-=\" = \"DecreaseTextSize\"\n").unwrap();
        merge(&mut table, user, OperatingSystem::Windows);
        assert!(!table["Global"].contains_key("secondary-q"), "an empty command turns a binding off");
        assert_eq!(table["Global"]["secondary-="], "DecreaseTextSize");
        assert_eq!(table["Editor"]["tab"], "IndentBlock", "other bindings stay");
    }

    #[::core::prelude::v1::test]
    fn a_user_binding_replaces_the_same_keys_written_another_way() {
        for (os, modifier) in [(OperatingSystem::Windows, "ctrl"), (OperatingSystem::Linux, "ctrl"), (OperatingSystem::Mac, "cmd")] {
            let shipped =
                "[Global]\n'secondary-k' = 'FocusSearch'\n'secondary-k secondary-shift-p' = 'Quit'\n[Editor]\n'secondary-k' = 'InsertLink'";
            let mut table: Table = toml::from_str(shipped).unwrap();
            let user = format!("[Global]\n'{modifier}-k' = 'GoBack'\n'{modifier}-k shift-{modifier}-p' = ''");
            merge(&mut table, toml::from_str(&user).unwrap(), os);
            assert_eq!(table["Global"], [(format!("{modifier}-k"), "GoBack".to_owned())].into());
            assert_eq!(table["Editor"]["secondary-k"], "InsertLink", "other contexts keep the keys");
        }
    }
}

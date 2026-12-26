/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Keyboard Shortcuts sheet, Help > Keyboard Shortcuts: every binding in effect, the user's
// overrides included, grouped by where it works, with keys written the way the platform writes them.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::*;

// Local Imports
use crate::components::{h_stack, label, v_stack};
use crate::keymap::{Shortcut, Shortcuts};
use crate::theme::{Palette, mono_family, ui};

/* === Constants === */

/// The context tables in the order the sheet shows them, with their headings.
const SECTIONS: [(&str, &str); 10] = [
    ("Global", "Everywhere"),
    ("Outliner", "Outliner"),
    ("Editor", "Editing a Block"),
    ("DrawingText", "Text in a Drawing"),
    ("Selection", "Selected Blocks"),
    ("VimNormal", "Vim Normal Mode"),
    ("Search", "Search"),
    ("Palette", "Command Palette"),
    ("Find", "Find and Replace"),
    ("Title", "Renaming a Page"),
];

/// Modifier names in keybinding files, as the sheet writes them on macOS and elsewhere.
const MODIFIERS: [(&str, &str, &str); 6] = [
    ("secondary", "⌘", "Ctrl"),
    ("cmd", "⌘", "Win"),
    ("ctrl", "⌃", "Ctrl"),
    ("alt", "⌥", "Alt"),
    ("shift", "⇧", "Shift"),
    ("fn", "fn", "Fn"),
];

/* === Public Functions === */

/// Opens the sheet.
pub fn open(window: &mut Window, cx: &mut App) {
    crate::dialog::open_sized(window, cx, "Keyboard Shortcuts", 620., move |_, cx| {
        let palette = Palette::get(cx);
        let shortcuts = cx.try_global::<Shortcuts>().map(|shortcuts| shortcuts.0.clone()).unwrap_or_default();
        let mac = cfg!(target_os = "macos");
        v_stack()
            .id("shortcuts")
            .h(px(440.))
            .overflow_y_scroll()
            .gap_3()
            .pr_2()
            .children(SECTIONS.iter().filter_map(|(context, heading)| {
                let rows = rows(&shortcuts, context, mac);
                (!rows.is_empty()).then(|| {
                    v_stack().gap_1().child(label(heading, &palette)).children(rows.into_iter().map(|(command, keys)| {
                        h_stack()
                            .h(px(26.))
                            .px_2()
                            .rounded(px(2.))
                            .hover(|row| row.bg(palette.plate))
                            .text_size(ui(13.5))
                            .child(div().flex_1().min_w_0().truncate().child(command))
                            .child(div().font_family(mono_family()).text_size(ui(12.5)).text_color(palette.muted).child(keys))
                    }))
                })
            }))
            .into_any_element()
    });
}

/* === Private Functions === */

/// The rows of one context: each command once, with every key that runs it, sorted by command.
fn rows(shortcuts: &[Shortcut], context: &str, mac: bool) -> Vec<(String, String)> {
    let mut rows: Vec<(String, Vec<String>)> = Vec::new();
    for shortcut in shortcuts.iter().filter(|shortcut| shortcut.context == context) {
        let command = command_label(&shortcut.command);
        let keys = keys_label(&shortcut.keys, mac);
        match rows.iter_mut().find(|(existing, _)| *existing == command) {
            Some((_, all)) => all.push(keys),
            None => rows.push((command, vec![keys])),
        }
    }
    rows.sort();
    rows.into_iter().map(|(command, keys)| (command, keys.join("  or  "))).collect()
}

/// A command name as words: `GoJournals` as `Go Journals`.
fn command_label(command: &str) -> String {
    let mut out = String::with_capacity(command.len() + 4);
    for (index, c) in command.char_indices() {
        if index > 0 && c.is_uppercase() {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// Keystrokes as the platform writes them: `secondary-shift-z` as `⌘⇧Z` on macOS and `Ctrl+Shift+Z`
/// elsewhere. A chord's strokes are separated by spaces.
pub fn keys_label(keys: &str, mac: bool) -> String {
    keys.split_whitespace()
        .map(|stroke| {
            let mut parts: Vec<String> = Vec::new();
            let mut rest = stroke;
            'modifiers: loop {
                for (name, symbol, word) in MODIFIERS {
                    if let Some(after) = rest.strip_prefix(name).and_then(|after| after.strip_prefix('-')).filter(|after| !after.is_empty())
                    {
                        parts.push(if mac { symbol } else { word }.to_owned());
                        rest = after;
                        continue 'modifiers;
                    }
                }
                break;
            }
            parts.push(key_label(rest).to_owned());
            parts.join(if mac { "" } else { "+" })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn key_label(key: &str) -> String {
    match key {
        "up" => "↑".into(),
        "down" => "↓".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        "enter" => "Enter".into(),
        "escape" => "Esc".into(),
        "backspace" => "Backspace".into(),
        "delete" => "Delete".into(),
        "tab" => "Tab".into(),
        "space" => "Space".into(),
        key => {
            let mut chars = key.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        }
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn keys_read_as_the_platform_writes_them() {
        assert_eq!(keys_label("secondary-shift-z", false), "Ctrl+Shift+Z");
        assert_eq!(keys_label("secondary-shift-z", true), "⌘⇧Z");
        assert_eq!(keys_label("secondary--", false), "Ctrl+-");
        assert_eq!(keys_label("alt-left", false), "Alt+←");
        assert_eq!(command_label("GoJournals"), "Go Journals");
    }

    #[::core::prelude::v1::test]
    fn a_command_bound_twice_is_one_row() {
        let shortcut = |keys: &str, command: &str| Shortcut {
            context: "Global".into(),
            keys: keys.into(),
            command: command.into(),
        };
        let rows = rows(
            &[shortcut("secondary-k", "FocusSearch"), shortcut("secondary-p", "FocusSearch"), shortcut("alt-left", "GoBack")],
            "Global",
            false,
        );
        assert_eq!(rows, [("Focus Search".to_owned(), "Ctrl+K  or  Ctrl+P".to_owned()), ("Go Back".to_owned(), "Alt+←".to_owned())]);
    }
}

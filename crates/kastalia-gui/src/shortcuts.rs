/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Keyboard Shortcuts sheet, Help > Keyboard Shortcuts: every binding in effect, the user's
// overrides included, grouped by where it works, under the title its menu gives it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;

// Third Party Imports
use gpui_kit::component::kbd::Kbd;
use gpui_kit::*;

// Local Imports
use crate::components::{h_stack, label, v_stack};
use crate::keymap::{Shortcut, Shortcuts};
use crate::menu::{Menus, command_name};
use crate::settings::Settings;
use crate::theme::{Palette, ui};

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

/// The titles of the commands no menu lists, by command name.
const TITLES: [(&str, &str); 50] = [
    ("AttachToBlock", "Attach File"),
    ("BackspaceBlock", "Merge Into Block Above"),
    ("CancelRename", "Cancel Renaming"),
    ("CloseFind", "Close Find"),
    ("ClosePalette", "Close Command Palette"),
    ("CloseSearch", "Close Search"),
    ("CollapseBlock", "Collapse Block"),
    ("CopySelection", "Copy Blocks"),
    ("CutSelection", "Cut Blocks"),
    ("CycleTask", "Change Task State"),
    ("DeleteSelection", "Delete Blocks"),
    ("EditSelection", "Edit Block"),
    ("ExpandBlock", "Expand Block"),
    ("ExportPdfA", "Pages as PDF/A"),
    ("FixSpelling", "Fix Spelling"),
    ("IndentBlock", "Indent Block"),
    ("InsertLink", "Insert Link"),
    ("MoveBlockDown", "Move Block Down"),
    ("MoveBlockUp", "Move Block Up"),
    ("NextBlock", "Next Block"),
    ("OutdentBlock", "Outdent Block"),
    ("PaletteDown", "Next Command"),
    ("PaletteUp", "Previous Command"),
    ("PasteOutline", "Paste"),
    ("PreviousBlock", "Previous Block"),
    ("ReplaceAll", "Replace All"),
    ("ReplaceNext", "Replace Next"),
    ("SearchDown", "Next Result"),
    ("SearchUp", "Previous Result"),
    ("SelectAllBlocks", "Select All"),
    ("SelectDown", "Extend Selection Down"),
    ("SelectUp", "Extend Selection Up"),
    ("StopEditing", "Stop Editing"),
    ("ToggleBold", "Bold"),
    ("ToggleHighlight", "Highlight"),
    ("ToggleItalic", "Italic"),
    ("ToggleMatchCase", "Match Case"),
    ("ToggleRegex", "Regular Expression"),
    ("ToggleStrikethrough", "Strikethrough"),
    ("ToggleUnderline", "Underline"),
    ("ToggleWholeWord", "Whole Word"),
    ("VimAppend", "Edit at End"),
    ("VimDown", "Next Block"),
    ("VimFirst", "First Block"),
    ("VimInsert", "Edit at Start"),
    ("VimLast", "Last Block"),
    ("VimOpenAbove", "New Block Above"),
    ("VimOpenBelow", "New Block Below"),
    ("VimPasteBelow", "Paste Below"),
    ("VimUp", "Previous Block"),
];

/* === Structs === */

/// One row of the sheet: a command's title, the menu it is in when it is in one, and every chord that
/// runs it.
#[derive(Debug, PartialEq, Eq)]
struct Row {
    title: String,
    path: String,
    chords: Vec<Vec<Keystroke>>,
}

/* === Public Functions === */

/// Opens the sheet.
pub fn open(window: &mut Window, cx: &mut App) {
    crate::dialog::open_sized(window, cx, "Keyboard Shortcuts", 620., move |_, cx| {
        let palette = Palette::get(cx);
        let shortcuts = cx.try_global::<Shortcuts>().map(|shortcuts| shortcuts.0.clone()).unwrap_or_default();
        let titles = titles();
        v_stack()
            .id("shortcuts")
            .h(px(440.))
            .overflow_y_scroll()
            .gap_3()
            .pr_2()
            .children(SECTIONS.iter().filter_map(|(context, heading)| {
                let rows = rows(&shortcuts, context, &titles);
                (!rows.is_empty()).then(|| {
                    v_stack().gap_1().child(label(heading, &palette)).children(rows.into_iter().map(|row| {
                        h_stack()
                            .min_h(ui(26.))
                            .gap_2()
                            .px_2()
                            .rounded(px(2.))
                            .hover(|item| item.bg(palette.plate))
                            .text_size(ui(13.5))
                            .child(div().min_w_0().truncate().child(row.title))
                            .child(div().flex_1().min_w_0().truncate().text_size(ui(12.)).text_color(palette.faint).child(row.path))
                            .child(h_stack().flex_none().gap_3().children(row.chords.iter().map(|chord| keys(chord))))
                    }))
                })
            }))
            .into_any_element()
    });
}

/// The keystrokes of `chord` drawn as keys, one after the other.
pub fn keys(chord: &[Keystroke]) -> Div {
    h_stack().flex_none().gap_1().children(chord.iter().cloned().map(Kbd::new))
}

/* === Private Functions === */

/// Each command's title and menu path, by command name.
fn titles() -> HashMap<String, (String, String)> {
    let listed = Menus::standard(&Settings::default())
        .commands()
        .into_iter()
        .chain(Menus::block_commands())
        .map(|(title, path, action)| (command_name(action.as_ref()).to_owned(), (title, path)));
    TITLES.iter().map(|(command, title)| ((*command).to_owned(), ((*title).to_owned(), String::new()))).chain(listed).collect()
}

/// The rows of one context: each command once, with every chord that runs it, sorted by title.
fn rows(shortcuts: &[Shortcut], context: &str, titles: &HashMap<String, (String, String)>) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for shortcut in shortcuts.iter().filter(|shortcut| shortcut.context == context) {
        let (title, path) = titles.get(&shortcut.command).cloned().unwrap_or_else(|| (shortcut.command.clone(), String::new()));
        match rows.iter_mut().find(|row| row.title == title && row.path == path) {
            Some(row) => row.chords.push(shortcut.keys.clone()),
            None => rows.push(Row {
                title,
                path,
                chords: vec![shortcut.keys.clone()],
            }),
        }
    }
    rows.sort_by(|a, b| (&a.title, &a.path).cmp(&(&b.title, &b.path)));
    rows
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::{Row, rows, titles};
    use crate::keymap::Shortcut;
    use gpui_kit::{Keystroke, TestAppContext};

    #[gpui_kit::test]
    fn every_command_has_a_title(cx: &mut TestAppContext) {
        let titles = titles();
        cx.update(|cx| {
            // These Two Carry What a Menu Item Runs, So Nobody Binds Them.
            let menu_only = ["RunFileCommand", "RunPluginCommand"];
            let ours = cx.all_action_names().iter().filter_map(|name| name.strip_prefix("kastalia::"));
            let untitled: Vec<_> = ours.filter(|name| !menu_only.contains(name) && !titles.contains_key(*name)).collect();
            assert!(untitled.is_empty(), "{untitled:?}");
        });
        assert_eq!(titles["GoJournals"], ("Journals".to_owned(), "Go".to_owned()));
    }

    #[test]
    fn a_command_bound_twice_is_one_row() {
        let stroke = |keys: &'static str| vec![Keystroke::parse(keys).unwrap()];
        let shortcut = |keys: &'static str, command: &str| Shortcut {
            context: "Global".into(),
            keys: stroke(keys),
            command: command.into(),
        };
        let rows = rows(
            &[shortcut("ctrl-k", "FocusSearch"), shortcut("ctrl-p", "FocusSearch"), shortcut("alt-left", "GoBack")],
            "Global",
            &titles(),
        );
        let row = |title: &str, chords: Vec<Vec<Keystroke>>| Row {
            title: title.into(),
            path: "Go".into(),
            chords,
        };
        assert_eq!(rows, [row("Back", vec![stroke("alt-left")]), row("Search", vec![stroke("ctrl-k"), stroke("ctrl-p")])]);
    }
}

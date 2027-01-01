/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The slash-command palette. Typing `/` at the start of a block or after a space opens a list of
// commands under the block; the letters after the slash filter it, Up and Down move, Enter or Tab
// insert, and Escape closes it and keeps the slash as text. A command replaces the slash and its
// filter with its text, such as a ```` ```d2 ```` fence with the caret inside, so one undo of the
// typing takes it back. Commands live in a registry, so later contributions such as plugins can add
// their own; the graph's templates join it as Templates commands each time the palette reads it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::app::Outliner;
use crate::components::{h_stack, label, v_stack};
use crate::theme::{mono_family, ui};
use kastalia_domain::NodeId;
use kastalia_domain::markup::{self, BlockType, CalloutKind, LAYOUT_TRACKS, LayoutKind, fence};
use kastalia_domain::task::Status;
use kastalia_domain::template::Template;
use kastalia_runtime::journal;

/* === Constants === */

/// The longest filter the palette follows; past it the slash is ordinary text.
const QUERY_LIMIT: usize = 24;

/// The palette's width.
const WIDTH: f32 = 340.;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The slash-command palette.
#[derive(Default)]
pub struct SlashPalette {
    pub(crate) open: Option<Slash>,

    /// The slash Escape closed it at.
    pub(crate) dismissed: Option<usize>,
    commands: Commands,

    /// The commands with the graph's templates, read as the palette opened.
    offered: Commands,
}

/// One command in the palette.
#[derive(Clone, Debug)]
pub struct Command {
    /// The kebab-case name typed after the slash, such as `d2-diagram`, matched first.
    pub id: SharedString,

    /// The label shown in the palette, in Title Case; a template's is its name as written.
    pub name: SharedString,
    pub group: Group,

    /// Other words that find the command, such as `bold` for Strong.
    pub aliases: &'static [&'static str],

    /// A reminder of what the command writes, shown beside its name.
    pub hint: SharedString,
    pub action: Action,
}

/// The palette's commands, in the order they are listed.
#[derive(Clone, Debug)]
pub struct Commands {
    commands: Vec<Command>,
}

/// An open palette: where its slash is and the command picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slash {
    /// The byte offset of the slash in the edited text.
    pub start: usize,
    pub query: String,
    pub selected: usize,
}

/* === Enums === */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Diagrams,
    Tasks,
    Insert,
    Layout,
    Callouts,
    Format,
    Templates,
    Snippets,
    Plugins,
}

/// The files accepted by an attachment command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Any,
    Audio,
    Video,
}

/// What a command does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Writes `before` and `after` with the caret between them.
    Wrap { before: &'static str, after: &'static str },

    /// Opens the block with this block markup, such as `== ` for a heading, in place of any it had.
    Prefix(&'static str),

    /// Links the journal page of today, or of the day after (1) or before (-1).
    Journal(i8),

    /// Opens the file picker to attach files to the block.
    Attach(FileKind),

    /// Inserts the playback time or an empty call.
    Timestamp,

    /// Writes an empty drawing and opens it for drawing.
    Drawing,

    /// Makes the block a Typst layout with empty columns or cells under it, in as many columns as
    /// the number typed after the command, like `/columns 3`, or `tracks` when none is.
    Layout { kind: LayoutKind, tracks: usize },

    /// Makes the block a task with this status, or a plain block again.
    Task(Option<Status>),

    /// Opens the dialog that adds a source to the graph's bibliography.
    AddSource,

    /// Opens Text to Speech, which adds a spoken clip under the block.
    Speak,

    /// Opens Translate, which inserts a translation at the caret.
    Translate,

    /// Asks for a name and makes the block a template.
    MakeTemplate,

    /// Inserts the template held by this node.
    Template(NodeId),

    /// Runs the enabled plugin command whose slash name is the command's id.
    Plugin,

    /// Makes the block a callout panel of this kind around its text, or turns a callout into one.
    Callout(CalloutKind),

    /// Opens Speech to Text for the block's attached audio.
    Listen,

    /// Opens Dictate to insert what is said into the microphone.
    Dictate,

    /// Inserts the snippet shown when the palette opened.
    Snippet(kastalia_typst::Snippet),

    /// Opens the graph's snippets file in the Typst editor, writing a starter one first.
    EditSnippets,

    /// Adds the Typst library of this plugin to the graph's folder and imports it in `lib.typ`.
    SetUpLibrary(String),

    /// Adds a spoken clip to every block of the page that says what to speak and has none.
    FillAudio,
}

/* === Traits === */

/* === Implementations === */

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Self::Diagrams => "Diagrams",
            Self::Tasks => "Tasks",
            Self::Insert => "Insert",
            Self::Format => "Format",
            Self::Layout => "Layout",
            Self::Callouts => "Callouts",
            Self::Templates => "Templates",
            Self::Snippets => "Snippets",
            Self::Plugins => "Plugins",
        }
    }
}

impl Commands {
    /// Adds a command at the end of its group.
    pub fn add(&mut self, command: Command) {
        let at = self.commands.iter().rposition(|existing| existing.group == command.group).map_or(self.commands.len(), |index| index + 1);
        self.commands.insert(at, command);
    }

    /// The commands `query` finds, best first: ids that start with it, then ids or labels with a
    /// word that does, then aliases that do, then ids that hold its letters in order.
    /// A number after the name, like `/columns 3`, keeps only the commands that take one.
    pub fn matching(&self, query: &str) -> Vec<&Command> {
        let query = query.to_lowercase();
        let (query, number) = argument(&query);
        let mut found: Vec<(u8, usize, &Command)> = self
            .commands
            .iter()
            .enumerate()
            .filter(|(_, command)| number.is_none() || matches!(command.action, Action::Layout { .. }))
            .filter_map(|(index, command)| score(command, query).map(|score| (score, index, command)))
            .collect();
        found.sort_by_key(|(score, index, _)| (*score, *index));
        found.into_iter().map(|(_, _, command)| command).collect()
    }
}

impl Commands {
    /// These commands with one Templates command per template, so `/template` lists them all and a
    /// template's name finds it.
    pub fn with_templates(&self, templates: &[Template]) -> Self {
        let mut commands = self.clone();
        for template in templates {
            commands.add(Command {
                id: format!("template-{}", kebab(&template.name)).into(),
                name: template.name.clone().into(),
                group: Group::Templates,
                aliases: &["template"],
                hint: if template.page { "Page Template" } else { "Template" }.into(),
                action: Action::Template(template.node),
            });
        }
        commands
    }

    /// These commands with one Snippets command per snippet of the Typst folders, found by its first
    /// prefix and its name, and Edit Snippets showing why a snippets file did not read, if one did not.
    pub fn with_snippets(mut self, snippets: &kastalia_typst::Snippets) -> Self {
        for snippet in &snippets.list {
            let hint = snippet.description.clone().unwrap_or_else(|| snippet.body.lines().next().unwrap_or_default().to_owned());
            self.add(Command {
                id: snippet.prefixes[0].to_lowercase().into(),
                name: snippet.name.clone().into(),
                group: Group::Snippets,
                aliases: &["snippet"],
                hint: hint.into(),
                action: Action::Snippet(snippet.clone()),
            });
        }
        if let Some(problem) = snippets.problems.first()
            && let Some(edit) = self.commands.iter_mut().find(|command| command.action == Action::EditSnippets)
        {
            edit.hint = problem.clone().into();
        }
        self
    }

    /// These commands with a Set Up command for a plugin's Typst library, which shows why the graph's
    /// copy did not read, if it did not, and one command per function of that copy.
    pub(crate) fn with_library(mut self, library: &crate::plugins::PluginLibrary, functions: &kastalia_typst::Snippets) -> Self {
        self.add(Command {
            id: format!("set-up-{}", kebab(&library.title)).into(),
            name: format!("Set Up {}", library.title).into(),
            group: Group::Plugins,
            aliases: &[],
            hint: functions.problems.first().cloned().unwrap_or_else(|| format!("typst/{}", library.file)).into(),
            action: Action::SetUpLibrary(library.package.clone()),
        });
        for function in &functions.list {
            self.add(Command {
                id: function.prefixes[0].to_lowercase().into(),
                name: function.name.clone().into(),
                group: Group::Plugins,
                aliases: &[],
                hint: function.description.clone().unwrap_or_default().into(),
                action: Action::Snippet(function.clone()),
            });
        }
        self
    }

    /// These commands with the enabled plugins' slash commands after them. A built-in or template
    /// command keeps its name, and its aliases, when a plugin asks for the same one.
    pub fn with_plugins(mut self, plugins: &[crate::plugins::PluginCommand]) -> Self {
        for plugin in plugins {
            let Some(slash) = &plugin.slash else { continue };
            if self.commands.iter().any(|command| command.id == slash.as_str() || command.aliases.contains(&slash.as_str())) {
                continue;
            }
            self.add(Command {
                id: slash.clone().into(),
                name: plugin.title.clone().into(),
                group: Group::Plugins,
                aliases: &[],
                hint: plugin.plugin.clone().into(),
                action: Action::Plugin,
            });
        }
        self
    }
}

impl Default for Commands {
    fn default() -> Self {
        let wrap = |before, after| Action::Wrap { before, after };
        let command = |id: &'static str, name: &'static str, group, aliases, hint: &'static str, action| Command {
            id: id.into(),
            name: name.into(),
            group,
            aliases,
            hint: hint.into(),
            action,
        };
        Self {
            commands: vec![
                command(
                    "d2-diagram",
                    "D2 Diagram",
                    Group::Diagrams,
                    &["d2", "diagram", "graph", "flow", "chart"],
                    "```d2 … ```",
                    wrap("```d2\n", "\n```"),
                ),
                command(
                    "drawing",
                    "Drawing",
                    Group::Diagrams,
                    &["sketch", "canvas", "handwriting", "ink", "pen", "annotate"],
                    "Draw by Hand",
                    Action::Drawing,
                ),
                command(
                    "query",
                    "Query",
                    Group::Diagrams,
                    &["search", "filter", "table", "dataview", "list", "find"],
                    "```query … ```",
                    wrap("```query\ntable title, status\nwhere ", "\n```"),
                ),
                command("todo", "To-Do", Group::Tasks, &["task", "later", "checkbox"], "Make a Task", Action::Task(Some(Status::Todo))),
                command(
                    "doing",
                    "Doing",
                    Group::Tasks,
                    &["task", "start", "clock", "timer"],
                    "Start the Clock",
                    Action::Task(Some(Status::Doing)),
                ),
                command("done", "Done", Group::Tasks, &["task", "finish", "complete"], "Stop the Clock", Action::Task(Some(Status::Done))),
                command(
                    "canceled",
                    "Canceled",
                    Group::Tasks,
                    &["task", "cancel", "drop"],
                    "Set Aside",
                    Action::Task(Some(Status::Canceled)),
                ),
                command(
                    "code-block",
                    "Code Block",
                    Group::Insert,
                    &["code", "snippet", "fence", "raw block"],
                    "``` … ```",
                    wrap("```\n", "\n```"),
                ),
                command("math", "Math", Group::Insert, &["formula", "equation", "latex", "typst"], "$ … $", wrap("$", "$")),
                command("page-ref", "Page Reference", Group::Insert, &["link", "page", "ref"], "[[ ]]", wrap("[[", "]]")),
                command(
                    "block-ref",
                    "Block Reference",
                    Group::Insert,
                    &["block", "ref", "quote", "transclude"],
                    "@label",
                    wrap("((", "))"),
                ),
                command(
                    "block-embed",
                    "Block Embed",
                    Group::Insert,
                    &["embed", "block", "transclude"],
                    "#embed(<label>)",
                    wrap("{{embed ((", "))}}"),
                ),
                command(
                    "page-embed",
                    "Page Embed",
                    Group::Insert,
                    &["embed", "page", "transclude"],
                    "#embed(\"Page\")",
                    wrap("{{embed [[", "]]}}"),
                ),
                command("tag", "Tag", Group::Insert, &["hashtag"], "#", wrap("#", "")),
                command(
                    "symbol",
                    "Symbol",
                    Group::Insert,
                    &["sym", "emoji", "glyph", "character", "unicode", "arrow", "greek", "special"],
                    "#sym. … ",
                    wrap("#sym.", ""),
                ),
                command("today", "Today", Group::Insert, &["date", "now", "journal"], "[[Today]]", Action::Journal(0)),
                command("tomorrow", "Tomorrow", Group::Insert, &["date"], "[[Tomorrow]]", Action::Journal(1)),
                command("yesterday", "Yesterday", Group::Insert, &["date"], "[[Yesterday]]", Action::Journal(-1)),
                command(
                    "file",
                    "File",
                    Group::Insert,
                    &["attach", "attachment", "upload", "image"],
                    "Attach a File",
                    Action::Attach(FileKind::Any),
                ),
                command(
                    "add-bibliography-source",
                    "Add Bibliography Source",
                    Group::Insert,
                    &["citation", "cite", "reference", "source", "bibtex"],
                    "typst/bibliography.yml",
                    Action::AddSource,
                ),
                command(
                    "text-to-speech",
                    "Text to Speech",
                    Group::Insert,
                    &["tts", "speak", "audio", "pronunciation", "voice"],
                    "Add Spoken Audio",
                    Action::Speak,
                ),
                command(
                    "fill-missing-audio",
                    "Fill Missing Audio",
                    Group::Insert,
                    &["tts", "pronunciation", "speak"],
                    "Speak This Page's Blocks",
                    Action::FillAudio,
                ),
                command(
                    "speech-to-text",
                    "Speech to Text",
                    Group::Insert,
                    &["stt", "transcribe", "transcript"],
                    "Transcribe Attached Audio",
                    Action::Listen,
                ),
                command("dictate", "Dictate", Group::Insert, &["microphone", "voice typing", "speak"], "Type by Speaking", Action::Dictate),
                command("translate", "Translate", Group::Insert, &["translation", "language"], "Insert a Translation", Action::Translate),
                command("audio", "Audio", Group::Insert, &["recording", "sound"], "Add a Recording", Action::Attach(FileKind::Audio)),
                command("video", "Video", Group::Insert, &["movie", "film"], "Add a Video", Action::Attach(FileKind::Video)),
                command("timestamp", "Insert Timestamp", Group::Insert, &["time", "timecode"], "#time( … )", Action::Timestamp),
                command(
                    "columns",
                    "Columns",
                    Group::Layout,
                    &["layout", "side by side", "split"],
                    "#columns(n) · /columns 3",
                    Action::Layout { kind: LayoutKind::Columns, tracks: 2 },
                ),
                command(
                    "grid",
                    "Grid",
                    Group::Layout,
                    &["layout", "table", "cells", "tiles", "cards"],
                    "#grid(columns: n) · /grid 4",
                    Action::Layout { kind: LayoutKind::Grid, tracks: 3 },
                ),
                command(
                    "note",
                    "Note",
                    Group::Callouts,
                    &["callout", "panel", "aside", "remark"],
                    "#note[ … ]",
                    Action::Callout(CalloutKind::Note),
                ),
                command(
                    "info",
                    "Info",
                    Group::Callouts,
                    &["callout", "panel", "information", "about"],
                    "#info[ … ]",
                    Action::Callout(CalloutKind::Info),
                ),
                command(
                    "tip",
                    "Tip",
                    Group::Callouts,
                    &["callout", "panel", "hint", "idea", "trick"],
                    "#tip[ … ]",
                    Action::Callout(CalloutKind::Tip),
                ),
                command(
                    "success",
                    "Success",
                    Group::Callouts,
                    &["callout", "panel", "check", "ok", "passed"],
                    "#success[ … ]",
                    Action::Callout(CalloutKind::Success),
                ),
                command(
                    "warning",
                    "Warning",
                    Group::Callouts,
                    &["callout", "panel", "caution", "attention", "alert"],
                    "#warning[ … ]",
                    Action::Callout(CalloutKind::Warning),
                ),
                command(
                    "danger",
                    "Danger",
                    Group::Callouts,
                    &["callout", "panel", "error", "failure", "important", "critical"],
                    "#danger[ … ]",
                    Action::Callout(CalloutKind::Danger),
                ),
                command(
                    "example",
                    "Example",
                    Group::Callouts,
                    &["callout", "panel", "sample", "demo"],
                    "#example[ … ]",
                    Action::Callout(CalloutKind::Example),
                ),
                command(
                    "question",
                    "Question",
                    Group::Callouts,
                    &["callout", "panel", "faq", "help", "ask"],
                    "#question[ … ]",
                    Action::Callout(CalloutKind::Question),
                ),
                command("strong", "Strong", Group::Format, &["bold"], "* … *", wrap("*", "*")),
                command("emphasis", "Emphasis", Group::Format, &["italic"], "_ … _", wrap("_", "_")),
                command("raw", "Raw", Group::Format, &["inline code", "monospace", "verbatim"], "` … `", wrap("`", "`")),
                command("heading-1", "Heading 1", Group::Format, &["title", "h1", "header"], "= …", Action::Prefix("= ")),
                command("heading-2", "Heading 2", Group::Format, &["subtitle", "h2", "header"], "== …", Action::Prefix("== ")),
                command("heading-3", "Heading 3", Group::Format, &["h3", "header"], "=== …", Action::Prefix("=== ")),
                command("numbered-list", "Numbered List", Group::Format, &["ordered", "enumerate", "1."], "+ …", Action::Prefix("+ ")),
                command(
                    "strikethrough",
                    "Strikethrough",
                    Group::Format,
                    &["strike", "cross out", "delete"],
                    "#strike[ … ]",
                    wrap("#strike[", "]"),
                ),
                command("highlight", "Highlight", Group::Format, &["mark", "marker"], "#highlight[ … ]", wrap("#highlight[", "]")),
                command("underline", "Underline", Group::Format, &["underscore"], "#underline[ … ]", wrap("#underline[", "]")),
                command("link", "Link", Group::Format, &["url", "web", "hyperlink"], "#link(\"…\")[ ]", wrap("#link(\"", "\")[]")),
                command("quote", "Quote", Group::Format, &["citation", "said"], "#quote[ … ]", wrap("#quote[", "]")),
                command("subscript", "Subscript", Group::Format, &["sub", "lower"], "#sub[ … ]", wrap("#sub[", "]")),
                command(
                    "superscript",
                    "Superscript",
                    Group::Format,
                    &["super", "sup", "power", "raise"],
                    "#super[ … ]",
                    wrap("#super[", "]"),
                ),
                command(
                    "colored-text",
                    "Colored Text",
                    Group::Format,
                    &["color", "colour", "red", "fill"],
                    "#text(fill: red)[ … ]",
                    wrap("#text(fill: red)[", "]"),
                ),
                command(
                    "typst-function",
                    "Typst Function",
                    Group::Format,
                    &["typst", "function", "box", "call"],
                    "#name( … )[ … ]",
                    wrap("#box(stroke: 0.5pt, inset: 2pt)[", "]"),
                ),
                command(
                    "make-template",
                    "Make Template",
                    Group::Templates,
                    &["template", "save as template", "reuse"],
                    "Name This Block",
                    Action::MakeTemplate,
                ),
                command(
                    "edit-snippets",
                    "Edit Snippets",
                    Group::Snippets,
                    &["snippet", "snippets", "vscode", "zed"],
                    "typst/snippets.json",
                    Action::EditSnippets,
                ),
            ],
        }
    }
}

impl Outliner {
    /// Opens, filters or closes the palette after the editor's text or caret moved.
    pub(crate) fn follow_slash(&mut self, value: &str, cursor: usize, in_fence: bool) {
        let found = (!in_fence).then(|| detect(value, cursor)).flatten();
        let typing = found.is_some();
        // The Graph's Templates Are Read Once as the Palette Opens, Not on Every Keystroke.
        if typing && self.slash.open.is_none() {
            let templates = self.workspace.read(|graph| graph.templates());
            let project = &self.typst.project;
            let commands = self.slash.commands.with_templates(&templates).with_snippets(project.snippets());
            // A Library's Functions Work Once the Graph Has Its File.
            let commands = self
                .plugins
                .libraries
                .iter()
                .fold(commands, |commands, library| commands.with_library(library, &project.functions(&library.file)));
            self.slash.offered = commands.with_plugins(&self.plugins.commands);
        }
        self.slash.open = match found {
            Some((start, _)) if self.slash.dismissed == Some(start) => None,
            Some((start, query)) if !self.slash.offered.matching(&query).is_empty() => {
                let selected = match &self.slash.open {
                    Some(open) if open.start == start && open.query == query => open.selected,
                    _ => 0,
                };
                Some(Slash { start, query, selected })
            }
            _ => None,
        };
        if !typing {
            self.slash.dismissed = None;
        }
    }

    /// Moves the palette's pick by `delta`, wrapping around; false when no palette is open.
    pub(crate) fn move_slash(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(slash) = &mut self.slash.open else { return false };
        let count = self.slash.offered.matching(&slash.query).len() as isize;
        if count > 0 {
            slash.selected = (slash.selected as isize + delta).rem_euclid(count) as usize;
        }
        cx.notify();
        true
    }

    /// Closes the palette and keeps the slash as text; false when no palette is open.
    pub(crate) fn dismiss_slash(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(slash) = self.slash.open.take() else { return false };
        self.slash.dismissed = Some(slash.start);
        cx.notify();
        true
    }

    /// Runs the picked command, or the one at `index`; false when no palette is open.
    pub(crate) fn run_slash(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(slash) = self.slash.open.take() else { return false };
        let Some(command) =
            self.slash.offered.matching(&slash.query).get(index.unwrap_or(slash.selected)).map(|command| (*command).clone())
        else {
            return true;
        };
        let end = slash.start + 1 + slash.query.len();
        let (text, caret) = match command.action {
            Action::Wrap { before, after } => (format!("{before}{after}"), before.len()),
            Action::Timestamp => {
                if self.insert_timestamp(slash.start..end, window, cx) {
                    return true;
                }
                ("#time()".to_owned(), "#time(".len())
            }
            Action::Journal(days) => {
                let today = journal::today();
                let date = match days {
                    1 => today.next_day(),
                    -1 => today.previous_day(),
                    _ => Some(today),
                }
                .unwrap_or(today);
                let link = format!("[[{}]]", journal::title(date));
                let length = link.len();
                (link, length)
            }
            Action::Attach(_)
            | Action::Task(_)
            | Action::AddSource
            | Action::Speak
            | Action::Translate
            | Action::Listen
            | Action::Dictate
            | Action::MakeTemplate
            | Action::Template(_)
            | Action::Plugin
            | Action::Callout(_)
            | Action::Snippet(_)
            | Action::EditSnippets
            | Action::SetUpLibrary(_)
            | Action::FillAudio
            | Action::Prefix(_)
            | Action::Layout { .. } => (String::new(), 0),
            Action::Drawing => {
                let fence = kastalia_ink::Drawing::new().fence();
                let length = fence.len();
                (fence, length)
            }
        };
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(slash.start..end, cx);
            editor.replace(text, window, cx);
            editor.set_selected_range(slash.start + caret..slash.start + caret, cx);
        });
        self.editor_changed(cx);
        if let Action::Prefix(prefix) = command.action {
            self.set_prefix(prefix, window, cx);
        }
        if let Action::Attach(kind) = command.action {
            self.pick_files(kind, window, cx);
        }
        if let Action::Task(status) = command.action
            && let Some(block) = self.editing
        {
            self.set_task_status(block, status, window, cx);
        }
        if command.action == Action::AddSource {
            self.commit_text(window, cx);
            self.open_add_source(window, cx);
        }
        if command.action == Action::Speak {
            self.open_text_to_speech(window, cx);
        }
        if command.action == Action::Translate {
            self.open_translate(window, cx);
        }
        if command.action == Action::Listen {
            self.open_speech_to_text(window, cx);
        }
        if command.action == Action::Dictate {
            self.open_dictate(window, cx);
        }
        if command.action == Action::MakeTemplate
            && let Some(block) = self.editing
        {
            self.commit_text(window, cx);
            self.name_template(block, window, cx);
        }
        if let Action::Layout { kind, tracks } = command.action
            && let Some(block) = self.editing
        {
            let tracks = argument(&slash.query).1.flatten().unwrap_or(tracks).clamp(1, LAYOUT_TRACKS);
            // A Grid Starts With Two Rows, So It Reads as a Grid and Not as Columns.
            let (call, cells) = match kind {
                LayoutKind::Columns => (format!("#columns({tracks})"), tracks),
                LayoutKind::Grid => (format!("#grid(columns: {tracks}, gutter: 1em)"), tracks * 2),
            };
            let text = self.editor.read(cx).value().trim().to_owned();
            self.make_layout(block, &call, cells, text, window, cx);
        }
        if let Action::Callout(kind) = command.action {
            self.make_callout(kind, slash.start, window, cx);
        }
        if let Action::Snippet(snippet) = &command.action {
            self.insert_snippet(snippet, slash.start, window, cx);
        }
        if command.action == Action::EditSnippets {
            self.commit_text(window, cx);
            self.open_snippets(cx);
        }
        if command.action == Action::FillAudio {
            self.fill_missing_audio(window, cx);
        }
        if let Action::SetUpLibrary(package) = &command.action
            && let Some(library) = self.plugins.libraries.iter().find(|library| library.package == *package).cloned()
        {
            self.commit_text(window, cx);
            self.set_up_library(library, cx);
        }
        if let Action::Template(template) = command.action
            && let Some(block) = self.editing
        {
            self.insert_template(template, block, window, cx);
        }
        if command.action == Action::Plugin
            && let Some(plugin) = self.plugins.commands.iter().find(|plugin| plugin.slash.as_deref() == Some(&*command.id)).cloned()
        {
            self.run_plugin_command(plugin, crate::plugins::Surface::Slash, None, window, cx);
        }
        // A Block That Is Now a Code or Diagram Fence Moves Into the Code Box, With the Caret Inside.
        if let Action::Wrap { before, .. } = command.action
            && before.starts_with("```")
            && let Some(block) = self.editing
            && fence(&self.editor.read(cx).value()).is_some()
        {
            self.commit_text(window, cx);
            self.edit(block, crate::app::Caret::At(slash.start + caret), window, cx);
        }
        // A Block That Is Now a Drawing Opens for Drawing; Text Around the Slash Keeps It a Text Block.
        if command.action == Action::Drawing
            && let Some(block) = self.editing
            && matches!(BlockType::of(&self.editor.read(cx).value()), BlockType::Drawing(_))
        {
            self.commit_text(window, cx);
            self.start_sketch(block, window, cx);
        }
        cx.notify();
        true
    }

    /// Makes the edited text a callout of `kind` around what it holds, with the caret where the slash
    /// was; a callout already turns into the kind, keeping its title and body.
    fn make_callout(&mut self, kind: CalloutKind, caret: usize, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.editor.read(cx).value().to_string();
        let (text, caret) = callout_text(&value, kind, caret);
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(0..value.len(), cx);
            editor.replace(text, window, cx);
            editor.set_selected_range(caret..caret, cx);
        });
        self.editor_changed(cx);
    }

    /// Writes `snippet` where the slash was, its placeholders filled in, and selects its first stop.
    fn insert_snippet(&mut self, snippet: &kastalia_typst::Snippet, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let expanded = kastalia_typst::expand(&snippet.body, &snippet_variable);
        let selection = at + expanded.selection.start..at + expanded.selection.end;
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(at..at, cx);
            editor.replace(expanded.text, window, cx);
            editor.set_selected_range(selection, cx);
        });
        self.editor_changed(cx);
    }

    /// The open palette, placed under the edited block.
    pub(crate) fn render_slash(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let slash = self.slash.open.as_ref()?;
        let palette = self.palette;
        let found = self.slash.offered.matching(&slash.query);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut group = None;
        for (index, command) in found.iter().enumerate() {
            // Groups Head Their Commands While the List Is Unfiltered; a Filtered List Is Ranked.
            if slash.query.is_empty() && group != Some(command.group) {
                group = Some(command.group);
                rows.push(div().px_2().pt_2().pb_0p5().child(label(command.group.title(), &palette)).into_any_element());
            }
            let selected = index == slash.selected;
            rows.push(
                h_stack()
                    .id(("slash", index))
                    .justify_between()
                    .gap_3()
                    .px_2()
                    .py_1()
                    .rounded(px(3.))
                    .cursor_pointer()
                    .when(selected, |row| row.bg(palette.plate))
                    .hover(move |row| row.bg(palette.plate))
                    .child(
                        h_stack()
                            .gap_2()
                            .items_baseline()
                            .child(div().text_size(ui(14.)).text_color(palette.ink).child(command.name.clone()))
                            .child(
                                div()
                                    .font_family(mono_family())
                                    .text_size(ui(11.))
                                    .text_color(palette.muted)
                                    .child(format!("/{}", command.id)),
                            ),
                    )
                    .child(div().font_family(mono_family()).text_size(ui(11.)).text_color(palette.faint).child(command.hint.clone()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.run_slash(Some(index), window, cx);
                        }),
                    )
                    .into_any_element(),
            );
        }
        Some(
            v_stack()
                .id("slash-palette")
                .w(ui(WIDTH))
                .max_h(px(360.))
                .overflow_y_scroll()
                .p_1()
                .rounded_md()
                .bg(palette.ground)
                .border_1()
                .border_color(palette.rule)
                .shadow_lg()
                .children(rows)
                .child(
                    div()
                        .px_2()
                        .pt_1p5()
                        .pb_0p5()
                        .mt_1()
                        .border_t_1()
                        .border_color(palette.rule)
                        .text_size(ui(11.))
                        .text_color(palette.faint)
                        .child("↑↓ Move · Enter Insert · Esc Close"),
                ),
        )
    }
}

/* === Public Functions === */

/// The slash the caret at `cursor` is filtering after, and the filter: a `/` at the start of the
/// text or after whitespace, followed by at most `QUERY_LIMIT` characters and no whitespace but
/// one space before a number, as in `/columns 3`.
pub fn detect(text: &str, cursor: usize) -> Option<(usize, String)> {
    let before = text.get(..cursor)?;
    let start = before.rfind('/')?;
    let query = &before[start + 1..];
    let opens = before[..start].chars().next_back().is_none_or(char::is_whitespace);
    let (name, number) = query.split_once(' ').unwrap_or((query, ""));
    let plain = !name.contains(char::is_whitespace) && number.chars().all(|digit| digit.is_ascii_digit());
    (opens && query.chars().count() <= QUERY_LIMIT && plain).then(|| (start, query.to_owned()))
}

/// `value` made a callout of `kind`, and where the caret that was at `caret` goes: a callout
/// already changes kind in place, keeping its title and body, and other text becomes its body.
pub fn callout_text(value: &str, kind: CalloutKind, caret: usize) -> (String, usize) {
    let function = kind.function();
    if let Some(callout) = markup::callout(value) {
        let start = value.len() - value.trim_start().len();
        let old = callout.kind.function();
        let text = format!("{}#{function}{}", &value[..start], &value[start + 1 + old.len()..]);
        let shifted = if caret > start { (caret + function.len()).saturating_sub(old.len()) } else { caret };
        let caret = shifted.min(text.len());
        return (text, caret);
    }
    let opening = format!("#{function}[");
    (format!("{opening}{value}]"), opening.len() + caret.min(value.len()))
}

/// What a snippet's date and time variables hold now.
fn snippet_variable(name: &str) -> Option<String> {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    let pad = |number: u8| format!("{number:02}");
    Some(match name {
        "CURRENT_YEAR" => now.year().to_string(),
        "CURRENT_YEAR_SHORT" => format!("{:02}", now.year().rem_euclid(100)),
        "CURRENT_MONTH" => pad(u8::from(now.month())),
        "CURRENT_MONTH_NAME" => now.month().to_string(),
        "CURRENT_MONTH_NAME_SHORT" => now.month().to_string().chars().take(3).collect(),
        "CURRENT_DATE" => pad(now.day()),
        "CURRENT_DAY_NAME" => now.weekday().to_string(),
        "CURRENT_DAY_NAME_SHORT" => now.weekday().to_string().chars().take(3).collect(),
        "CURRENT_HOUR" => pad(now.hour()),
        "CURRENT_MINUTE" => pad(now.minute()),
        "CURRENT_SECOND" => pad(now.second()),
        "CURRENT_SECONDS_UNIX" => now.unix_timestamp().to_string(),
        _ => return None,
    })
}

/// A filter's name and the number typed after it: `None` without a space, `Some(None)` while only
/// the space is typed.
fn argument(query: &str) -> (&str, Option<Option<usize>>) {
    match query.split_once(' ') {
        Some((name, number)) => (name, Some(number.parse().ok())),
        None => (query, None),
    }
}

/* === Private Functions === */

/// A template name as a command id: lowercase letters and digits, words joined by hyphens.
fn kebab(name: &str) -> String {
    let words: Vec<String> =
        name.split(|letter: char| !letter.is_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_lowercase).collect();
    words.join("-")
}

/// How well `query`, in lowercase, finds `command`, lower being better; `None` when it does not.
fn score(command: &Command, query: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(0);
    }
    let name = command.name.to_lowercase();
    if command.id.starts_with(query) {
        Some(0)
    } else if command.id.split('-').chain(name.split_whitespace()).any(|word| word.starts_with(query)) {
        Some(1)
    } else if command.aliases.iter().any(|alias| alias.starts_with(query)) {
        Some(2)
    } else {
        let mut letters = command.id.chars();
        query.chars().all(|wanted| letters.any(|letter| letter == wanted)).then_some(3)
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn names(query: &str) -> Vec<String> {
        Commands::default().matching(query).into_iter().map(|command| command.name.to_string()).collect()
    }

    #[::core::prelude::v1::test]
    fn ids_are_kebab_case_and_typed_in_full_find_their_command() {
        for command in Commands::default().matching("") {
            assert!(
                command.id.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '-'),
                "{}",
                command.id
            );
            assert_eq!(names(&command.id)[0], command.name.as_ref());
        }
        assert_eq!(names("code-")[0], "Code Block");
        assert_eq!(names("page-ref"), vec!["Page Reference"]);
    }

    #[::core::prelude::v1::test]
    fn layout_commands_come_first_for_their_words() {
        assert_eq!(names("col")[0], "Columns");
        assert_eq!(names("grid")[0], "Grid");
        assert!(names("layout").starts_with(&["Columns".to_owned(), "Grid".to_owned()]));
        assert_eq!(names("columns 3"), ["Columns"], "a number keeps the commands that take one");
        assert_eq!(names("col "), ["Columns"]);
        assert!(names("todo 3").is_empty());
        assert_eq!(detect("/columns 3", 10), Some((0, "columns 3".to_owned())));
        assert_eq!(detect("/columns x", 10), None);
        assert_eq!(detect("/to do", 6), None);
    }

    #[::core::prelude::v1::test]
    fn slashes_open_at_the_start_or_after_a_space() {
        assert_eq!(detect("/d2", 3), Some((0, "d2".into())));
        assert_eq!(detect("see /pa", 7), Some((4, "pa".into())));
        assert_eq!(detect("see /", 5), Some((4, String::new())));
        assert_eq!(detect("and/or", 6), None);
        assert_eq!(detect("/two words", 10), None);
        assert_eq!(detect("no slash", 8), None);
    }

    #[::core::prelude::v1::test]
    fn filters_rank_names_then_words_then_aliases_then_letters() {
        for (name, queries) in [
            ("Audio", ["audio", "recording", "sound"]),
            ("Video", ["video", "movie", "film"]),
            ("Insert Timestamp", ["timestamp", "time", "timecode"]),
        ] {
            for query in queries {
                assert_eq!(names(query)[0], name);
            }
        }
        assert_eq!(names("d2")[0], "D2 Diagram");
        assert_eq!(names("ref")[0], "Page Reference");
        assert_eq!(names("bold"), vec!["Strong"]);
        assert_eq!(names("dgm"), vec!["D2 Diagram"]);
        assert_eq!(names("t")[..3], ["To-Do", "Tag", "Today"]);
        assert_eq!(names("timer"), vec!["Doing"]);
        assert_eq!(names("").len(), Commands::default().matching("").len());
        assert!(names("zzz").is_empty());
    }

    #[::core::prelude::v1::test]
    fn callouts_wrap_the_text_or_change_their_kind() {
        assert_eq!(names("warn")[0], "Warning");
        assert_eq!(names("error")[0], "Danger");
        assert_eq!(names("callout").len(), 8);
        assert_eq!(callout_text("", CalloutKind::Note, 0), ("#note[]".to_owned(), 6));
        assert_eq!(callout_text("Mind the gap", CalloutKind::Warning, 5), ("#warning[Mind the gap]".to_owned(), 14));
        let (text, caret) = callout_text("#note(title: \"T\")[Body]", CalloutKind::Danger, 20);
        assert_eq!(text, "#danger(title: \"T\")[Body]");
        assert_eq!(caret, 22);
    }

    #[::core::prelude::v1::test]
    fn a_plugins_typst_functions_join_the_palette_by_name() {
        let library = crate::plugins::PluginLibrary {
            package: "com.example.cards".into(),
            title: "Word Cards".into(),
            file: "cards.typ".into(),
            source: String::new(),
        };
        let functions = kastalia_typst::Snippets {
            list: vec![kastalia_typst::Snippet {
                name: "Ru Noun".into(),
                prefixes: vec!["ru-noun".into()],
                body: "#ru-noun[${1:noun}][${2:translation}]".into(),
                description: Some("cards.typ".into()),
            }],
            problems: Vec::new(),
        };
        let commands = Commands::default().with_library(&library, &functions);
        assert_eq!(commands.matching("ru-noun")[0].action, Action::Snippet(functions.list[0].clone()));
        assert_eq!(commands.matching("set-up-word-cards")[0].hint.as_ref(), "typst/cards.typ");
        let broken = kastalia_typst::Snippets {
            list: Vec::new(),
            problems: vec!["cards.typ: line 2: expected expression".into()],
        };
        let commands = Commands::default().with_library(&library, &broken);
        let set_up = commands.matching("set-up-word")[0];
        assert_eq!(set_up.action, Action::SetUpLibrary("com.example.cards".into()));
        assert_eq!(set_up.hint.as_ref(), "cards.typ: line 2: expected expression");
    }

    #[::core::prelude::v1::test]
    fn snippets_join_the_palette_by_prefix_and_name() {
        let file = br#"{"Definition": {"prefix": ["def", "define"], "body": "*$1*: $0"}, "Sign": {"prefix": "sig", "body": "Kind regards", "description": "Closing"}}"#;
        let snippets = kastalia_typst::Snippets::read(None, Some(file));
        let commands = Commands::default().with_snippets(&snippets);
        assert_eq!(commands.matching("def")[0].action, Action::Snippet(snippets.list[0].clone()));
        assert_eq!(commands.matching("sig")[0].hint.as_ref(), "Closing");
        assert_eq!(commands.matching("definition")[0].name.as_ref(), "Definition");
        let broken = kastalia_typst::Snippets::read(None, Some(b"{"));
        let commands = Commands::default().with_snippets(&broken);
        assert!(commands.matching("edit-snippets")[0].hint.starts_with("Cannot read"));
    }

    #[::core::prelude::v1::test]
    fn added_commands_join_the_end_of_their_group() {
        let mut commands = Commands::default();
        commands.add(Command {
            id: "mermaid-diagram".into(),
            name: "Mermaid Diagram".into(),
            group: Group::Diagrams,
            aliases: &["mermaid"],
            hint: "```mermaid … ```".into(),
            action: Action::Wrap { before: "```mermaid\n", after: "\n```" },
        });
        let all: Vec<_> = commands.matching("").into_iter().map(|command| command.name.to_string()).collect();
        assert_eq!(all[..4], ["D2 Diagram", "Drawing", "Query", "Mermaid Diagram"]);
    }

    #[::core::prelude::v1::test]
    fn templates_join_the_palette_after_make_template_and_their_names_find_them() {
        let templates = [
            Template {
                node: NodeId(1),
                name: "Daily Review".into(),
                page: true,
            },
            Template {
                node: NodeId(2),
                name: "1:1 Meeting".into(),
                page: false,
            },
        ];
        let commands = Commands::default().with_templates(&templates);
        let listed: Vec<_> = commands.matching("template").into_iter().map(|command| command.id.to_string()).collect();
        assert_eq!(listed, ["template-daily-review", "template-1-1-meeting", "make-template"]);
        let all: Vec<_> = commands.matching("").into_iter().map(|command| command.name.to_string()).collect();
        assert_eq!(all[all.len() - 4..], ["Make Template", "Daily Review", "1:1 Meeting", "Edit Snippets"]);
        assert_eq!(commands.matching("meet")[0].action, Action::Template(NodeId(2)));
        assert_eq!(commands.matching("daily")[0].hint.as_ref(), "Page Template");
    }
}

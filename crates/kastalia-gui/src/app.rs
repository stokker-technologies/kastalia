/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The outliner window's state and commands. One shared text area edits the focused block wherever it
// is shown: a page, the journals stream or the right sidebar. Every graph change is an edit through
// the workspace; everything else here is view state.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

// Third Party Imports
use gpui_kit::component::input::{self, InputEvent, InputState, TextareaState};
use gpui_kit::component::menu::AppMenuBar;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::add_graph::AddMode;
use crate::code::new_line;
use crate::derived::Derived;
use crate::diagram::Diagrams;
use crate::export::Format;
use crate::math::Math;
use crate::menu::{
    About, AddServer, BackUpGraph, CheckForUpdates, ConnectToServer, DecreaseTextSize, ExportGraphMarkdown, ExportMarkdown, ExportPdf,
    ExportPdfA, ExportWebsite, FocusSearch, GoBack, GoForward, GoGraph, GoJournals, GoPages, GoProperties, GoTags, GoTasks, ImportLogseq,
    ImportMarkdown, IncreaseTextSize, ManageGraphs, Menus, NewGraph, NextTheme, OpenGraph, OpenSettings, PublishGraph, Quit, RenameGraph,
    ResetTextSize, RestoreBackup, ShowAgentEdits, ShowBackups, ShowOutline, ShowPagesPanel, ShowShortcuts, ThemeDark, ThemeLight,
    ThemeSystem, ToggleFullScreen, ToggleRightSidebar, ToggleWideMode,
};
use crate::settings::{self, Changes, Choice, Panel, Settings, SettingsFile};
use crate::slash::FileKind;
use crate::switching::Doing;
use crate::system::{self, Opening};
use crate::theme::{self, Named, Palette};
use kastalia_domain::file_block::{self, InlineFile};
use kastalia_domain::graph::FAVORITE;
use kastalia_domain::metadata;
use kastalia_domain::tag;
use kastalia_domain::{
    EditBlock, File, FileId, InsertBlock, Kind, MoveBlock, NestBlock, NodeId, Property, PropertyKind, SetCollapsed, SetProperty, SplitBlock,
};
use kastalia_registry::{Graph, Keychain, Registry, Secrets, Session};
use kastalia_runtime::{Result, Workspace};

/* === Constants === */

/// Views kept for going back.
const HISTORY: usize = 100;

/// A press answered later than this is logged as slow: three frames at 60 Hz, since the frame that
/// answers a press waits for the display's refresh twice, before rendering and before showing.
const SLOW_RESPONSE: Duration = Duration::from_millis(50);

/// How long typing must pause before the edited block's text is saved, so a crash, a power cut or a
/// killed process loses at most the last moments of typing rather than everything since the block
/// was entered.
const AUTOSAVE_IDLE: Duration = Duration::from_millis(1500);

/// The settings file's name in the config folder, and how often it is checked for edits made outside
/// the app.
const SETTINGS_FILE: &str = "settings.toml";
const SETTINGS_CHECK: Duration = Duration::from_secs(1);

/// Key context of the outliner window.
pub const OUTLINER: &str = "Outliner";

/// Bindings that override the text area's own while it edits a block. A binding naming the input
/// inside the block editor matches as deep as the input's own bindings and, registered later, wins.
pub const BLOCK_INPUT: &str = "BlockEditor > Input";

/// Where the shortcuts for the text of a drawing work: in the field a text box is typed in, and in the
/// window while a text box is selected. `>` binds looser than `||`, hence the parentheses.
pub const DRAWING_TEXT: &str = "(TextBox > Input) || drawing_text";

/// How many journal days the journals stream shows.
pub const JOURNAL_DAYS: usize = 30;

/* === Macros === */

gpui_kit::actions!(
    kastalia,
    [
        IndentBlock,
        OutdentBlock,
        MoveBlockUp,
        MoveBlockDown,
        PreviousBlock,
        NextBlock,
        BackspaceBlock,
        StopEditing,
        UndoEdit,
        RedoEdit,
        AttachToBlock,
        CycleTask
    ]
);

/* === Type Aliases === */

/// The settings file with the keys to write there, or none to only look at it, and a stop signal on quit.
type SettingsWriter = tokio::sync::mpsc::UnboundedSender<Option<(PathBuf, Changes)>>;

/* === Structs === */

pub struct Outliner {
    pub(crate) workspace: Workspace,
    pub(crate) graph_name: String,
    pub(crate) data_dir: PathBuf,
    // The registered graphs; saved to the config directory when there is one.
    pub(crate) registry: Registry,
    pub(crate) secrets: Arc<dyn Secrets>,
    /// The graphs being opened, closed or deleted.
    pub(crate) busy: crate::switching::Busy,
    /// The files on their way into blocks.
    pub(crate) adding: Vec<crate::adding::Adding>,
    /// The dialogs that add, copy and rename a graph.
    pub(crate) graph_form: crate::add_graph::GraphForm,
    /// The Graphs view and its Remove Graph dialog.
    pub(crate) graphs: crate::graphs::GraphsView,
    /// The Make Template dialog.
    pub(crate) template_form: crate::templates::TemplateForm,
    /// The Name and Caption dialog's fields, and the file block they describe, while it is open.
    pub(crate) file_details: Option<crate::files::FileDetails>,
    /// The file last pressed in the edited block's text, which the editor's right-click menu is for.
    pub(crate) pressed_file: Option<InlineFile>,
    // The server accounts, and the one Add Graph lists.
    pub(crate) server: crate::connect::ServerForm,

    // Signing in to a server, the dialogs about an account there, and the Recovery Phrase one shows.
    pub(crate) sign_in: crate::sign_in::SignInForm,
    pub(crate) account: crate::account::AccountForm,
    pub(crate) keep: Option<crate::phrase::Keep>,

    // The Server page of Settings: the server shown and its lists.
    pub(crate) server_settings: crate::server_settings::ServerSettings,
    pub(crate) security: crate::security::SecurityState,
    pub(crate) lock: crate::lock::LockState,
    // The Share dialog's fields.
    pub(crate) share: crate::share::ShareForm,
    // The Export PDF dialog's fields.
    pub(crate) export: crate::export::ExportForm,
    // Where settings and themes live; `None` keeps them in memory only.
    pub(crate) config_dir: Option<PathBuf>,
    pub(crate) settings: Settings,
    settings_writer: Option<SettingsWriter>,

    /// The settings as last handed to the writer or read from the file, and how often the writer was
    /// handed changes.
    settings_saved: Settings,
    settings_sent: usize,
    pub(crate) settings_error: Option<SharedString>,
    /// The Name field of Settings.
    pub(crate) name_input: Entity<InputState>,
    /// The Settings dialog's page and search, kept while the app runs so it reopens where it was left.
    pub(crate) settings_state: Entity<gpui_kit::component::setting::SettingsState>,
    pub(crate) themes: Vec<Named>,
    pub(crate) palette: Palette,
    pub(crate) route: Route,
    pub(crate) editing: Option<NodeId>,
    /// The embed or reference list the edited block was pressed in, `None` for its own page, so a
    /// block shown twice edits in one place.
    pub(crate) edit_host: Option<NodeId>,
    /// Referenced blocks whose referencing blocks are open under them.
    pub(crate) refs_open: std::collections::HashSet<NodeId>,
    /// The selected blocks, and every one of them as of the last frame, for drawing.
    pub(crate) selection: Option<crate::selection::Selection>,
    pub(crate) selected_now: std::collections::HashSet<NodeId>,
    /// Where dragged blocks would drop: the block under the pointer and the place beside it.
    pub(crate) drop_target: Option<(NodeId, crate::dragdrop::Place)>,

    /// The views left by navigating, newest last, and the views left by going back.
    pub(crate) back: Vec<Route>,

    /// The text run whose link the pointer is over, by block and run, so it shows the hand.
    pub(crate) link_hover: Option<(NodeId, u64)>,
    /// The link the pointer rests on, whose page shows in a card once it has rested long enough.
    pub(crate) link_preview: Option<crate::preview::Preview>,

    /// The Typst calls in the edited text.
    pub(crate) calls: crate::calls::Calls,
    pub(crate) spelling: crate::spelling::SpellState,

    pub(crate) forward: Vec<Route>,
    /// The edited block's text when its edit began or was last committed: the editor is dirty
    /// only when it differs from this, so a change an agent or peer made meanwhile is not
    /// overwritten by text nobody typed.
    editing_from: String,

    /// Whether the edited block was shown in a right sidebar that has closed since.
    edit_hidden: bool,
    /// Whether the last frame showed the PDF or book reader, and whether it has closed since.
    pane_shown: bool,
    pane_closed: bool,
    /// The edited block's text when its edit began, kept across autosaves, so Undo stays inside the
    /// editor for everything typed in this edit, as it did before typing was saved while it went on.
    editing_start: String,
    /// The pending save of the edited block's text, restarted by every change.
    autosave: Option<Task<()>>,
    /// Set once leaving was refused because edits could not be saved, so a second try goes ahead.
    pub(crate) unsaved_warned: bool,
    pub(crate) backups: crate::backups::Backups,
    pub(crate) editor: Entity<TextareaState>,

    /// The toolbar over the edited block's selection.
    pub(crate) format_bar: Entity<crate::format::FormatBar>,

    /// The code box fence blocks are edited in.
    pub(crate) code_box: crate::code::CodeBox,
    /// Query blocks' answers, and the edited query's and table cell's state.
    pub(crate) queries: crate::query::Queries,
    /// The search palette, opened with Ctrl+K.
    pub(crate) search: crate::search::Search,
    /// The find and replace bar, opened with Ctrl+F.
    pub(crate) find: crate::find::FindBar,
    /// The command palette, opened with Ctrl+Shift+P.
    pub(crate) palette_state: Option<crate::palette::Palette>,
    /// What the main column shows of a page or the journals, and where it is scrolled to.
    pub(crate) stream: crate::stream::Stream,
    /// The page whose title is being edited, and its field.
    pub(crate) renaming: Option<NodeId>,
    pub(crate) title_input: Entity<InputState>,
    pub(crate) page_form: crate::page_settings::PageForm,

    /// The Add Bibliography Source dialog.
    pub(crate) source_form: crate::sources::SourceForm,

    /// The Text to Speech and Translate dialogs.
    pub(crate) voice: crate::voice::VoiceForm,
    pub(crate) page_list: crate::page_list::PageList,
    pub(crate) focus: FocusHandle,
    // The in-window menu bar; macOS shows the menus in the system bar instead.
    pub(crate) menu_bar: Option<Entity<AppMenuBar>>,
    pub(crate) status: Option<SharedString>,
    // A message that reports rather than warns, shown when there is no status.
    pub(crate) notice: Option<SharedString>,
    pub(crate) right: Vec<NodeId>,
    // Whether Agent Edits shows how to pair an agent once one has edited.
    pub(crate) pairing: bool,
    // The agent paired last and its token, shown in Agent Edits until the app closes.
    pub(crate) agent_token: Option<(String, String)>,
    // The desktop app connected last and what is left to do in it, or why it could not be connected.
    pub(crate) desktop_agent: Option<Result<SharedString, SharedString>>,
    pub(crate) sections: crate::page::Sections,
    pub(crate) graph_menu: bool,
    pub(crate) graph_board: crate::graph_view::GraphBoard,
    pub(crate) derived: Derived,
    pub(crate) math: Math,

    /// The graph service for SDKs and agents, while the open graph is served.
    pub(crate) service: Option<crate::service::Hosted>,
    /// Agents of the open graph: who may edit, where each last edited, and what it changed.
    pub(crate) agents: crate::agents::Agents,
    pub(crate) plugins: crate::plugins::Plugins,
    /// Sharing from this device and following a shared graph's host.
    pub(crate) peers: crate::peers::Peers,
    /// The one redraw scheduled for when outside edits' flashes and cursors fade.
    pub(crate) outside_redraw: Option<Task<()>>,
    /// Drawn D2 diagrams, and the preview of the edited one.
    pub(crate) diagrams: Diagrams,
    /// The height of the window when it was last drawn, which figures are enlarged to at most.
    pub(crate) view_height: f32,
    pub(crate) diagram_preview: crate::fenced::DiagramPreview,
    /// Typst snippets typeset in sandboxed workers.
    pub(crate) snippets: crate::snippet::Snippets,

    /// The Typst files blocks and exports are typeset with.
    pub(crate) typst: crate::typst_folder::TypstFolder,

    /// The attachments of each block as last laid out, by the embed it is shown in and the block,
    /// and the pixel size of each attached image, read once per blob.
    pub(crate) attachments: crate::files::Attachments,
    /// Audio playback belongs to the window across page changes.
    pub(crate) media: Entity<crate::media::MediaPlayer>,

    /// The slash-command palette, and the link and tag completion list.
    pub(crate) slash: crate::slash::SlashPalette,
    pub(crate) completion: crate::complete::CompletionList,

    /// The editor's text length when it last changed, to tell typing from deleting.
    pub(crate) typed_len: usize,

    /// Drawings at rest, and the one open for drawing.
    pub(crate) drawing: crate::drawing::Drawings,

    /// Highlighted code blocks at rest.
    pub(crate) highlights: crate::syntax::Highlights,

    /// The diagram shown over the whole window, when one is.
    pub(crate) diagram_board: Option<crate::fenced::DiagramBoard>,
    pub(crate) image_board: Option<crate::image_board::ImageBoard>,
    /// The PDF or book open beside the main column.
    pub(crate) reading: crate::reader::ReaderPane,

    /// Open time logs, the Tasks view's filter, and the ticker that repaints running clocks.
    pub(crate) tasks: crate::tasks::Tasks,
    /// The Tasks view's query line, which narrows the tasks its status chips list.
    pub(crate) task_filter: Entity<InputState>,
    _ticker: Task<()>,

    /// True while the window is full screen because a whiteboard or a diagram asked for it.
    pub(crate) board_fullscreen: bool,

    /// New releases: the install kind, the update key and the phase of a check or download.
    pub(crate) updates: crate::updates::Updates,

    /// Whether this is a built-in page's read-only outliner rather than the app's own.
    pub(crate) reader: bool,
    /// The built-in pages' read-only outliners, each over its own graph, shown in the main area on
    /// [`Route::Builtin`] and kept while Back or Forward can return to them.
    pub(crate) builtin: Vec<(crate::builtin::Builtin, Entity<Outliner>)>,

    /// When the latest press arrived, so the frame that answers it can log the response time.
    pressed: Option<Instant>,
    _subscriptions: Vec<Subscription>,
}

/* === Enums === */

/// What the main column shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Journals,
    Page(NodeId),
    /// One block of a page alone with its children, zoomed into.
    Block(NodeId),
    Pages,
    Tags,
    Properties,
    Tasks,
    Graph,
    Graphs,
    /// A built-in page, such as Welcome or What's New: read-only, shipped beside the app and in no graph.
    Builtin(crate::builtin::Builtin),
}

/// Where the caret lands when a block starts editing.
#[derive(Clone, Copy)]
pub enum Caret {
    Start,
    End,
    At(usize),
}

/* === Traits === */

/* === Implementations === */

impl Outliner {
    pub fn new(workspace: Workspace, graph_name: String, config_dir: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::construct(workspace, graph_name, config_dir, None, window, cx);
        let first_launch = !this.settings.welcomed;
        this.adopt_all_tags();
        this.prune_journals();
        this.follow_typst_folders(cx);
        this.load_spelling(cx);
        this.welcome_once(window, cx);
        this.whats_new_once(first_launch, window, cx);
        this.serve(window, cx);
        this.connect_peers(window, cx);
        this.sync_servers(window, cx);
        this.schedule_updates(cx);
        this.schedule_reminders(cx);
        this.schedule_backups(cx);
        this.start_app_lock(window, cx);
        // Focus Starts in the Outliner, So Shortcuts and Menu Commands Work Before the First Click.
        if !this.lock.locked {
            window.focus(&this.focus, cx);
        }
        this
    }

    /// The outliner over `workspace` with its theme applied and nothing started: the main window's,
    /// or with `reader` settings, a built-in page's, which never saves them.
    pub(crate) fn construct(
        mut workspace: Workspace, graph_name: String, config_dir: Option<PathBuf>, reader: Option<Settings>, window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 400).submit_on_enter(true));
        let format_bar = cx.new(|cx| crate::format::FormatBar::new(editor.clone(), cx));
        let drawing = crate::drawing::Drawings::new(window, cx);
        let code_box = crate::code::CodeBox::new(window, cx);
        let queries = crate::query::Queries::new(window, cx);
        let search = crate::search::Search::new(window, cx);
        let find = crate::find::FindBar::new(window, cx);
        let title_input = cx.new(|cx| InputState::new(window, cx).placeholder("Page title"));
        let graph_form = crate::add_graph::GraphForm::new(window, cx);
        let graphs = crate::graphs::GraphsView::new(window, cx);
        let template_form = crate::templates::TemplateForm::new(window, cx);
        let settings_state = cx.new(|cx| gpui_kit::component::setting::SettingsState::new(window, cx));
        let share = crate::share::ShareForm::default();
        let export = crate::export::ExportForm::new(window, cx);
        let server = crate::connect::ServerForm::new(window, cx);
        let sign_in = crate::sign_in::SignInForm::new(window, cx);
        let account = crate::account::AccountForm::new(window, cx);
        let server_settings = crate::server_settings::ServerSettings::new(window, cx);
        let security = crate::security::SecurityState::new(window, cx);
        let lock = crate::lock::LockState::new(window, cx);
        let data_dir = settings::data_dir();
        let (registry, secrets): (Registry, Arc<dyn Secrets>) = match &config_dir {
            Some(dir) => (crate::registry::load(dir), Arc::new(Keychain::default())),
            None => (Registry::default(), Arc::new(Session::default())),
        };
        let page_form = crate::page_settings::PageForm::new(window, cx);
        let source_form = crate::sources::SourceForm::new(window, cx);
        let (voice, voice_subscriptions) = crate::voice::VoiceForm::new(window, cx);
        let page_list = crate::page_list::PageList::new(window, cx);
        let graph_board = crate::graph_view::GraphBoard::new(window, cx);
        let task_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter: #project, priority: high, deadline <= today+7d, words"));
        let mut subscriptions = vec![
            cx.subscribe_in(&editor, window, Self::on_editor),
            cx.subscribe_in(&drawing.text_box.state, window, Self::on_text_box),
            cx.subscribe_in(&code_box.plain, window, Self::on_code),
            cx.subscribe_in(&code_box.query, window, Self::on_code),
            cx.subscribe_in(&queries.cell, window, Self::on_query_cell),
            cx.subscribe_in(&code_box.language, window, Self::on_code_language),
            cx.subscribe_in(&search.input, window, Self::on_search),
            cx.subscribe_in(&find.query, window, Self::on_find),
            cx.subscribe_in(&find.replacement, window, Self::on_replacement),
            cx.subscribe_in(&title_input, window, Self::on_title_input),
            cx.subscribe_in(&page_list.filter, window, |_, _, _: &InputEvent, _, cx| cx.notify()),
            cx.subscribe_in(&graph_board.filter, window, |this, _, _: &InputEvent, _, cx| this.on_graph_filter(cx)),
            cx.subscribe_in(&task_filter, window, |_, _, _: &InputEvent, _, cx| cx.notify()),
            cx.subscribe_in(&graphs.filter, window, |_, _, _: &InputEvent, _, cx| cx.notify()),
            cx.subscribe_in(&server.filter, window, |_, _, _: &InputEvent, _, cx| cx.notify()),
            cx.subscribe_in(&export.search, window, Self::on_export_search),
            cx.observe_window_appearance(window, |this, window, cx| {
                // A Built-In Page's Outliner Takes Its Look From the Main One, Which Hands It On.
                if !this.reader {
                    this.apply_theme(window, cx);
                }
            }),
        ];
        subscriptions.extend(page_form.fields().map(|field| cx.subscribe_in(&field, window, Self::on_page_field)));
        subscriptions.extend(voice_subscriptions);
        let status = workspace.today().err().map(|error| SharedString::from(error.to_string()));
        let is_reader = reader.is_some();
        let mut settings =
            reader.or_else(|| config_dir.as_ref().map(|dir| Settings::load_personal(&dir.join("settings.toml")))).unwrap_or_default();
        crate::policy::get().apply(&mut settings);
        let (name_input, naming) = crate::profile::name_input(&settings, window, cx);
        subscriptions.push(naming);
        let pack = crate::pack::Pack::get(cx);
        let (themes, mut problems) =
            config_dir.as_ref().map_or_else(|| (pack.themes().to_vec(), Vec::new()), |dir| theme::discover(&dir.join("themes"), &pack));
        problems.splice(0..0, pack.problems().iter().cloned());
        let status = status.or_else(|| problems.first().map(|problem| SharedString::from(format!("Theme skipped: {problem}"))));
        let keymap = cx.try_global::<crate::keymap::Problems>().and_then(|problems| problems.0.first().cloned());
        let status = status.or_else(|| keymap.map(|problem| SharedString::from(format!("Keybindings: {problem}"))));
        let focus = cx.focus_handle();
        // Closing the Pane That Held the Focus Returns It Here, So Shortcuts Keep Working Without a Click.
        if !is_reader {
            subscriptions.push(cx.on_focus_lost(window, Self::take_lost_focus));
        }
        // A Built-In Page's Outliner Lives Inside the Main Window, Which Alone Decides When It Closes.
        if !is_reader {
            window.on_window_should_close(cx, {
                let this = cx.entity().downgrade();
                move |window, cx| this.upgrade().is_none_or(|this| this.update(cx, |this, cx| this.ready_to_leave(window, cx)))
            });
        }
        // Diagrams Are Cached on Disk Only When Settings Are, So Tests Leave No Files Behind.
        let config_dir_cache = config_dir.is_some();
        let media =
            cx.new(|cx| crate::media::MediaPlayer::new(settings.playback, config_dir_cache.then(|| data_dir.join("positions.json")), cx));
        let mut this = Self {
            workspace,
            graph_name,
            data_dir,
            registry,
            secrets,
            busy: crate::switching::Busy::default(),
            graph_form,
            graphs,
            template_form,
            file_details: None,
            pressed_file: None,
            server,
            sign_in,
            account,
            keep: None,
            server_settings,
            security,
            lock,
            share,
            export,
            config_dir,
            settings_saved: settings.clone(),
            settings_sent: 0,
            settings,
            settings_writer: (!is_reader).then(|| Self::settings_writer(window, cx)),
            settings_error: None,
            name_input,
            settings_state,
            themes,
            palette: Palette::light(),
            route: Route::Journals,
            editing: None,
            edit_host: None,
            refs_open: std::collections::HashSet::new(),
            selection: None,
            selected_now: std::collections::HashSet::new(),
            drop_target: None,
            back: Vec::new(),
            link_hover: None,
            forward: Vec::new(),
            editing_from: String::new(),
            edit_hidden: false,
            pane_shown: false,
            pane_closed: false,
            editing_start: String::new(),
            autosave: None,
            unsaved_warned: false,
            adding: Vec::new(),
            backups: crate::backups::Backups::default(),
            editor,
            format_bar,
            code_box,
            queries,
            search,
            find,
            palette_state: None,
            stream: crate::stream::Stream::default(),
            link_preview: None,
            calls: crate::calls::Calls::default(),
            spelling: crate::spelling::SpellState::default(),
            renaming: None,
            title_input,
            page_form,
            source_form,
            voice,
            page_list,
            task_filter,
            focus,
            menu_bar: None,
            status,
            notice: None,
            right: Vec::new(),
            pairing: false,
            agent_token: None,
            desktop_agent: None,
            sections: crate::page::Sections::default(),
            graph_menu: false,
            graph_board,
            derived: Derived::default(),
            view_height: window.viewport_size().height.as_f32(),
            diagrams: Diagrams::new(
                std::env::current_exe().unwrap_or_default(),
                config_dir_cache.then(|| settings::cache_dir().join("diagrams")),
            ),
            snippets: crate::snippet::Snippets::new(std::env::current_exe().unwrap_or_default()),
            typst: crate::typst_folder::TypstFolder::default(),
            diagram_preview: crate::fenced::DiagramPreview::default(),
            attachments: crate::files::Attachments::default(),
            media,
            slash: crate::slash::SlashPalette::default(),
            completion: crate::complete::CompletionList::default(),
            typed_len: 0,
            drawing,
            highlights: crate::syntax::Highlights::default(),
            diagram_board: None,
            image_board: None,
            reading: Default::default(),
            tasks: crate::tasks::Tasks::default(),
            _ticker: Self::start_ticker(cx),
            board_fullscreen: false,
            math: Math::new(),
            service: None,
            agents: crate::agents::Agents::default(),
            plugins: crate::plugins::Plugins::default(),
            peers: crate::peers::Peers::default(),
            outside_redraw: None,
            updates: crate::updates::Updates::new(),
            reader: is_reader,
            builtin: Vec::new(),
            pressed: None,
            _subscriptions: subscriptions,
        };
        this.apply_theme(window, cx);
        if !is_reader {
            this.settle_files(cx);
        }
        this
    }

    /// Keeps `subscriptions` alive as long as the outliner.
    pub(crate) fn push_subscriptions(&mut self, subscriptions: impl IntoIterator<Item = Subscription>) {
        self._subscriptions.extend(subscriptions);
    }

    /* --- Theme and Settings --- */

    /// The palette the settings and the system appearance call for.
    fn chosen_palette(&self, window: &Window, cx: &App) -> Palette {
        if let Choice::Named(name) = &self.settings.theme
            && let Some(theme) = self.themes.iter().find(|theme| &theme.name == name)
        {
            return theme.palette;
        }
        let dark = matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
        crate::pack::Pack::get(cx).palette(dark)
    }

    /// Sets the zoom, kept within its range in steps, and saves it.
    pub(crate) fn set_zoom(&mut self, zoom: f32, window: &mut Window, cx: &mut Context<Self>) {
        let (low, high) = theme::ZOOM_RANGE;
        let percent = ((zoom.clamp(low, high) / theme::ZOOM_STEP).round() * theme::ZOOM_STEP * 100.).round() as u16;
        self.settings.zoom = (percent != 100).then_some(percent);
        self.save_settings();
        self.apply_zoom(window, cx);
    }

    fn apply_zoom(&self, window: &mut Window, cx: &mut Context<Self>) {
        let zoom = f32::from(self.settings.zoom.unwrap_or(100)) / 100.;
        cx.set_global(theme::Zoom(zoom));
        // The Component Library Resets the Window's Rem to Its Font Size Every Frame, So the Zoom
        // Goes There: All UI Text Is Sized in Rems, and Grows and Shrinks With the Page Text.
        let size = theme::text_px(cx);
        gpui_kit::component::Theme::update(cx, move |theme| theme.font_size = size);
        window.set_rem_size(size);
        self.hand_on_look(cx);
        cx.notify();
    }

    pub(crate) fn set_content_width(&mut self, width: u16, cx: &mut Context<Self>) {
        self.settings.set_content_width(width);
        self.save_settings();
        self.apply_content_width(cx);
    }

    pub(crate) fn set_wide_mode(&mut self, on: bool, cx: &mut Context<Self>) {
        self.settings.wide_mode = on;
        self.save_settings();
        self.refresh_menus(cx);
        self.apply_content_width(cx);
    }

    fn apply_content_width(&self, cx: &mut Context<Self>) {
        let width = self.settings.content_width.unwrap_or(settings::DEFAULT_CONTENT_WIDTH);
        cx.set_global(theme::ContentWidth((!self.settings.wide_mode).then_some(width)));
        cx.notify();
    }

    pub(crate) fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_content_width(cx);
        self.apply_zoom(window, cx);
        self.refresh_menus(cx);
        self.palette = self.chosen_palette(window, cx);
        self.diagrams.set_palette(&self.palette);
        self.highlights.set_palette(&self.palette);
        theme::install(&self.palette, cx);
        self.hand_on_look(cx);
        cx.notify();
    }

    pub(crate) fn set_theme(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme = choice;
        self.save_settings();
        self.apply_theme(window, cx);
    }

    /// Installs the menus, with the current theme checked, and shows them in the menu bar.
    pub(crate) fn refresh_menus(&mut self, cx: &mut Context<Self>) {
        // The Menus Belong to the App; a Built-In Page Installs None of Its Own.
        if self.reader {
            return;
        }
        Menus::standard(&self.settings).install(cx);
        if cfg!(target_os = "macos") {
            return;
        }
        match &self.menu_bar {
            Some(bar) => bar.update(cx, |bar, cx| bar.reload(cx)),
            None => self.menu_bar = Some(AppMenuBar::new(cx)),
        }
    }

    /// Cycles System, Light, Dark, then each theme file by its own name.
    pub(crate) fn cycle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<_> = self.themes.iter().map(|theme| theme.name.clone()).collect();
        self.settings.theme = match &self.settings.theme {
            Choice::System => names.first().cloned().map_or(Choice::System, Choice::Named),
            Choice::Named(current) => match names.iter().position(|name| name == current) {
                Some(index) if index + 1 < names.len() => Choice::Named(names[index + 1].clone()),
                _ => Choice::System,
            },
        };
        self.save_settings();
        self.apply_theme(window, cx);
    }

    pub(crate) fn theme_label(&self) -> String {
        match &self.settings.theme {
            Choice::System => "System".to_owned(),
            Choice::Named(name) => name.clone(),
        }
    }

    /// Where new graphs are created: the Graph Library setting, or `graphs` in the data folder.
    pub(crate) fn library(&self) -> PathBuf {
        self.settings.library.clone().unwrap_or_else(|| self.data_dir.join("graphs"))
    }

    /// Makes `name` the default graph, opened on start when the last one is gone.
    pub(crate) fn set_default_graph(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.registry.set_default(name).is_ok() {
            self.save_registry();
        }
        cx.notify();
    }

    /// Asks for the Graph Library folder, where new graphs go.
    pub(crate) fn choose_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose Graph Library".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update(cx, |this, cx| {
                this.settings.library = Some(path);
                this.save_settings();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Moves all of a graph's data to the system's trash and then forgets the graph, saying `notice`.
    pub(crate) fn delete_graph(&mut self, name: &str, notice: String, cx: &mut Context<Self>) {
        // The Person's Own Typst Folder Can Sit Beside a Graph and Must Outlive It.
        let Some(user) = self.user_typst_folder() else {
            self.status = Some("This window has no settings folder, so it cannot delete graphs.".into());
            return cx.notify();
        };
        let registry = self.registry.clone();
        self.delete_graph_with(name, notice, move |graph| registry.trash(graph, &user), cx);
    }

    /// Runs `trash` away from the main thread, for the reason [`Self::open_path`] gives. The graph
    /// stays listed until its data is gone, so one that cannot be deleted is not lost.
    fn delete_graph_with(
        &mut self, name: &str, notice: String, trash: impl FnOnce(&Graph) -> kastalia_registry::Result<Vec<PathBuf>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if name.eq_ignore_ascii_case(&self.graph_name) {
            self.status = Some("Open another graph before deleting this one.".into());
            return cx.notify();
        }
        if self.refuse_busy(name, cx) {
            return;
        }
        let Some(graph) = self.registry.get(name).cloned() else { return };
        let name = graph.name.clone();
        self.busy.begin(&name, Doing::Deleting);
        self.inform(format!("Deleting {name}…"));
        cx.notify();
        let trashing = cx.background_spawn(async move {
            let id = kastalia_engine::sync::graph_at(&graph.path).ok();
            let shared = trash(&graph)?;
            if let Some(id) = id {
                crate::service::delete_shared(id);
            }
            Ok::<_, kastalia_registry::Error>(shared)
        });
        cx.spawn(async move |this, cx| {
            let result = trashing.await;
            this.update(cx, |this, cx| {
                this.busy.end(&name, Doing::Deleting);
                match result.and_then(|shared| Ok((this.registry.remove(&name)?, shared))) {
                    Ok((graph, shared)) => {
                        for remote in &graph.remotes {
                            if let Err(error) = this.secrets.delete(&remote.secret_key(&graph.name)) {
                                tracing::warn!(%error, "cannot delete a deleted graph's secret");
                            }
                        }
                        this.inform(match shared.is_empty() {
                            true => notice,
                            false => {
                                let kept: Vec<_> = shared.iter().map(|path| path.display().to_string()).collect();
                                format!(
                                    "{notice} These stay, because they may hold other things or another graph uses them: {}.",
                                    kept.join(", ")
                                )
                            }
                        });
                        this.save_registry();
                    }
                    Err(error) => this.status = Some(format!("Cannot delete {name}: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Shows a message that reports, not warns: in the status bar's quiet style.
    pub(crate) fn inform(&mut self, text: impl Into<SharedString>) {
        self.status = None;
        self.notice = Some(text.into());
    }

    /// Writes the graph list, and says so in the status line when it cannot: the change then lasts
    /// only until the app quits.
    pub(crate) fn save_registry(&mut self) {
        let Some(dir) = &self.config_dir else { return };
        if let Err(error) = crate::registry::save(&mut self.registry, dir) {
            self.status =
                Some(format!("Cannot save the graph list; this change is lost when {} quits: {error}", crate::pack::label()).into());
        }
    }

    /// Takes in graphs a command added to the list while the app runs, such as one that
    /// `kastalia export` downloaded.
    pub(crate) fn adopt_graphs(&mut self) {
        let Some(dir) = &self.config_dir else { return };
        match self.registry.adopt(&dir.join(kastalia_registry::FILE)) {
            Ok(true) => self.save_registry(),
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, "cannot read the graph list"),
        }
    }

    /// Forgets a graph; its database and files stay where they are.
    pub(crate) fn forget_graph(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.refuse_busy(name, cx) {
            return;
        }
        if name.eq_ignore_ascii_case(&self.graph_name) {
            self.status = Some("Open another graph before removing this one.".into());
        } else if let Ok(graph) = self.registry.remove(name) {
            for remote in &graph.remotes {
                if let Err(error) = self.secrets.delete(&remote.secret_key(&graph.name)) {
                    tracing::warn!(%error, "cannot delete a removed graph's secret");
                }
            }
            self.inform(format!("Removed {} from the list; its files are still in {}.", graph.name, graph.path.display()));
            self.save_registry();
        }
        cx.notify();
    }

    /// Stops syncing a graph with its server: forgets the remote and its sign-in, and keeps the
    /// local copy and any other links. Its server copy stays on the server.
    pub(crate) fn disconnect_remote(
        &mut self, name: &str, remote: &kastalia_registry::Remote, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(graph) = self.registry.get(name).cloned() else { return };
        if !graph.remotes.contains(remote) {
            return;
        }
        // A Server Graph Disconnected Here Is Stopped, So the Account's Sync Does Not Copy It Again.
        if remote.is_server() && !remote.graph.is_empty() {
            self.registry.set_stopped(&remote.url, &remote.account, &remote.graph, true);
        }
        if let Err(error) = self.secrets.delete(&remote.secret_key(&graph.name)) {
            tracing::warn!(%error, "cannot delete a disconnected graph's secret");
        }
        if let Err(error) = self.registry.remove_remote(&graph.name, &remote.url, &remote.account) {
            self.status = Some(error.to_string().into());
            return cx.notify();
        }
        if graph.name.eq_ignore_ascii_case(&self.graph_name) {
            self.connect_peers(window, cx);
        }
        self.inform(format!("{} no longer syncs with {}. Its copy on this device stays.", graph.name, remote.host()));
        self.save_registry();
        cx.notify();
    }

    /// The main outliner owns `settings.toml`. One worker writes its changes in order, including on quit,
    /// and looks every second whether the file was edited outside the app.
    fn settings_writer(window: &mut Window, cx: &mut Context<Self>) -> SettingsWriter {
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<Option<(PathBuf, Changes)>>();
        let worker = cx.spawn_in(window, async move |this, cx| {
            let mut file = SettingsFile::default();
            let mut received = 0;
            while let Some(Some((path, changes))) = receiver.recv().await {
                let saving = !changes.is_empty();
                received += usize::from(saving);
                let work = cx.background_executor().spawn(async move {
                    let result = file.sync(&path, changes);
                    (file, result)
                });
                let result;
                (file, result) = work.await;
                this.update_in(cx, |this, window, cx| match result {
                    Ok(settings) => {
                        this.settings_synced(cx);
                        // Changes Still on Their Way to the File Come Back With the Rest of It.
                        if let Some(settings) = settings.filter(|_| received == this.settings_sent) {
                            this.adopt_settings(settings, window, cx);
                        }
                    }
                    Err(error) if saving || this.settings_error.as_deref() != Some(error.as_str()) => {
                        this.settings_failed(error);
                        cx.notify();
                    }
                    Err(_) => {}
                })
                .ok();
            }
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SETTINGS_CHECK).await;
                let alive = this.update(cx, |this, _| {
                    if let (Some(dir), Some(writer)) = (&this.config_dir, &this.settings_writer) {
                        writer.send(Some((dir.join(SETTINGS_FILE), Changes::new()))).ok();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        let stop = sender.clone();
        let mut worker = Some(worker);
        App::on_app_quit(cx, move |_| {
            let worker = worker.take();
            let stop = stop.clone();
            async move {
                // Queue the stop after all synchronous quit callbacks have run.
                let _ = stop.send(None);
                if let Some(worker) = worker {
                    worker.await;
                }
            }
        })
        .detach();
        sender
    }

    fn settings_failed(&mut self, error: impl Into<SharedString>) {
        let message = error.into();
        tracing::warn!("{message}");
        self.notice = Some(message.clone());
        self.settings_error = Some(message);
        self.voice.settings_save_failed();
    }

    /// Takes back what was said about a file that could not be read or written.
    fn settings_synced(&mut self, cx: &mut Context<Self>) {
        if let Some(previous) = self.settings_error.take() {
            if self.notice.as_ref() == Some(&previous) {
                self.notice = None;
            }
            cx.notify();
        }
    }

    pub(crate) fn save_settings(&mut self) {
        crate::policy::get().apply(&mut self.settings);
        let (Some(dir), Some(writer)) = (&self.config_dir, &self.settings_writer) else { return };
        let changes = match self.settings.changes_since(&self.settings_saved) {
            Ok(changes) if changes.is_empty() => return,
            Ok(changes) => changes,
            Err(error) => return self.settings_failed(error.to_string()),
        };
        if writer.send(Some((dir.join(SETTINGS_FILE), changes))).is_err() {
            return self.settings_failed("The settings writer stopped, so changes may be lost after restart.");
        }
        self.settings_saved = self.settings.clone();
        self.settings_sent += 1;
    }

    /// Takes over settings read from the file, with what each control in Settings does beside changing its
    /// value. A locked window stays locked, and the graph to start with is only for the next start.
    fn adopt_settings(&mut self, mut settings: Settings, window: &mut Window, cx: &mut Context<Self>) {
        crate::policy::get().apply(&mut settings);
        if settings == self.settings {
            return;
        }
        self.settings_saved = settings.clone();
        let old = std::mem::replace(&mut self.settings, settings);
        if (old.right_sidebar, old.panel) != (self.settings.right_sidebar, self.settings.panel) {
            self.leave_aside(None);
        }
        let playback = self.settings.playback;
        self.media.update(cx, |player, cx| player.adopt(old.playback, playback, cx));
        if (old.spelling.enabled, &old.spelling.languages) != (self.settings.spelling.enabled, &self.settings.spelling.languages) {
            self.load_spelling(cx);
        }
        if self.settings.editor.prune_journals && !old.editor.prune_journals {
            self.prune_journals();
        }
        if old.plugin_developer_mode != self.settings.plugin_developer_mode {
            self.restart_plugins(window, cx);
        }
        if old.name != self.settings.name {
            self.name_changed(window, cx);
        }
        let approved = self.settings.agents.get(&self.graph_name);
        if approved != old.agents.get(&self.graph_name) {
            self.agents.set_approved(approved.cloned().unwrap_or_default());
        }
        if old.graph_view.get(&self.graph_name) != self.settings.graph_view.get(&self.graph_name) {
            self.fill_graph_filter(window, cx);
            self.graph_board.refit();
        }
        self.apply_theme(window, cx);
        cx.notify();
    }

    /// Opens `settings.toml` in the app for its type, making it first when nothing was saved yet.
    pub(crate) fn open_settings_file(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.config_dir.as_ref().map(|dir| dir.join(SETTINGS_FILE)) else { return };
        let made = path.parent().map_or(Ok(()), std::fs::create_dir_all);
        match made.and_then(|()| std::fs::File::create_new(&path)) {
            Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                self.notice = Some(format!("Cannot open {}: {error}", path.display()).into());
                return cx.notify();
            }
            _ => {}
        }
        Self::open_path(path.clone(), system::open, cx, move |this, opened, cx| {
            if !matches!(opened, Opening::Done) {
                this.notice = Some(format!("No app opens settings.toml. It is at {}.", path.display()).into());
                cx.notify();
            }
        });
    }

    pub(crate) fn toggle_hidden(&mut self, entry: &str, cx: &mut Context<Self>) {
        if !self.settings.hidden.remove(entry) {
            self.settings.hidden.insert(entry.to_owned());
        }
        self.save_settings();
        cx.notify();
    }

    /// Opens the right sidebar on `panel`, as View > Panels and the sidebar's tabs ask.
    pub(crate) fn show_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        let changed = self.settings.panel != panel;
        if changed {
            self.leave_aside(None);
        }
        self.settings.panel = panel;
        self.settings.right_sidebar = true;
        self.save_settings();
        if changed {
            self.refresh_menus(cx);
        }
        cx.notify();
    }

    pub(crate) fn toggle_right(&mut self, cx: &mut Context<Self>) {
        self.leave_aside(None);
        self.settings.right_sidebar = !self.settings.right_sidebar;
        self.save_settings();
        cx.notify();
    }

    /// Notes that the right sidebar stops showing `page`, or all of its pages, so a block edited there
    /// is saved and left once it is gone from the window.
    pub(crate) fn leave_aside(&mut self, page: Option<NodeId>) {
        let edited = self.editing.and_then(|block| self.workspace.read(|graph| graph.page_of(block)));
        self.edit_hidden = edited.is_some_and(|edited| {
            self.shown_page() != Some(edited) && self.right.contains(&edited) && page.is_none_or(|page| page == edited)
        });
    }

    /// Takes the focus when what held it closed, such as the PDF or book reader. An edited block that is
    /// only scrolled out of view keeps it, so typing goes on where it was.
    fn take_lost_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lock.locked {
            return;
        }
        if std::mem::take(&mut self.edit_hidden) {
            cx.defer_in(window, |this, window, cx| {
                if this.commit_text(window, cx) {
                    this.stop_editing();
                }
                window.focus(&this.focus, cx);
                cx.notify();
            });
        } else if self.pane_closed || window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
    }

    /// Takes the focus from a field before a menu opens. The menu bar sends its command to what had the
    /// focus, and a block's field is gone by then, since losing the focus ends the edit, so the command
    /// would reach nothing. A reader stays open and keeps the focus, as Find is its own there.
    fn leave_field_for_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.reader_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
    }

    /* --- Events --- */

    fn on_editor(&mut self, _: &Entity<TextareaState>, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // Enter Always Moves On to the Next Block; in a Fence It Keeps the Fence Whole.
            InputEvent::PressEnter { shift: false, secondary: false } if self.in_fence(cx) => self.enter_from_fence(window, cx),
            InputEvent::PressEnter { shift: false, secondary: false } => {
                if !self.run_completion(None, window, cx) && !self.run_slash(None, window, cx) {
                    self.split(window, cx);
                }
            }
            // Ctrl+Enter Writes a New Line in a Fence, and Cycles a Text Block's Task Status, as in Logseq.
            InputEvent::PressEnter { shift: false, secondary: true } if self.in_fence(cx) => new_line(window, cx),
            InputEvent::PressEnter { shift: false, secondary: true } => self.cycle_task(window, cx),
            InputEvent::Change => {
                self.close_brackets(window, cx);
                self.convert_habit(window, cx);
                self.autocorrect_typed(window, cx);
                self.editor_changed(cx);
                self.follow_marker(window, cx);
                self.schedule_autosave(window, cx);
            }
            // Focus Moving Into the Code Box Keeps the Block Edited.
            // A Failed Commit Keeps the Edit Open, So the Typed Text Is Not Lost.
            InputEvent::Blur if self.code_box.open.is_none() && self.palette_state.is_none() => {
                if self.commit_text(window, cx) {
                    self.stop_editing();
                }
                cx.notify();
            }
            _ => {}
        }
    }

    fn on_indent(&mut self, _: &IndentBlock, window: &mut Window, cx: &mut Context<Self>) {
        if (!self.completion_only_new() && self.run_completion(None, window, cx)) || self.run_slash(None, window, cx) {
            return;
        }
        if let Some(block) = self.editing {
            self.indent(block, window, cx);
        } else {
            self.indent_selection(false, cx);
        }
    }

    fn on_outdent(&mut self, _: &OutdentBlock, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = self.editing {
            self.outdent(block, window, cx);
        } else {
            self.indent_selection(true, cx);
        }
    }

    fn on_move_up(&mut self, _: &MoveBlockUp, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = self.editing {
            self.reorder(block, -1, window, cx);
        } else {
            self.reorder_selection(-1, cx);
        }
    }

    fn on_move_down(&mut self, _: &MoveBlockDown, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(block) = self.editing {
            self.reorder(block, 1, window, cx);
        } else {
            self.reorder_selection(1, cx);
        }
    }

    /// Up moves within a multi-line block first, then to the block above.
    fn on_previous(&mut self, _: &PreviousBlock, window: &mut Window, cx: &mut Context<Self>) {
        if self.move_completion(-1, cx) || self.move_slash(-1, cx) {
            return;
        }
        let first_line = {
            let editor = self.editor.read(cx);
            let value = editor.value();
            !value[..editor.cursor().min(value.len())].contains('\n')
        };
        match self.editing {
            Some(block) if first_line => self.step(block, -1, Caret::End, window, cx),
            Some(_) => window.dispatch_action(Box::new(input::MoveUp), cx),
            None => {
                self.step_selection(-1, cx);
            }
        }
    }

    /// Down moves within a multi-line block first, then to the block below.
    fn on_next(&mut self, _: &NextBlock, window: &mut Window, cx: &mut Context<Self>) {
        if self.move_completion(1, cx) || self.move_slash(1, cx) {
            return;
        }
        let last_line = {
            let editor = self.editor.read(cx);
            let value = editor.value();
            !value[editor.cursor().min(value.len())..].contains('\n')
        };
        match self.editing {
            Some(block) if last_line => self.step(block, 1, Caret::Start, window, cx),
            Some(_) => window.dispatch_action(Box::new(input::MoveDown), cx),
            None => {
                self.step_selection(1, cx);
            }
        }
    }

    /// Backspace at the very start merges into the block above; anywhere else it edits text as usual.
    fn on_backspace(&mut self, _: &BackspaceBlock, window: &mut Window, cx: &mut Context<Self>) {
        let at_start = {
            let editor = self.editor.read(cx);
            editor.cursor() == 0 && editor.selected_range().is_empty()
        };
        let merged = match self.editing {
            Some(block) if at_start => self.merge_up(block, window, cx),
            _ => false,
        };
        if !merged {
            window.dispatch_action(Box::new(input::Backspace), cx);
        }
    }

    fn on_stop(&mut self, _: &StopEditing, window: &mut Window, cx: &mut Context<Self>) {
        if self.drop_points(cx)
            || self.stop_typing(window, cx)
            || self.dismiss_completion(cx)
            || self.dismiss_slash(cx)
            || self.close_diagram(cx)
            || self.close_image(cx)
            || self.stop_sketch(cx)
        {
            return;
        }
        if self.clear_selection(cx) {
            return;
        }
        // Outside a Block, Escape Closes the Find Bar Even When Its Boxes Lost Focus to a Click.
        if self.editing.is_none() && self.find.open {
            return self.close_find(window, cx);
        }
        if !self.commit_text(window, cx) {
            return cx.notify();
        }
        // Escape Leaves the Block Selected, Ready for Block Commands, as in Logseq.
        match self.editing {
            Some(block) => self.select(block, window, cx),
            None => {
                self.stop_editing();
                window.focus(&self.focus, cx);
            }
        }
        cx.notify();
    }

    /// Undo reverts unsaved typing first, then the Harmos history of committed edits.
    fn on_undo(&mut self, _: &UndoEdit, window: &mut Window, cx: &mut Context<Self>) {
        if self.typed_in_edit(cx) {
            window.dispatch_action(Box::new(input::Undo), cx);
        } else {
            self.history(true, window, cx);
        }
    }

    fn on_redo(&mut self, _: &RedoEdit, window: &mut Window, cx: &mut Context<Self>) {
        if self.typed_in_edit(cx) {
            window.dispatch_action(Box::new(input::Redo), cx);
        } else {
            self.history(false, window, cx);
        }
    }

    /// Ctrl+Shift+A: picks files to attach to the block being edited.
    fn on_attach(&mut self, _: &AttachToBlock, window: &mut Window, cx: &mut Context<Self>) {
        self.pick_files(FileKind::Any, window, cx);
    }

    /// Opens the file picker for the block being edited.
    pub(crate) fn pick_files(&mut self, kind: FileKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.editing else { return };
        let prompt = match kind {
            FileKind::Any => {
                self.commit_text(window, cx);
                "Attach Files"
            }
            FileKind::Audio => "Add Audio Files",
            FileKind::Video => "Add Video Files",
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(prompt.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            this.update_in(cx, |this, window, cx| this.attach_picks(block, &paths, kind, window, cx)).ok();
        })
        .detach();
    }

    /* --- Commands --- */

    /// Adds the files at `paths` to `block` in the background, in one undoable edit, and reports how many
    /// came in: at the caret when the block is being edited, else after its text. A block that takes no files in its
    /// text, such as code, gets them as blocks beside it.
    pub(crate) fn attach_paths(&mut self, block: NodeId, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        self.attach_picks(block, paths, FileKind::Any, window, cx);
    }

    /// Keeps matching files in picker order. The native picker has no type filter.
    fn attach_picks(&mut self, block: NodeId, paths: &[PathBuf], kind: FileKind, window: &mut Window, cx: &mut Context<Self>) {
        let prefix = match kind {
            FileKind::Any => "",
            FileKind::Audio => "audio/",
            FileKind::Video => "video/",
        };
        let mut skipped = false;
        let mut files = Vec::new();
        for path in paths.iter().filter(|path| path.is_file()) {
            if kind == FileKind::Any
                || path.file_name().is_some_and(|name| kastalia_runtime::mime(&name.to_string_lossy()).starts_with(prefix))
            {
                files.push(path.clone());
            } else {
                skipped = true;
            }
        }
        let hint = "Files of other types were skipped. Use File (/file) to add them.";
        if files.is_empty() {
            self.inform(if skipped {
                format!("No files were added. {hint}")
            } else {
                "Folders are not added; drop the files in them instead.".to_owned()
            });
            return cx.notify();
        }
        let added = files.len();
        let noun = if added == 1 { "file" } else { "files" };
        let mut message = format!("Added {added} {noun}.");
        if skipped {
            message.push(' ');
            message.push_str(hint);
        } else if files.len() < paths.len() {
            message.push_str(" Folders are not added.");
        }
        self.add_paths(block, files, message, window, cx);
    }

    /// Adds the image on the clipboard to `block` where the caret is; false when the clipboard holds
    /// none.
    pub(crate) fn paste_image(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let image = cx.read_from_clipboard().and_then(|item| {
            item.entries().iter().find_map(|entry| match entry {
                ClipboardEntry::Image(image) => Some((image.bytes.clone(), format!("{:?}", image.format).to_lowercase())),
                _ => None,
            })
        });
        let Some((bytes, extension)) = image else { return false };
        let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
        let now = time::OffsetDateTime::now_utc().to_offset(offset);
        let name = format!(
            "Pasted Image {}-{:02}-{:02} {:02}.{:02}.{:02}",
            now.year(),
            u8::from(now.month()),
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        );
        let (label, total) = (name.clone(), bytes.len() as u64);
        let store = move |blobs: &dyn kastalia_runtime::BlobStore, _: &crate::adding::Copying| {
            let (bytes, extension) = crate::clipboard::pasted_image(bytes, &extension)?;
            let stored = kastalia_runtime::store_bytes(blobs, &format!("{name}.{extension}"), &bytes);
            stored.map(|file| vec![file]).map_err(|error| format!("Cannot add the image: {error}"))
        };
        self.add_with(block, label, total, "Added the image.".to_owned(), store, window, cx);
        true
    }

    /// Opens a collapsed block, so files just added under it show.
    pub(crate) fn collapse_open(&mut self, block: NodeId) {
        let collapsed = self.workspace.read(|graph| graph.node(block).is_some_and(|node| node.collapsed));
        if collapsed {
            let result = self.workspace.apply(kastalia_domain::SetCollapsed { block, collapsed: false });
            self.report(result);
        }
    }

    /// Opens a file with the system's default app, under its own name. With no app registered for its
    /// type, it is saved to the Downloads folder instead.
    pub(crate) fn open_file(&mut self, file: &File, cx: &mut Context<Self>) {
        self.open_file_with(file, system::open, cx);
    }

    fn open_file_with(&mut self, file: &File, opener: impl FnOnce(&std::path::Path) -> Opening + Send + 'static, cx: &mut Context<Self>) {
        let (blobs, held) = (self.workspace.blob_store(), file.clone());
        // Copying a Large File Takes As Long As the Disk Does.
        let opening = cx.background_spawn(async move { kastalia_runtime::open_copy(blobs.as_ref(), &held).map(|path| opener(&path)) });
        let waiting = self.wait_for(file, "Opening", cx);
        let file = file.clone();
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |this, cx| {
                this.notice.take_if(|notice| Some(&*notice) == waiting.as_ref());
                match opened {
                    Ok(Opening::Done) => this.status = None,
                    Ok(Opening::NoApp) => return this.download_file(&file, cx),
                    Ok(Opening::Failed) => this.status = Some(format!("The system could not open {}.", file.name).into()),
                    Err(error) => {
                        this.status = Some(format!("Cannot open {}: {error}", file.name).into());
                        this.settle(vec![file.hash.clone()], cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Says that a file large enough to take a while is being worked on, and returns what it said.
    fn wait_for(&mut self, file: &File, doing: &str, cx: &mut Context<Self>) -> Option<SharedString> {
        const LARGE: u64 = 64 * 1024 * 1024;
        if file.size < LARGE {
            return None;
        }
        self.inform(format!("{doing} {}…", file.name));
        cx.notify();
        self.notice.clone()
    }

    /// Runs `opener` on `path` away from the main thread, then hands what it did to `then`. Windows
    /// dispatches window messages while it opens a file, so on the main thread, where a click holds the
    /// app, any timer that fires meanwhile would borrow the app twice and panic.
    pub(crate) fn open_path(
        path: PathBuf, opener: impl FnOnce(&std::path::Path) -> Opening + Send + 'static, cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Opening, &mut Context<Self>) + 'static,
    ) {
        let opening = cx.background_spawn(async move { opener(&path) });
        cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |this, cx| then(this, opened, cx)).ok();
        })
        .detach();
    }

    /// Copies an attached image to the clipboard, as PNG, for pasting into chats and documents.
    pub(crate) fn copy_file(&mut self, file: &File, cx: &mut Context<Self>) {
        let (blobs, hash, kind) = (self.workspace.blob_store(), file.hash.clone(), file.media_type().to_owned());
        let read = move || blobs.get(&hash).map(|bytes| (bytes, kind)).map_err(|error| error.to_string());
        self.copy_picture(format!("Copied {}.", file.name), read, cx);
    }

    /// Saves a file to the Downloads folder under its own name, numbered when the name is taken.
    pub(crate) fn download_file(&mut self, file: &File, cx: &mut Context<Self>) {
        let (blobs, file) = (self.workspace.blob_store(), file.clone());
        self.wait_for(&file, "Saving", cx);
        let (name, hash) = (file.name.clone(), file.hash.clone());
        let saving = cx.background_spawn(async move { kastalia_runtime::export_file(blobs.as_ref(), &file, &system::downloads()) });
        cx.spawn(async move |this, cx| {
            let saved = saving.await;
            this.update(cx, |this, cx| {
                match saved {
                    Ok(path) => this.inform(format!("Saved to {}.", path.display())),
                    Err(error) => {
                        this.status = Some(format!("Cannot download {name}: {error}").into());
                        this.settle(vec![hash], cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Detaches a file from `block`; its bytes stay in the blob store, so an undo brings it back.
    pub(crate) fn detach(&mut self, block: NodeId, file: FileId, cx: &mut Context<Self>) {
        let result = self.workspace.detach(block, file);
        self.report(result);
        cx.notify();
    }

    /// Shows how an edit went. While a failed write leaves edits only in memory, the status says so
    /// and stays until they are written, whatever later edits report.
    pub(crate) fn report<T>(&mut self, result: Result<T>) -> Option<T> {
        let saved = self.workspace.is_saved();
        if saved {
            self.unsaved_warned = false;
        }
        match result {
            Ok(value) => {
                if saved {
                    self.status = None;
                }
                Some(value)
            }
            Err(error) => {
                self.status = Some(
                    match saved {
                        true => error.to_string(),
                        false => format!("Not saved: {error}. Recent edits are kept in memory and saved with your next change."),
                    }
                    .into(),
                );
                None
            }
        }
    }

    /// Commits the edited block and writes any edits a failed write left in memory, before the
    /// window closes, the app quits or the graph changes. While they still cannot be written, the
    /// first attempt is refused with a warning; a second one goes ahead and drops them.
    pub(crate) fn ready_to_leave(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.stop_typing(window, cx);
        if !self.leave_adding() || !self.leave_backup() {
            cx.notify();
            return false;
        }
        let committed = self.commit_text(window, cx);
        let written = self.workspace.save_pending();
        if committed && written.is_ok() && self.workspace.is_saved() {
            return true;
        }
        if self.unsaved_warned {
            tracing::error!("leaving with edits that could not be saved");
            return true;
        }
        self.unsaved_warned = true;
        let reason = written.err().map_or_else(|| "the edited block could not be saved".to_owned(), |error| error.to_string());
        self.status = Some(format!("Not saved: {reason}. Fix the problem and try again, or try again to discard recent edits.").into());
        cx.notify();
        false
    }

    /// Whether the person typed since the edit began or was last committed.
    fn text_changed(&self, cx: &App) -> bool {
        self.editing.is_some() && self.editor.read(cx).value().as_ref() != self.editing_from
    }

    /// Whether the editor holds text typed in this edit, committed or not: Undo then belongs to the
    /// editor, and the graph's history takes over once the edit ends or is typed back to its start.
    fn typed_in_edit(&self, cx: &App) -> bool {
        self.text_changed(cx) || (self.editing.is_some() && self.editor.read(cx).value().as_ref() != self.editing_start)
    }

    /// Saves the edited block's text once typing pauses for [`AUTOSAVE_IDLE`]. Each change restarts
    /// the wait; leaving the block commits at once, as before.
    pub(crate) fn schedule_autosave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.editing else { return };
        self.autosave = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_IDLE).await;
            this.update_in(cx, |this, window, cx| {
                if this.editing == Some(block) {
                    this.autosave = None;
                    this.commit_text(window, cx);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Stores the editor's text into the block it edits, when the person changed it. Returns
    /// whether the text is safe: committed, unchanged, or its block gone.
    pub(crate) fn commit_text(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(block) = self.editing else { return true };
        if !self.text_changed(cx) {
            return true;
        }
        let content = self.editor.read(cx).value().to_string();
        // Gone, or Already Holding the Text, as After a Typed Task Marker Became the Status.
        if self.workspace.read(|graph| graph.node(block).is_none_or(|node| node.content == content)) {
            self.editing_from = content;
            return true;
        }
        let result = self.workspace.apply(EditBlock { block, content: content.clone() });
        let committed = self.report(result).is_some();
        if committed {
            let titles: Vec<String> = kastalia_domain::markup::references(&content)
                .into_iter()
                .filter(|reference| reference.kind == kastalia_domain::markup::ReferenceKind::Tag)
                .map(|reference| reference.title)
                .collect();
            self.adopt_tags(titles.iter().map(String::as_str));
            self.editing_from = content;
        }
        committed
    }

    /// Makes the pages `titles` tag into tags, as one undoable step; see `kastalia_domain::tag`.
    pub(crate) fn adopt_tags<'a>(&mut self, titles: impl IntoIterator<Item = &'a str>) -> bool {
        let workspace = &self.workspace;
        let Some(edit) = workspace.read(|graph| tag::adopt(graph, workspace.index(), titles)) else { return false };
        let result = self.workspace.apply(edit);
        self.report(result).is_some()
    }

    /// Converts the open graph to tags as their own kind: every page something tags becomes a tag,
    /// and `#` references to journal days become links. A backup is taken first when anything changes.
    pub(crate) fn adopt_all_tags(&mut self) {
        let titles: Vec<String> = self.workspace.index().tags().into_iter().map(|(title, _)| title).collect();
        let workspace = &self.workspace;
        let Some(edit) = workspace.read(|graph| tag::adopt(graph, workspace.index(), titles.iter().map(String::as_str))) else { return };
        if !self.backup_before_converting() {
            return;
        }
        let result = self.workspace.apply(edit);
        self.report(result);
    }

    /// Takes a backup of the open graph before tags are converted; false, with a problem shown, when
    /// it failed, so nothing is converted without one.
    fn backup_before_converting(&mut self) -> bool {
        if self.workspace.save_pending().is_err() {
            return false;
        }
        if let Some(path) = self.workspace.path().map(Path::to_path_buf)
            && let Err(error) = crate::backups::take_now(&path)
        {
            self.status = Some(format!("Tags were not converted: the backup before it failed: {error}").into());
            return false;
        }
        true
    }

    /// Whether the open graph can only be read: the What's New notes, or a graph shared as Viewer.
    pub(crate) fn read_only(&self) -> bool {
        self.reader || self.peers.read_only()
    }

    pub(crate) fn edit(&mut self, block: NodeId, caret: Caret, window: &mut Window, cx: &mut Context<Self>) {
        if self.reader {
            return;
        }
        if self.peers.read_only() {
            self.notice = Some("You can view this graph but not change it.".into());
            return cx.notify();
        }
        self.store_typing(cx);
        self.drawing.sketch = None;
        self.selection = None;
        if self.editing != Some(block) {
            self.commit_text(window, cx);
        }
        // Files Still Beside the Text Move Into It, Where the Caret Goes Around Them.
        let ready = self.workspace.inline_files(block);
        self.report(ready);
        let Some(content) = self.workspace.read(|graph| graph.node(block).map(|node| node.content.clone())) else { return };
        let mut offset = match caret {
            Caret::Start => 0,
            Caret::End => content.len(),
            Caret::At(offset) => offset.min(content.len()),
        };
        while !content.is_char_boundary(offset) {
            offset -= 1;
        }
        // A Place Inside a File Is the Place After It.
        if let Some((range, _)) = file_block::spans(&content).into_iter().find(|(range, _)| range.start < offset && offset < range.end) {
            offset = range.end;
        }
        if self.editing != Some(block) {
            self.stop_editing();
        }
        // Moving On From a Block in an Embed Stays There Only While the Embed Shows the Next Block.
        if let Some(host) = self.edit_host
            && !self.host_shows(host, block)
        {
            self.edit_host = None;
        }
        self.editing = Some(block);
        // The Keyboard Moves the View Along; a Press Is on a Block Already in Sight.
        if window.last_input_was_keyboard() {
            self.stream.reveal(block);
        }
        self.editing_from.clone_from(&content);
        self.editing_start.clone_from(&content);
        self.present_here();
        self.editor.update(cx, |editor, cx| {
            editor.set_value(content.clone(), window, cx);
            editor.set_selected_range(offset..offset, cx);
        });
        // The New Value Has No Marks Yet, Even When It Reads the Same as the Last.
        self.calls.marked.borrow_mut().clear();
        self.editor_changed(cx);
        // A Fence Is Edited in the Code Box; Focus Follows Once the Mouse Event Settles and the
        // Editor Is Rendered in the Block's Place.
        if self.start_coding(&content, offset, window, cx) {
            let code = self.code_box.editor.clone();
            window.defer(cx, move |window, cx| code.update(cx, |code, cx| code.focus(window, cx)));
        } else {
            let editor = self.editor.clone();
            window.defer(cx, move |window, cx| editor.update(cx, |editor, cx| editor.focus(window, cx)));
        }
        cx.notify();
    }

    /// Leaves the edited block without committing, dropping its preview.
    pub(crate) fn stop_editing(&mut self) {
        self.editing = None;
        self.edit_hidden = false;
        self.editing_from.clear();
        self.editing_start.clear();
        self.autosave = None;
        self.code_box.open = None;
        self.queries.suggest = None;
        self.diagram_preview = crate::fenced::DiagramPreview::default();
        self.slash.open = None;
        self.slash.dismissed = None;
        self.completion = crate::complete::CompletionList::default();
        self.calls = crate::calls::Calls::default();
    }

    /// Enter in a fence edited as text: a fence that is only its opening line, as typed, becomes an
    /// empty closed fence edited in the code box; any other fence stays whole and a new block starts
    /// below it.
    fn enter_from_fence(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.editor.read(cx).value().to_string();
        let opener = value.trim_end();
        let only_opener = !opener.contains('\n') && kastalia_domain::markup::fence(opener).is_some_and(|fence| !fence.closed);
        if let (true, Some(block)) = (only_opener, self.editing) {
            let header = opener.len() + 1;
            self.editor.update(cx, |editor, cx| editor.set_value(format!("{opener}\n\n```"), window, cx));
            self.commit_text(window, cx);
            self.edit(block, Caret::At(header), window, cx);
            return;
        }
        self.leave_fence(window, cx);
    }

    /// Ends the edited fence block where its text ends and starts a new block below it.
    pub(crate) fn leave_fence(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.editor.read(cx).value().trim_end().to_owned();
        let end = value.len();
        self.editor.update(cx, |editor, cx| {
            editor.set_value(value, window, cx);
            editor.set_selected_range(end..end, cx);
        });
        self.split(window, cx);
    }

    pub(crate) fn in_fence(&self, cx: &App) -> bool {
        kastalia_domain::markup::fence(&self.editor.read(cx).value()).is_some()
    }

    pub(crate) fn navigate(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        if route == Route::Graphs {
            self.adopt_graphs();
            self.look_over_graphs(window, cx);
        }
        if route != self.route {
            self.back.push(self.route);
            if self.back.len() > HISTORY {
                self.back.remove(0);
            }
            self.forward.clear();
        }
        self.show(route, window, cx);
    }

    /// Goes to the view before this one, passing over pages deleted since.
    pub(crate) fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(route) = self.back.pop() {
            if self.still_there(route) {
                self.forward.push(self.route);
                self.show(route, window, cx);
                return;
            }
        }
    }

    /// Goes again to the view left by going back.
    pub(crate) fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(route) = self.forward.pop() {
            if self.still_there(route) {
                self.back.push(self.route);
                self.show(route, window, cx);
                return;
            }
        }
    }

    /// Whether going back, or going forward again, leads to a view that is still there.
    pub(crate) fn can_travel(&self, back: bool) -> bool {
        let routes = if back { &self.back } else { &self.forward };
        routes.iter().any(|route| self.still_there(*route))
    }

    /// Ends the edit when the focus is no longer in the block, as when a dialog took it.
    pub(crate) fn end_left_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editing = self.editor.focus_handle(cx).is_focused(window) || self.code_box.focus.contains_focused(window, cx);
        if self.editing.is_some() && !editing && self.commit_text(window, cx) {
            self.stop_editing();
            cx.notify();
        }
    }

    fn still_there(&self, route: Route) -> bool {
        match route {
            Route::Page(page) | Route::Block(page) => self.workspace.read(|graph| graph.node(page).is_some()),
            Route::Builtin(page) => self.builtin_reader(page).is_some(),
            _ => true,
        }
    }

    /// Shows `route` without touching the back and forward history.
    pub(crate) fn show(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        self.notice = None;
        self.stop_editing();
        self.store_typing(cx);
        self.drawing.sketch = None;
        self.selection = None;
        if let Route::Page(page) = route {
            let title = self.workspace.read(|graph| graph.node(page).map(|_| graph.page_title(page)));
            if let Some(title) = &title {
                self.settings.visit(&self.graph_name, title);
                self.save_settings();
            }
            if self.route != route {
                self.sections.unlinked = false;
                self.collapse_on_open(page);
            }
            // A Page Something Tags, Such as One Made by Following a Tag, Is a Tag.
            if let Some(title) = title.filter(|title| !self.workspace.index().tagged(title).is_empty()) {
                self.adopt_tags([title.as_str()]);
            }
        }
        self.route = route;
        if route == Route::Graph {
            self.fill_graph_filter(window, cx);
        }
        self.graph_menu = false;
        self.present_here();
        let reader = match route {
            Route::Builtin(page) => self.builtin_reader(page),
            _ => None,
        };
        let focus = reader.map_or_else(|| self.focus.clone(), |reader| reader.read(cx).focus.clone());
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(crate) fn open(&mut self, page: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(Route::Page(page), window, cx);
    }

    /// Opens the page titled `title`, creating it when missing; `aside` opens it in the right sidebar.
    pub(crate) fn open_title(&mut self, title: &str, aside: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let result = self.workspace.page(title);
        if let Some(page) = self.report(result) {
            if aside {
                self.open_aside(page, cx);
            } else {
                self.open(page, window, cx);
            }
        }
    }

    pub(crate) fn open_aside(&mut self, page: NodeId, cx: &mut Context<Self>) {
        self.right.retain(|open| *open != page);
        self.right.insert(0, page);
        self.show_panel(Panel::Pages, cx);
    }

    pub(crate) fn open_today(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let result = self.workspace.today();
        if self.report(result).is_some() {
            self.navigate(Route::Journals, window, cx);
        }
    }

    pub(crate) fn toggle_favorite(&mut self, page: NodeId, cx: &mut Context<Self>) {
        let favorite = self.derived.favorites(&self.workspace).contains(&page);
        let value = (!favorite).then(|| Property {
            kind: PropertyKind::Checkbox,
            value: "true".into(),
        });
        let result = self.workspace.apply(SetProperty { node: page, key: FAVORITE.into(), value });
        self.report(result);
        cx.notify();
    }

    /// Sets a page's description, or removes it when `description` is blank.
    pub(crate) fn set_description(&mut self, page: NodeId, description: &str, cx: &mut Context<Self>) {
        let result = self.workspace.apply(metadata::set_description(page, description));
        self.report(result);
        cx.notify();
    }

    /// Takes `tag` off a page's or block's own tags.
    pub(crate) fn remove_tag(&mut self, node: NodeId, tag: &str, cx: &mut Context<Self>) {
        let key = metadata::tag_key(tag);
        let edit = self.workspace.read(|graph| {
            let node_tags =
                graph.node(node).map(|found| metadata::property_tags(found).map(|(member, _)| member.to_owned()).collect::<Vec<_>>())?;
            let kept: Vec<String> = node_tags.into_iter().filter(|member| *member != key).collect();
            // Keep Each Remaining Tag as Written.
            let written: Vec<String> = graph
                .node(node)
                .map(metadata::tags)
                .unwrap_or_default()
                .into_iter()
                .filter(|tag| kept.contains(&metadata::tag_key(tag)))
                .collect();
            metadata::set_tags(graph, node, &written)
        });
        if let Some(edit) = edit {
            let result = self.workspace.apply(edit);
            self.report(result);
        }
        cx.notify();
    }

    pub(crate) fn remove_property(&mut self, node: NodeId, key: String, cx: &mut Context<Self>) {
        let result = self.workspace.apply(SetProperty { node, key, value: None });
        self.report(result);
        cx.notify();
    }

    /// Enter: keeps the text before the caret and moves the rest into a new block below.
    fn split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.editing else { return };
        let Some((parent, index)) = self.workspace.read(|graph| graph.position(block)) else { return };
        let (value, cursor) = {
            let editor = self.editor.read(cx);
            (editor.value().to_string(), editor.cursor().min(editor.value().len()))
        };
        let (head, tail) = value.split_at(cursor);
        // A Block With Open Children Takes the New Block as Its First Child, as Outliners Do.
        let open_children = self.workspace.read(|graph| graph.node(block).is_some_and(|node| !node.children.is_empty() && !node.collapsed));
        // A Column or Cell of a Layout Grows Downwards: Enter Writes Inside It, Not a New Column Beside It.
        let cell =
            self.workspace.read(|graph| graph.node(parent).is_some_and(|node| kastalia_domain::markup::layout(&node.content).is_some()));
        let (parent, index) = match (open_children, cell) {
            (true, _) => (block, 0),
            (false, true) => (block, self.workspace.read(|graph| graph.node(block).map_or(0, |node| node.children.len()))),
            (false, false) => (parent, index + 1),
        };
        let next = self.workspace.allocate();
        let order = self.workspace.read(|graph| graph.order_at(parent, index, None));
        let result = self.workspace.apply(SplitBlock {
            block,
            head: head.to_owned(),
            next,
            parent,
            order,
            tail: tail.to_owned(),
        });
        if self.report(result).is_some() {
            self.edit(next, Caret::Start, window, cx);
        }
    }

    /// Tab: makes the block the last child of its previous sibling.
    pub(crate) fn indent(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.workspace.read(|graph| {
            let (parent, index) = graph.position(block)?;
            let previous = graph.node(parent)?.children.get(index.checked_sub(1)?).copied()?;
            let (len, collapsed) = graph.node(previous).map(|node| (node.children.len(), node.collapsed)).unwrap_or_default();
            Some((previous, collapsed, graph.order_at(previous, len, Some(block))))
        });
        let Some((previous, collapsed, order)) = target else { return };
        self.restructure(block, window, cx, |workspace| match collapsed {
            true => workspace.apply(NestBlock { block, parent: previous, order }),
            false => workspace.apply(MoveBlock { block, parent: previous, order }),
        });
    }

    /// Shift+Tab: moves the block out to follow its parent.
    pub(crate) fn outdent(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.workspace.read(|graph| {
            let (parent, _) = graph.position(block)?;
            let (grandparent, index) = graph.position(parent)?;
            if graph.node(parent).is_none_or(|node| node.kind == Kind::Page) {
                return None;
            }
            Some((grandparent, graph.order_at(grandparent, index + 1, Some(block))))
        });
        let Some((grandparent, order)) = target else { return };
        self.restructure(block, window, cx, |workspace| workspace.apply(MoveBlock { block, parent: grandparent, order }));
    }

    /// Alt+Shift+Up/Down: swaps the block with a sibling.
    pub(crate) fn reorder(&mut self, block: NodeId, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.workspace.read(|graph| {
            let (parent, index) = graph.position(block)?;
            let len = graph.node(parent).map_or(0, |node| node.children.len());
            let target = index.checked_add_signed(delta).filter(|target| *target < len)?;
            Some((parent, graph.order_at(parent, target, Some(block))))
        });
        let Some((parent, order)) = target else { return };
        self.restructure(block, window, cx, |workspace| workspace.apply(MoveBlock { block, parent, order }));
    }

    /// The blocks visible on the page that holds `block`, in outline order.
    fn neighbours(&self, block: NodeId) -> Vec<(NodeId, usize)> {
        self.workspace.read(|graph| graph.page_of(block).map(|page| graph.visible(page)).unwrap_or_default())
    }

    /// Backspace at the start, as in Logseq: an empty block above is deleted; otherwise the block's
    /// text joins the end of the block above, its children staying in sight, and the block goes. Above
    /// a block that is not text, such as a diagram, an empty block is deleted and the one
    /// above is selected, and a block with text stays as it is.
    fn merge_up(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let visible = self.neighbours(block);
        let Some(position) = visible.iter().position(|(id, _)| *id == block) else { return false };
        let Some(&(previous, _)) = position.checked_sub(1).and_then(|position| visible.get(position)) else { return false };
        let tail = self.editor.read(cx).value().to_string();
        let ready = self.workspace.inline_files(previous);
        self.report(ready);
        let (head, previous_empty, previous_text, own_children) = self.workspace.read(|graph| {
            let above = graph.node(previous);
            let head = above.map(|node| node.content.clone()).unwrap_or_default();
            let empty = above.is_some_and(|node| {
                node.content.trim().is_empty() && node.children.is_empty() && node.files.is_empty() && node.properties.is_empty()
            });
            let text = above.is_some_and(|node| node.kind == Kind::Block && crate::page::AtRest::of(&node.content).is_none());
            (head, empty, text, graph.node(block).is_some_and(|node| !node.children.is_empty()))
        });
        if previous_empty {
            self.restructure(block, window, cx, |workspace| workspace.apply(kastalia_domain::DeleteBlock { block: previous }));
            return true;
        }
        if !previous_text {
            if tail.trim().is_empty() && !own_children {
                self.stop_editing();
                let result = self.workspace.apply(kastalia_domain::DeleteBlock { block });
                if self.report(result).is_some() {
                    self.select(previous, window, cx);
                }
            }
            return true;
        }
        let caret = head.len();
        let join = self.workspace.read(|graph| kastalia_domain::outline::join(graph, block, previous, format!("{head}{tail}")));
        self.stop_editing();
        let result = join.map_err(Into::into).and_then(|join| self.workspace.apply(join));
        if self.report(result).is_some() {
            self.edit(previous, Caret::At(caret), window, cx);
        }
        true
    }

    /// Up/Down: moves editing to the neighbouring visible block on the same page.
    pub(crate) fn step(&mut self, block: NodeId, delta: isize, caret: Caret, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.neighbours(block);
        let target = visible
            .iter()
            .position(|(id, _)| *id == block)
            .and_then(|position| position.checked_add_signed(delta))
            .and_then(|position| visible.get(position));
        if let Some(&(target, _)) = target {
            self.edit(target, caret, window, cx);
        }
    }

    pub(crate) fn history(&mut self, undo: bool, window: &mut Window, cx: &mut Context<Self>) {
        // A Line or Arrow Drawn Point by Point Is No Edit Yet: Undo Takes Back Its Last Point.
        if self.placing() {
            if undo {
                self.remove_point(cx);
            }
            return;
        }
        self.stop_typing(window, cx);
        self.commit_text(window, cx);
        let result = if undo { self.workspace.undo() } else { self.workspace.redo() };
        self.report(result);
        self.reload_sketch();
        self.editing = self.editing.filter(|block| self.workspace.read(|graph| graph.node(*block).is_some()));
        if let Some(block) = self.editing {
            let caret = self.editor.read(cx).cursor();
            self.edit(block, Caret::At(caret), window, cx);
        }
        let workspace = &self.workspace;
        self.right.retain(|page| workspace.read(|graph| graph.node(*page).is_some()));
        if let Route::Page(page) = self.route
            && self.workspace.read(|graph| graph.node(page).is_none())
        {
            self.open_today(window, cx);
        }
        // A Zoomed Block Undone Away Shows the Page Seen Last Before It, or Today.
        if let Route::Block(block) = self.route
            && self.workspace.read(|graph| graph.node(block).is_none())
        {
            let page = self.back.iter().rev().find_map(|route| match route {
                Route::Page(page) if self.workspace.read(|graph| graph.node(*page).is_some()) => Some(*page),
                _ => None,
            });
            match page {
                Some(page) => self.show(Route::Page(page), window, cx),
                None => self.open_today(window, cx),
            }
        }
        cx.notify();
    }

    /// Commits pending text, runs a structural change and keeps editing the same block and caret.
    fn restructure(
        &mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>, change: impl FnOnce(&mut Workspace) -> Result<()>,
    ) {
        let caret = self.editor.read(cx).cursor();
        self.commit_text(window, cx);
        let result = change(&mut self.workspace);
        self.report(result);
        self.edit(block, Caret::At(caret), window, cx);
    }

    pub(crate) fn toggle(&mut self, block: NodeId, cx: &mut Context<Self>) {
        let collapsed = self.workspace.read(|graph| graph.node(block).is_some_and(|node| node.collapsed));
        let result = self.workspace.apply(SetCollapsed { block, collapsed: !collapsed });
        self.report(result);
        cx.notify();
    }

    /// Unfolds every folded block above `block`, as one undoable edit each, and scrolls to it.
    pub(crate) fn reveal(&mut self, block: NodeId, cx: &mut Context<Self>) {
        let folded: Vec<NodeId> = self.workspace.read(|graph| {
            let mut out = Vec::new();
            let mut current = graph.node(block).and_then(|node| node.parent);
            while let Some(id) = current {
                let Some(node) = graph.node(id) else { break };
                if node.kind == Kind::Block && node.collapsed {
                    out.push(id);
                }
                current = node.parent;
            }
            out
        });
        for ancestor in folded {
            let result = self.workspace.apply(SetCollapsed { block: ancestor, collapsed: false });
            self.report(result);
        }
        self.stream.reveal(block);
        cx.notify();
    }

    /// Adds an empty block after `block`, as its first child when its children are open, and edits it.
    pub(crate) fn insert_after(&mut self, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let Some((parent, index)) = self.workspace.read(|graph| graph.position(block)) else { return };
        let open_children = self.workspace.read(|graph| graph.node(block).is_some_and(|node| !node.children.is_empty() && !node.collapsed));
        let (parent, index) = if open_children { (block, 0) } else { (parent, index + 1) };
        let next = self.workspace.allocate();
        let order = self.workspace.read(|graph| graph.order_at(parent, index, None));
        let result = self.workspace.apply(InsertBlock {
            block: next,
            parent,
            order,
            content: String::new(),
        });
        if self.report(result).is_some() {
            self.edit(next, Caret::Start, window, cx);
        }
    }

    /// Adds an empty block at the end of `page` and edits it.
    pub(crate) fn append_block(&mut self, page: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let index = self.workspace.read(|graph| graph.node(page).map_or(0, |page| page.children.len()));
        let block = self.workspace.allocate();
        let order = self.workspace.read(|graph| graph.order_at(page, index, None));
        let result = self.workspace.apply(InsertBlock {
            block,
            parent: page,
            order,
            content: String::new(),
        });
        if self.report(result).is_some() {
            self.edit(block, Caret::Start, window, cx);
        }
    }
}

impl Focusable for Outliner {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Outliner {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        self.check_recording(cx);
        self.view_height = window.viewport_size().height.as_f32();
        // The Screen Bounds the Room, Not the Window, So Resizing It Does Not Draw Every Diagram Again.
        let screen = window.display(cx).map_or(window.viewport_size(), |display| display.bounds().size);
        let column = cx.global::<theme::ContentWidth>().0.map(|width| f32::from(width) * theme::zoom(cx));
        let width = column.map_or(screen.width.as_f32(), |column| column.min(screen.width.as_f32()));
        self.diagrams.set_view(window.scale_factor(), theme::zoom(cx), (width, screen.height.as_f32()));
        self.diagrams.release(window);
        if let Some(pressed) = self.pressed.take() {
            let render = pressed.elapsed();
            window.on_next_frame(move |_, _| report_response(render, pressed.elapsed()));
        }
        self.math.set_view(window.scale_factor(), theme::zoom(cx));
        self.math.release(window);
        self.snippets.set_view(window.scale_factor(), theme::zoom(cx));
        self.snippets.release(window);
        self.sync_fullscreen(window);
        self.drawing.inks.release(window);
        self.selected_now = self.selected().into_iter().collect();
        // A Drag Let Go Outside Any Block Leaves No Line Behind.
        if self.drop_target.is_some() && !cx.has_active_drag() {
            self.drop_target = None;
        }
        // A Locked Window Draws Only Its Lock Screen.
        if self.lock.locked {
            return self.render_lock(cx);
        }
        if self.reader {
            return self.render_reader(window, cx);
        }
        // The Focus Is Settled Once This Frame Is Drawn, so a Pane Closed in an Earlier One No Longer Counts.
        let pane = self.reading.open.is_some();
        self.pane_closed = std::mem::replace(&mut self.pane_shown, pane) && !pane;
        // While the Reader Has Focus, Block Selection and Vim Keys Stay With the Outline.
        let reading = self.reader_focused(window, cx);
        let root = div();
        let root = self.selection_actions(root, cx);
        let root = self.format_actions(root, cx);
        let root = self.vim_actions(root, cx);
        let context = match (self.selection.is_some() && !reading, self.vim_normal() && !reading) {
            (false, false) => OUTLINER,
            (true, false) => concat!("Outliner", " ", "selecting"),
            (false, true) => concat!("Outliner", " ", "vim_normal"),
            (true, true) => concat!("Outliner", " ", "selecting", " ", "vim_normal"),
        };
        let mut context = KeyContext::parse(context).unwrap_or_default();
        if self.has_text_box() {
            context.add("drawing_text");
        }
        let root = root.on_action(cx.listener(Self::on_insert_timestamp));
        root.relative()
            .flex()
            .flex_col()
            .size_full()
            .track_focus(&self.focus)
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.pressed = Some(Instant::now());
                this.note_activity();
            }))
            .capture_key_down(cx.listener(|this, _, _, _| {
                this.pressed = Some(Instant::now());
                this.note_activity();
            }))
            .key_context(context)
            .on_key_down(cx.listener(Self::sketch_key))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.resize_reader(event, cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.reading.resizing = None))
            .on_action(cx.listener(Self::on_indent))
            .on_action(cx.listener(Self::on_outdent))
            .on_action(cx.listener(Self::on_move_up))
            .on_action(cx.listener(Self::on_move_down))
            .on_action(cx.listener(Self::on_previous))
            .on_action(cx.listener(Self::on_next))
            .on_action(cx.listener(Self::on_backspace))
            .on_action(cx.listener(Self::on_stop))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_attach))
            .on_action(cx.listener(|this, _: &ImportLogseq, window, cx| this.import_logseq(window, cx)))
            .on_action(cx.listener(|this, _: &ImportMarkdown, window, cx| this.import_markdown(window, cx)))
            .on_action(cx.listener(|this, _: &BackUpGraph, window, cx| this.save_backup(window, cx)))
            .on_action(cx.listener(|this, _: &RestoreBackup, window, cx| this.restore_backup(window, cx)))
            .on_action(cx.listener(|this, _: &ShowBackups, _, cx| this.show_backups(cx)))
            .on_action(cx.listener(|this, _: &ExportPdf, window, cx| this.open_export(None, Format::Pdf, window, cx)))
            .on_action(cx.listener(|this, _: &ExportPdfA, window, cx| this.open_export(None, Format::PdfA, window, cx)))
            .on_action(cx.listener(|this, _: &crate::figure::ExportFigurePng, window, cx| {
                this.export_current_figure(crate::figure::FigureFormat::Png, window, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::figure::ExportFigureSvg, window, cx| {
                this.export_current_figure(crate::figure::FigureFormat::Svg, window, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::figure::ExportFigurePdf, window, cx| {
                this.export_current_figure(crate::figure::FigureFormat::Pdf, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ExportMarkdown, window, cx| this.open_export(None, Format::Markdown, window, cx)))
            .on_action(cx.listener(|this, _: &ExportGraphMarkdown, window, cx| {
                this.open_export(None, Format::Markdown, window, cx);
                this.export.pages = this.derived.pages(&this.workspace).iter().map(|row| row.id).collect();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ExportWebsite, window, cx| this.open_export(None, Format::Website, window, cx)))
            .on_action(cx.listener(|this, _: &NewGraph, window, cx| this.open_add_graph(AddMode::Create, window, cx)))
            .on_action(cx.listener(|this, _: &OpenGraph, window, cx| this.open_add_graph(AddMode::Open, window, cx)))
            .on_action(cx.listener(|this, _: &ConnectToServer, window, cx| this.open_add_graph(AddMode::Connect, window, cx)))
            .on_action(cx.listener(|this, _: &AddServer, window, cx| this.open_add_server(window, cx)))
            .on_action(cx.listener(|this, _: &RenameGraph, window, cx| {
                let name = this.graph_name.clone();
                this.open_rename_graph(&name, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PublishGraph, window, cx| {
                let name = this.graph_name.clone();
                this.open_publish(&name, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ManageGraphs, window, cx| this.navigate(Route::Graphs, window, cx)))
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                if this.ready_to_leave(window, cx) {
                    cx.quit();
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleRightSidebar, _, cx| this.toggle_right(cx)))
            .on_action(cx.listener(|this, _: &ShowPagesPanel, _, cx| this.show_panel(Panel::Pages, cx)))
            .on_action(cx.listener(|this, _: &ShowAgentEdits, _, cx| this.show_panel(Panel::AgentEdits, cx)))
            .on_action(cx.listener(|this, _: &ShowOutline, _, cx| this.show_panel(Panel::Outline, cx)))
            .on_action(cx.listener(|this, _: &ThemeSystem, window, cx| this.set_theme(Choice::System, window, cx)))
            .on_action(cx.listener(|this, _: &ThemeLight, window, cx| this.set_theme(Choice::Named("Light".into()), window, cx)))
            .on_action(cx.listener(|this, _: &ThemeDark, window, cx| this.set_theme(Choice::Named("Dark".into()), window, cx)))
            .on_action(cx.listener(|this, _: &NextTheme, window, cx| this.cycle_theme(window, cx)))
            .on_action(cx.listener(|this, _: &IncreaseTextSize, window, cx| this.set_zoom(theme::zoom(cx) + theme::ZOOM_STEP, window, cx)))
            .on_action(cx.listener(|this, _: &DecreaseTextSize, window, cx| this.set_zoom(theme::zoom(cx) - theme::ZOOM_STEP, window, cx)))
            .on_action(cx.listener(|this, _: &ResetTextSize, window, cx| this.set_zoom(1., window, cx)))
            .on_action(cx.listener(|this, _: &ToggleFullScreen, window, _| {
                // The Whiteboard's Own Full Screen Ends Here Too, So Leaving It Never Toggles Back.
                this.board_fullscreen = false;
                window.toggle_fullscreen();
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| this.open_search(window, cx)))
            .on_action(cx.listener(|_, _: &crate::palette::OpenCommandPalette, window, cx| {
                // A Closing Menu Gives the Focus Back First, So the Palette Can Return It There.
                cx.defer_in(window, |this, window, cx| this.open_palette(window, cx));
            }))
            .on_action(cx.listener(|this, _: &crate::welcome::ShowWelcome, window, cx| this.show_welcome(window, cx)))
            .on_action(cx.listener(|this, _: &crate::whats_new::ShowWhatsNew, window, cx| this.show_whats_new(window, cx)))
            .on_action(cx.listener(|this, _: &crate::zoom::ZoomIn, window, cx| this.zoom_in(window, cx)))
            .on_action(cx.listener(|this, _: &crate::restructure::TurnIntoPage, window, cx| this.turn_current_into_page(window, cx)))
            .on_action(cx.listener(|this, _: &crate::document::ToggleDocumentLayout, _, cx| this.toggle_current_document(cx)))
            .on_action(cx.listener(|this, _: &ToggleWideMode, _, cx| this.set_wide_mode(!this.settings.wide_mode, cx)))
            .on_action(
                cx.listener(|this, _: &crate::page_settings::OpenPageSettings, window, cx| this.open_current_page_settings(window, cx)),
            )
            .on_action(cx.listener(|this, _: &crate::unused::ShowUnusedFiles, window, cx| this.open_unused_files(window, cx)))
            .on_action(cx.listener(|this, _: &crate::sources::AddBibliographySource, window, cx| this.open_add_source(window, cx)))
            .on_action(cx.listener(|this, _: &crate::voice::TextToSpeech, window, cx| this.open_text_to_speech(window, cx)))
            .on_action(cx.listener(|this, _: &crate::voice::Translate, window, cx| this.open_translate(window, cx)))
            .on_action(cx.listener(|this, _: &crate::voice::FillMissingAudio, window, cx| this.fill_missing_audio(window, cx)))
            .on_action(cx.listener(|this, _: &crate::voice::SpeechToText, window, cx| this.open_speech_to_text(window, cx)))
            .on_action(cx.listener(|this, _: &crate::voice::Dictate, window, cx| this.open_dictate(window, cx)))
            .on_action(cx.listener(|this, _: &crate::typst_folder::OpenTypstFolder, _, cx| this.open_typst_folder(cx)))
            .on_action(cx.listener(|this, _: &crate::typst_folder::OpenUserTypstFolder, _, cx| this.open_user_typst_folder(cx)))
            .on_action(cx.listener(|this, _: &crate::zoom::ZoomOut, window, cx| this.zoom_out(window, cx)))
            .on_action(cx.listener(|this, _: &crate::zoom::CollapseBlock, window, cx| this.fold_current(true, window, cx)))
            .on_action(cx.listener(|this, _: &crate::zoom::ExpandBlock, window, cx| this.fold_current(false, window, cx)))
            .on_action(cx.listener(|this, _: &crate::zoom::CollapseAll, window, cx| this.fold_all(true, window, cx)))
            .on_action(cx.listener(|this, _: &crate::zoom::ExpandAll, window, cx| this.fold_all(false, window, cx)))
            .on_action(cx.listener(|this, _: &crate::find::Find, window, cx| this.open_find(false, window, cx)))
            .on_action(cx.listener(|this, _: &crate::find::FindAndReplace, window, cx| this.open_find(true, window, cx)))
            .on_action(cx.listener(|this, _: &crate::find::FindNext, window, cx| this.step_find(1, window, cx)))
            .on_action(cx.listener(|this, _: &crate::find::FindPrevious, window, cx| this.step_find(-1, window, cx)))
            .on_action(cx.listener(|this, _: &GoJournals, window, cx| this.navigate(Route::Journals, window, cx)))
            .on_action(cx.listener(|this, _: &GoPages, window, cx| this.navigate(Route::Pages, window, cx)))
            .on_action(cx.listener(|this, _: &GoTags, window, cx| this.navigate(Route::Tags, window, cx)))
            .on_action(cx.listener(|this, _: &GoProperties, window, cx| this.navigate(Route::Properties, window, cx)))
            .on_action(cx.listener(|this, _: &GoTasks, window, cx| this.navigate(Route::Tasks, window, cx)))
            .on_action(cx.listener(|this, _: &CycleTask, window, cx| this.cycle_task(window, cx)))
            .on_action(cx.listener(|this, _: &GoGraph, window, cx| this.navigate(Route::Graph, window, cx)))
            .on_action(cx.listener(|_, _: &About, window, cx| crate::dialog::about(window, cx)))
            .on_action(cx.listener(|_, _: &ShowShortcuts, window, cx| crate::shortcuts::open(window, cx)))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go_back(window, cx)))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| this.go_forward(window, cx)))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), cx.listener(|this, _, window, cx| this.go_back(window, cx)))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.go_forward(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CheckForUpdates, window, cx| this.open_updates(window, cx)))
            .on_action(cx.listener(|_, _: &OpenSettings, window, cx| {
                // A Closing Menu Gives the Focus Back First, So the Dialog Keeps It and Escape Closes It.
                let outliner = cx.entity().downgrade();
                window.defer(cx, move |window, cx| crate::settings_dialog::open(window, cx, outliner, None));
            }))
            .bg(palette.ground)
            .text_color(palette.ink)
            .font_family(theme::sans_family())
            .when_some(self.menu_bar.clone(), |root, bar| {
                let bar = div().flex_none().border_b_1().border_color(palette.rule).child(bar);
                root.child(bar.capture_any_mouse_down(cx.listener(|this, _, window, cx| this.leave_field_for_menu(window, cx))))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_sidebar(cx))
                    .child(self.render_main(window, cx))
                    .children(self.render_reader_pane(window, cx))
                    .when(self.settings.right_sidebar, |row| row.child(self.render_right(cx))),
            )
            .children(self.render_status())
            .children(self.render_whiteboard(cx))
            .children(self.render_diagram_board(cx))
            .children(self.render_image_board(cx))
            .children(self.render_search(cx))
            .children(self.render_palette(window, cx))
            .children(self.render_link_preview(cx))
            .children(self.render_call_docs(window.viewport_size().height, cx))
            .children(self.render_vim_badge())
            .into_any_element()
    }
}

/* === Public Functions === */

/// A 64-bit element key for a node; GPUI element ids take `u64`.
pub fn key(id: NodeId) -> u64 {
    (id.0 as u64) ^ ((id.0 >> 64) as u64)
}

/* === Private Functions === */

/// Logs how long a press took to start rendering and to reach the screen, as a warning when slow.
fn report_response(render: Duration, elapsed: Duration) {
    let ms = elapsed.as_secs_f64() * 1000.;
    let render_ms = render.as_secs_f64() * 1000.;
    if elapsed > SLOW_RESPONSE {
        tracing::warn!(ms, render_ms, "slow response to input");
    } else {
        tracing::debug!(ms, render_ms, "response to input");
    }
}

/* === Tests === */

#[cfg(test)]
pub(crate) mod tests {
    // Explicit Imports: GPUI's Glob Would Shadow the Built-In Test Attribute the Harness Expands To.
    use super::{Caret, Outliner, Route, UndoEdit, Workspace, key};
    use crate::slash::FileKind;
    use gpui_kit::base::Root;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::component::setting::SelectIndex;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{App, AppContext, Entity, TestAppContext, Window, WindowHandle, px, size};
    use kastalia_domain::file_block::{self, InlineFile};
    use kastalia_domain::{EditBlock, File, InsertBlock, NodeId};
    use kastalia_registry::{Auth, Remote};

    pub(crate) fn open(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<Outliner>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::keymap::bind(None, cx);
        });
        let mut content = None;
        let window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
            let workspace = Workspace::open_in_memory().unwrap();
            let view = cx.new(|cx| Outliner::new(workspace, "test".into(), None, window, cx));
            content = Some(view.clone());
            Root::new(view, window, cx)
        });
        (window, content.unwrap())
    }

    /// A keystroke with the platform's command modifier: Cmd on macOS, Ctrl elsewhere.
    pub(crate) fn secondary(key: &str) -> String {
        format!("{}-{key}", if cfg!(target_os = "macos") { "cmd" } else { "ctrl" })
    }

    pub(crate) fn act(window: WindowHandle<Root>, cx: &mut TestAppContext, action: impl FnOnce(&mut Window, &mut App)) {
        cx.update_window(window.into(), |_, window, cx| action(window, cx)).unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn new_graphs_get_their_own_folder_and_disconnecting_forgets_the_remote_and_its_sign_in(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let data = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| this.data_dir = data.path().to_owned());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Work", window, cx)));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.graph_name, "Work");
            assert_eq!(this.registry.get("work").unwrap().path, data.path().join("graphs").join("Work").join("graph.db"));
        });

        let remote = Remote {
            url: "https://sync.example".into(),
            account: "01a287f3".into(),
            auth: Auth::Token,
            name: "Dana".into(),
            ..Remote::default()
        };
        outliner.update(cx, |this, _| {
            let other = Remote {
                url: "https://second.example".into(),
                ..remote.clone()
            };
            this.registry.add_remote("Work", other.clone()).unwrap();
            this.registry.add_remote("Work", remote.clone()).unwrap();
            this.secrets.set(&other.secret_key("Work"), "other").unwrap();
            this.secrets.set(&remote.secret_key("Work"), "kst_secret").unwrap();
            assert!(!format!("{:?}", this.registry).contains("kst_secret"), "the secret stays out of the list");
            assert!(crate::connect::has_server_remote(this));
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.disconnect_remote("Work", &remote, window, cx)));
        let other = outliner.read_with(cx, |this, _| {
            let other = this.registry.get("Work").unwrap().remote().unwrap().clone();
            assert_eq!(other.url, "https://second.example");
            assert_eq!(this.secrets.get(&other.secret_key("Work")).as_deref(), Some("other"));
            assert_eq!(this.secrets.get(&remote.secret_key("Work")), None);
            assert!(crate::connect::has_server_remote(this));
            other
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.disconnect_remote("Work", &other, window, cx)));
        outliner.update(cx, |this, cx| {
            assert_eq!(this.registry.get("Work").unwrap().remote(), None, "disconnecting forgets the remote");
            assert_eq!(this.secrets.get(&other.secret_key("Work")), None, "and its sign-in");
            assert!(!crate::connect::has_server_remote(this), "so the graph stays local");
            this.forget_graph("Work", cx);
            assert!(this.registry.get("Work").is_some(), "the open graph cannot be removed");
        });
    }

    #[gpui_kit::test]
    fn switching_graphs_serves_the_new_graph_with_its_own_agent_approvals(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let data = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| {
            this.data_dir = data.path().to_owned();
            this.settings.agents.insert("Home".into(), ["agent:home".to_owned()].into());
            this.settings.agents.insert("Work".into(), ["agent:work".to_owned()].into());
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Home", window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Work", window, cx)));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.graph_name, "Work");
            assert_eq!(this.agents.approved(), &["agent:work".to_owned()].into(), "Work's approvals, not Home's");
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Home", window, cx)));
        outliner.update(cx, |this, cx| {
            assert_eq!(this.agents.approved(), &["agent:home".to_owned()].into());
            this.revoke_agent("agent:home", cx);
            assert_eq!(this.settings.agents.get("Work"), Some(&["agent:work".to_owned()].into()), "Work keeps its own");
            assert_eq!(this.settings.agents.get("Home"), None);
        });
    }

    #[gpui_kit::test]
    fn renaming_graphs_moves_closed_folders_and_keeps_what_the_open_graph_had(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let data = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| this.data_dir = data.path().to_owned());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Home", window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Work", window, cx)));
        outliner.update(cx, |this, cx| {
            this.settings.agents.insert("Work".into(), ["agent:work".to_owned()].into());
            assert_eq!(this.fallback_graph("Work").as_deref(), Some("Home"), "removing the open graph opens another first");

            assert!(this.rename_graph("Home", "Personal", cx));
            let personal = this.registry.get("Personal").unwrap();
            assert!(personal.path.ends_with("Personal/graph.db"), "a closed graph's folder follows its name: {}", personal.path.display());
            assert!(personal.path.exists());

            assert!(this.rename_graph("work", "Job", cx));
            assert_eq!(this.graph_name, "Job");
            assert_eq!(this.settings.graph.as_deref(), Some("Job"));
            assert_eq!(this.settings.agents.get("Job"), Some(&["agent:work".to_owned()].into()), "approved agents follow the name");
            assert!(this.registry.get("Job").unwrap().path.ends_with("Work/graph.db"), "the open graph keeps its folder");

            assert!(!this.rename_graph("Job", "personal", cx), "names stay unique");
            assert!(this.graph_form.error.is_some());
        });
    }

    #[gpui_kit::test]
    fn share_offers_a_server_for_local_graphs_and_waits_for_one_for_remote_graphs(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let data = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| this.data_dir = data.path().to_owned());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Team", window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open_share(window, cx)));
        cx.update_window(window.into(), |_, window, cx| assert!(window.has_active_dialog(cx))).unwrap();

        // Connect to Server Leads to the Graph's Remote Form
        act(window, cx, |window, cx| {
            window.close_dialog(cx);
            outliner.update(cx, |this, cx| {
                this.registry
                    .set_remote(
                        "Team",
                        Some(kastalia_registry::Remote {
                            url: "https://notes.example".into(),
                            account: "me".into(),
                            auth: Auth::Token,
                            name: String::new(),
                            ..kastalia_registry::Remote::default()
                        }),
                    )
                    .unwrap();
                this.open_share(window, cx);
            })
        });
        outliner.read_with(cx, |this, _| {
            let error = this.share.attempt.error.as_deref().unwrap_or_default();
            assert!(
                error.starts_with("This device is not connected to this graph's server"),
                "no token for the server, so nothing to ask: {error}"
            )
        });
    }

    #[gpui_kit::test]
    fn enter_publishes_instead_of_opening_the_server_list(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let data = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| this.data_dir = data.path().to_owned());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Team", window, cx)));
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                this.registry.sign_in(kastalia_registry::Server {
                    url: "https://notes.example".into(),
                    account: "me".into(),
                    ..kastalia_registry::Server::default()
                });
                this.open_publish("Team", window, cx);
            })
        });
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| {
            let error = this.server.error.as_deref().unwrap_or_default();
            assert!(error.starts_with("This device is not connected"), "Enter tried to publish: {error}")
        });
        act(window, cx, |window, cx| window.press("escape", cx));
        cx.update_window(window.into(), |_, window, cx| assert!(!window.has_active_dialog(cx), "Escape still closes it")).unwrap();
    }

    #[gpui_kit::test]
    fn spelling_languages_move_up_and_down_in_priority(cx: &mut TestAppContext) {
        let (_, outliner) = open(cx);
        let codes = |this: &Outliner| this.settings.spelling.languages.join(" ");
        outliner.update(cx, |this, cx| {
            this.settings.spelling.languages = ["en", "de-CH", "it"].map(str::to_owned).to_vec();
            this.move_spelling_language("it", true, cx);
            assert_eq!(codes(this), "en it de-CH");
            this.move_spelling_language("en", false, cx);
            assert_eq!(codes(this), "it en de-CH");
            this.move_spelling_language("it", true, cx);
            this.move_spelling_language("de-CH", false, cx);
            this.move_spelling_language("fr", true, cx);
            assert_eq!(codes(this), "it en de-CH", "the ends and unknown languages stay put");
        });
    }

    #[gpui_kit::test]
    fn appearance_steps_and_resets_page_width_and_wide_mode(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let config = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| this.config_dir = Some(config.path().to_owned()));
        let saved = || crate::settings::Settings::load(&config.path().join("settings.toml"));
        act(window, cx, |window, cx| window.press(&secondary(","), cx));
        act(window, cx, |window, cx| window.click("width-increase", cx));
        assert_eq!(saved().content_width, Some(1040));
        act(window, cx, |window, cx| window.click("width-decrease", cx));
        assert_eq!(saved().content_width, None);
        act(window, cx, |window, cx| window.click("width-decrease", cx));
        act(window, cx, |window, cx| window.click("wide-mode", cx));
        assert!(saved().wide_mode);
        assert_eq!(saved().content_width, Some(880));
        act(window, cx, |window, cx| window.click("reset-Wide Mode", cx));
        act(window, cx, |window, cx| window.click("reset-Content Width", cx));
        assert!(!saved().wide_mode);
        assert_eq!(saved().content_width, None);
    }

    #[gpui_kit::test]
    fn page_text_aligns_with_the_title_and_wide_mode_preserves_its_zoomed_width(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (today, block) = outliner.update(cx, |this, cx| {
            this.set_content_width(640, cx);
            this.set_vim(true, cx);
            let today = this.workspace.today().unwrap();
            (today, this.workspace.read(|graph| graph.node(today).unwrap().children[0]))
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(today, window, cx)));
        let text_width = |window: &Window| {
            let title = window.find("page-title").bounds();
            let row = window.find(("block", key(block))).bounds();
            assert_eq!(row.left() + px(crate::components::TEXT_OFFSET), title.left());
            row.right() - title.left()
        };
        act(window, cx, |window, _| assert_eq!(text_width(window), px(640.)));
        cx.simulate_keystrokes(window.into(), &secondary("="));
        // At 110% the two padding edges land on fractional pixels and round independently.
        act(window, cx, |window, _| assert!((f32::from(text_width(window)) - 704.).abs() <= 1.));
        cx.simulate_keystrokes(window.into(), &secondary("alt-w"));
        act(window, cx, |window, _| assert!(text_width(window) > px(704.)));
        outliner.read_with(cx, |this, _| {
            assert!(this.settings.wide_mode);
            assert!(crate::menu::Menus::standard(&this.settings).commands().iter().any(|(name, _, _)| name == "Wide Mode"));
        });
        cx.simulate_keystrokes(window.into(), "t w");
        act(window, cx, |window, _| assert!((f32::from(text_width(window)) - 704.).abs() <= 1.));
        outliner.read_with(cx, |this, _| {
            assert!(!this.settings.wide_mode);
            assert_eq!(this.settings.content_width, Some(640));
        });
    }

    #[gpui_kit::test]
    fn shipped_keybindings_load_and_zoom_steps_and_resets(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        cx.read(|cx| assert!(cx.global::<crate::keymap::Problems>().0.is_empty(), "{:?}", cx.global::<crate::keymap::Problems>().0));
        let zoom = [secondary("="), secondary("-"), secondary("0"), secondary("+")];
        cx.simulate_keystrokes(window.into(), &format!("{} {}", zoom[0], zoom[3]));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.settings.zoom, Some(120), "= and + both step up, saved in percent");
            assert!((crate::theme::zoom(cx) - 1.2).abs() < 1e-4);
            // The Whole UI Follows: Its Text Is Sized in Rems, and the Rem Carries the Zoom.
            let rem = gpui_kit::component::Theme::global(cx).font_size;
            assert!((f32::from(rem) - crate::theme::TEXT_SIZE * 1.2).abs() < 1e-3, "{rem:?}");
            assert!((f32::from(crate::theme::ui(13.).to_pixels(rem)) - 13. * 1.2).abs() < 1e-3);
        });
        cx.simulate_keystrokes(window.into(), &zoom[1]);
        outliner.read_with(cx, |this, _| assert_eq!(this.settings.zoom, Some(110)));
        cx.simulate_keystrokes(window.into(), &zoom[2]);
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.settings.zoom, None, "normal size is not written");
            assert!((crate::theme::zoom(cx) - 1.).abs() < 1e-4);
            assert_eq!(gpui_kit::component::Theme::global(cx).font_size, px(crate::theme::TEXT_SIZE));
        });
    }

    #[gpui_kit::test]
    fn add_graph_creates_in_a_chosen_place_and_opens_existing_ones(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let data = tempfile::tempdir().unwrap();
        outliner.update(cx, |this, _| this.data_dir = data.path().to_owned());
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::menu::NewGraph), cx));
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                assert_eq!(this.graph_form.location, data.path().join("graphs"), "new graphs default to the data folder");
                this.graph_form.location = data.path().join("elsewhere");
                this.graph_form.name.update(cx, |input, cx| input.set_value("Research", window, cx));
                this.create_from_dialog(window, cx);
            })
        });
        let created = data.path().join("elsewhere").join("Research").join("graph.db");
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.graph_name, "Research");
            assert_eq!(this.registry.get("Research").unwrap().path, created);
        });

        // Forget It, Then Open Its Folder Again
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.switch_graph("Other", window, cx)));
        outliner.update(cx, |this, cx| this.forget_graph("Research", cx));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.add_existing(created.parent().unwrap().to_owned(), window, cx)));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.graph_name, "Research", "a graph folder opens its graph.db: {:?}", this.graph_form.error);
            assert_eq!(crate::graphs::count(1, "graph", "graphs"), "1 graph");
        });
    }

    #[gpui_kit::test]
    fn a_long_graph_library_filters_by_name(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        outliner.update(cx, |this, _| {
            for index in 0..500 {
                this.registry.add(&format!("Graph {index}"), &std::path::PathBuf::from(format!("/graphs/{index}/graph.db"))).unwrap();
            }
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.navigate(Route::Graphs, window, cx)));
        cx.update_window(window.into(), |_, window, _| {
            assert!(window.try_find(("graph-open", 2usize)).is_some(), "the first rows are drawn");
            assert!(window.try_find(("graph-open", 400usize)).is_none(), "rows off screen are not built");
        })
        .unwrap();
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| this.graphs.filter.update(cx, |input, cx| input.set_value("graph 49", window, cx)));
        });
        outliner.read_with(cx, |this, cx| {
            let shown: Vec<String> = this.shown_graphs(cx).into_iter().map(|(_, graph)| graph.name).collect();
            // Every Word Must Appear: Graph 49, 149, 249, 349, 449 and 490 to 499.
            assert_eq!(shown.len(), 15, "{shown:?}");
            assert!(shown.iter().all(|name| name.contains("49")));
        });
    }

    #[gpui_kit::test]
    fn all_pages_lists_a_thousand_pages_and_filters_them(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        outliner.update(cx, |this, _| (0..1000).for_each(|index| _ = this.workspace.page(&format!("Page {index:04}")).unwrap()));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.navigate(Route::Pages, window, cx)));
        outliner.read_with(cx, |this, cx| assert_eq!(this.page_rows(cx).1.len(), 1001, "every page and today's journal"));
        // A Filter Narrows the Rows the List Is Built From.
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| this.page_list.filter.update(cx, |input, cx| input.set_value("Page 0999", window, cx)));
        });
        outliner.read_with(cx, |this, cx| assert_eq!(this.page_rows(cx).1.len(), 1));
    }

    #[gpui_kit::test]
    fn the_tasks_view_and_all_pages_filter_with_the_query_language(cx: &mut TestAppContext) {
        use kastalia_domain::task::Status;
        let (window, outliner) = open(cx);
        let (first, second) = outliner.update(cx, |this, _| {
            let notes = this.workspace.page("Notes").unwrap();
            let first = this.workspace.read(|graph| graph.node(notes).unwrap().children[0]);
            this.workspace
                .apply(EditBlock {
                    block: first,
                    content: "Ship the release #work".into(),
                })
                .unwrap();
            let second = this.workspace.allocate();
            let order = this.workspace.read(|graph| graph.order_at(notes, 1, None));
            this.workspace
                .apply(InsertBlock {
                    block: second,
                    parent: notes,
                    order,
                    content: "Water the plants".into(),
                })
                .unwrap();
            (first, second)
        });
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                this.set_task_status(first, Some(Status::Todo), window, cx);
                this.set_task_status(second, Some(Status::Todo), window, cx);
            })
        });
        let narrowed = |text: &'static str, cx: &mut TestAppContext| {
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| this.task_filter.update(cx, |input, cx| input.set_value(text, window, cx)))
            });
            outliner.read_with(cx, |this, cx| this.task_query(cx))
        };
        let (work, problem) = narrowed("#work", cx);
        assert_eq!(problem, None);
        assert_eq!(work.unwrap().into_iter().collect::<Vec<_>>(), [first]);
        let (plants, _) = narrowed("plants", cx);
        assert!(plants.unwrap().contains(&second));
        assert!(narrowed("status in (todo", cx).1.is_some(), "an unclosed list is an error");
        assert_eq!(narrowed("", cx).0, None);

        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.navigate(Route::Pages, window, cx)));
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| this.page_list.filter.update(cx, |input, cx| input.set_value("note", window, cx)));
        });
        outliner.read_with(cx, |this, cx| assert_eq!(this.page_rows(cx).1.len(), 1, "only Notes holds the word"));
    }

    #[gpui_kit::test]
    fn a_graph_list_that_cannot_be_saved_says_so(cx: &mut TestAppContext) {
        let (_, outliner) = open(cx);
        let blocked = tempfile::NamedTempFile::new().unwrap();
        outliner.update(cx, |this, cx| {
            // A File Where the Config Folder Should Be, So Nothing Can Be Written Under It.
            this.config_dir = Some(blocked.path().to_owned());
            this.registry.add("Work", std::path::Path::new("/graphs/work/graph.db")).unwrap();
            this.set_default_graph("Work", cx);
            let status = this.status.clone().unwrap_or_default();
            assert!(status.starts_with("Cannot save the graph list"), "{status}");
        });
    }

    #[gpui_kit::test]
    fn a_long_description_wraps_and_empty_references_stay_away(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let page = outliner.update(cx, |this, _| this.workspace.page("Reading").unwrap());
        let mut heights = Vec::new();
        for text in ["Short.".to_owned(), "A description longer than the page is wide. ".repeat(12)] {
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    this.set_description(page, &text, cx);
                    this.open(page, window, cx);
                })
            });
            act(window, cx, |window, _| heights.push(window.find("description-text").bounds().size.height));
        }
        assert!(heights[1] >= heights[0] * 2., "{heights:?}");
        // So Does a Long Title, With Its Buttons Under It; a Short One Has Them Beside It.
        let long = outliner.update(cx, |this, _| this.workspace.page(&"A Title Wider Than the Page ".repeat(4)).unwrap());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(long, window, cx)));
        act(window, cx, |window, _| {
            let (title, star) = (window.find("page-title").bounds(), window.find("favorite").bounds());
            assert!(title.size.height > px(80.) && title.right() < px(1200.) && star.top() >= title.bottom(), "{title:?} {star:?}");
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, _| assert!(window.find("favorite").bounds().left() > window.find("page-title").bounds().right()));
        // Nothing Links Here Yet, So Only the Unlinked Section Shows, Folded.
        let sections = |cx: &mut TestAppContext| {
            let mut shown = (false, false);
            act(window, cx, |window, _| shown = (window.try_find("linked").is_some(), window.try_find("unlinked").is_some()));
            shown
        };
        assert_eq!(sections(cx), (false, true));
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                let block = this.workspace.page("Aside").unwrap();
                let block = this.workspace.read(|graph| graph.node(block).unwrap().children[0]);
                this.workspace.apply(EditBlock { block, content: "See [[Reading]]".into() }).unwrap();
                this.open(page, window, cx);
            })
        });
        assert_eq!(sections(cx), (true, true));
    }

    #[gpui_kit::test]
    fn closing_a_side_pane_returns_the_focus_to_the_outline(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (page, aside, block) = outliner.update(cx, |this, _| {
            let (page, aside) = (this.workspace.page("Reading").unwrap(), this.workspace.page("Aside").unwrap());
            let block = this.workspace.read(|graph| graph.node(aside).unwrap().children[0]);
            (page, aside, block)
        });
        let file = |name: &str| kastalia_domain::File {
            name: name.into(),
            hash: name.into(),
            ..Default::default()
        };
        for name in ["paper.pdf", "book.epub"] {
            act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| this.open_reader(page, file(name), window, cx));
            });
            // The Find Row Opens From Its Button and Closes From Its Own.
            for (button, open) in [("reader-find", true), ("reader-find-close", false), ("reader-find", true), ("reader-find", false)] {
                act(window, cx, |window, cx| window.click(button, cx));
                act(window, cx, |window, _| assert_eq!(window.try_find("reader-find-next").is_some(), open, "{name} {button}"));
            }
            act(window, cx, |window, cx| window.click("reader-close", cx));
            outliner.read_with(cx, |this, _| assert!(this.reading.open.is_none(), "{name} closes"));
            act(window, cx, |window, cx| window.press("alt-1", cx));
            outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Journals, "shortcuts work after closing {name}"));
        }

        // A Block Edited in the Right Sidebar Is Saved and Left When a Shortcut Closes the Sidebar.
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                this.open(page, window, cx);
                this.open_aside(aside, cx);
                this.edit(block, Caret::End, window, cx);
            })
        });
        cx.simulate_input(window.into(), "Kept");
        act(window, cx, |window, cx| window.press("ctrl-alt-b", cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.editing, None);
            assert_eq!(this.workspace.read(|graph| graph.node(block).unwrap().content.clone()), "Kept");
        });
        act(window, cx, |window, cx| window.press("alt-1", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Journals));
    }

    #[gpui_kit::test]
    fn a_link_typed_with_its_brackets_has_no_brackets_left_over(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (page, block) = outliner.update(cx, |this, _| {
            let page = this.workspace.page("Typing").unwrap();
            (page, this.workspace.read(|graph| graph.node(page).unwrap().children[0]))
        });
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                this.open(page, window, cx);
                this.edit(block, Caret::End, window, cx);
            })
        });
        for typed in "See [[Beta]] and #[[Two Words]] now".chars() {
            cx.simulate_input(window.into(), &typed.to_string());
        }
        outliner.read_with(cx, |this, cx| assert_eq!(this.editor.read(cx).value().to_string(), "See [[Beta]] and #tag(\"Two Words\") now"));
    }

    #[gpui_kit::test]
    fn back_and_forward_retrace_the_views_and_skip_deleted_pages(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        act(window, cx, |window, cx| window.press("alt-2", cx));
        act(window, cx, |window, cx| window.press("alt-3", cx));
        let page = outliner.update(cx, |this, _| this.workspace.page("Gone").unwrap());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| window.press("alt-6", cx));
        act(window, cx, |window, cx| window.press("alt-left", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Page(page)));
        act(window, cx, |window, cx| window.press("alt-left", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Tags));
        act(window, cx, |window, cx| window.click("go-forward", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Page(page), "the forward arrow retraces the step back"));
        act(window, cx, |window, cx| window.click("go-back", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Tags, "the back arrow left of the title goes back"));
        act(window, cx, |window, cx| window.press("alt-right", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Page(page), "forward retraces the step back"));
        act(window, cx, |window, cx| window.press("alt-1", cx));
        outliner.update(cx, |this, _| this.workspace.apply(kastalia_domain::DeletePage { page }).unwrap());
        act(window, cx, |window, cx| window.press("alt-left", cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.route, Route::Tags, "a deleted page is passed over");
            assert!(this.forward.is_empty() || this.forward == [Route::Journals]);
        });
        act(window, cx, |window, cx| window.press(&secondary("/"), cx));
        act(window, cx, |window, cx| {
            use gpui_kit::component::WindowExt as _;
            assert!(window.has_active_dialog(cx), "the shortcuts sheet opens");
        });
    }

    #[gpui_kit::test]
    fn tags_are_their_own_kind_listed_apart_from_links(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (rust, note) = outliner.update(cx, |this, _| {
            let rust = this.workspace.page("Rust").unwrap();
            let today = this.workspace.today().unwrap();
            let note = this.workspace.read(|graph| graph.node(today).unwrap().children[0]);
            (rust, note)
        });
        act(window, cx, |window, cx| window.click(("block", key(note)), cx));
        act(window, cx, |window, cx| window.input("learn #rust", cx));
        // The First Escape Closes the Tag List, the Second Stops Editing.
        act(window, cx, |window, cx| window.press("escape", cx));
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| {
            assert!(
                this.workspace.read(|graph| kastalia_domain::tag::is_tag(graph.node(rust).unwrap())),
                "a page used as a tag becomes a tag"
            );
            assert!(this.derived.linked(&this.workspace, rust).is_empty(), "a tag is not a link");
            assert_eq!(this.derived.tagging(&this.workspace, rust).1.len(), 1, "the block is listed as tagged");
        });
    }

    #[gpui_kit::test]
    fn menu_commands_reach_the_outliner(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        outliner.update(cx, |this, _| assert!(this.menu_bar.is_some() || cfg!(target_os = "macos"), "the menu bar is shown"));
        act(window, cx, |window, cx| window.press("alt-2", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Pages, "Go > Pages has its shortcut"));
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::menu::ThemeDark), cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.settings.theme, crate::settings::Choice::Named("Dark".into()));
            assert!(this.palette.dark, "View > Theme > Dark applies at once");
        });
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::menu::About), cx));
        act(window, cx, |window, cx| {
            use gpui_kit::component::WindowExt as _;
            assert!(window.has_active_dialog(cx), "Help > About opens a dialog");
            window.press("escape", cx);
        });
        act(window, cx, |window, cx| {
            use gpui_kit::component::WindowExt as _;
            assert!(!window.has_active_dialog(cx), "Escape closes it");
            window.press(&secondary(","), cx);
        });
        act(window, cx, |window, cx| {
            use gpui_kit::component::WindowExt as _;
            assert!(window.has_active_dialog(cx), "Ctrl+, or Cmd+, opens Settings");
        });
        outliner.read_with(cx, |this, cx| {
            assert!(this.settings.hidden.is_empty(), "opening Settings changes nothing: {:?}", this.settings.hidden);
            assert_eq!(this.settings_state.read(cx).selected_index().page_ix, 0, "Settings opens on Appearance");
        });
        let state = outliner.read_with(cx, |this, _| this.settings_state.clone());
        for page_ix in 0..8 {
            state.update(cx, |state, cx| state.set_selected_index(SelectIndex { page_ix, group_ix: None }, cx));
            act(window, cx, |window, cx| {
                use gpui_kit::component::WindowExt as _;
                window.refresh();
                assert!(window.has_active_dialog(cx), "settings page {page_ix} draws inside the open dialog");
            });
        }
        act(window, cx, |window, cx| window.press("escape", cx));
        act(window, cx, |window, cx| window.press(&secondary(","), cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.settings_state.read(cx).selected_index().page_ix, 7, "Settings reopens on the page it was left on");
        });
        act(window, cx, |window, cx| state.update(cx, |state, cx| state.set_query("template", window, cx)));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.settings_state.read(cx).selected_index().page_ix, 5, "searching for template shows Typst");
        });
        act(window, cx, |window, cx| state.update(cx, |state, cx| state.set_query("", window, cx)));
    }

    #[cfg(not(target_os = "macos"))]
    #[gpui_kit::test]
    fn settings_opens_from_the_file_menu_while_a_block_is_edited(cx: &mut TestAppContext) {
        use gpui_kit::component::WindowExt as _;
        use gpui_kit::test::TestEventExt as _;
        let (window, outliner) = open(cx);
        // Only an Active Window Tells a Field That It Lost the Focus.
        act(window, cx, |window, _| window.activate_window());
        let first = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));
        act(window, cx, |window, cx| window.input("kept", cx));
        // The File Menu Opens at the Window's Top Left Corner, on the Press.
        let file = gpui_kit::point(px(16.), px(12.));
        act(window, cx, |window, cx| window.pointer_down(file, gpui_kit::MouseButton::Left, cx));
        act(window, cx, |window, cx| window.pointer_up(file, gpui_kit::MouseButton::Left, cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.editing, None, "opening a menu ends the edit");
            assert_eq!(this.workspace.read(|graph| graph.node(first).unwrap().content.clone()), "kept");
        });
        // Settings… Is the Ninth Item, Separators Counted.
        act(window, cx, |window, cx| window.within("popup-menu").click(8usize, cx));
        act(window, cx, |window, cx| {
            assert!(window.has_active_dialog(cx), "File > Settings… opens Settings");
            window.press("escape", cx);
        });
        act(window, cx, |window, cx| assert!(!window.has_active_dialog(cx), "Escape closes it"));
    }

    #[gpui_kit::test]
    fn typing_splitting_indenting_and_undo(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (today, first) = outliner.update(cx, |this, _| {
            assert_eq!(this.route, Route::Journals, "the journals open first");
            let today = this.workspace.today().unwrap();
            (today, this.workspace.read(|graph| graph.node(today).unwrap().children[0]))
        });

        // Click the Empty Journal Block, Type Markup, Split and Indent
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.editing, Some(first), "a click starts editing"));
        act(window, cx, |window, cx| window.input("Learn *Rust* with [[Ownership]]", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| assert_ne!(this.editing, Some(first), "enter edits a new block: {:?}", this.status));
        act(window, cx, |window, cx| window.input("borrowing #rust", cx));
        act(window, cx, |window, cx| window.press("tab", cx));
        act(window, cx, |window, cx| window.press("escape", cx));
        let second = outliner.read_with(cx, |this, _| {
            let graph = this.workspace.read(kastalia_domain::Graph::clone);
            assert_eq!(this.editing, None, "escape stops editing");
            assert_eq!(graph.node(first).unwrap().content, "Learn *Rust* with [[Ownership]]");
            let second = graph.node(first).unwrap().children[0];
            assert_eq!(graph.node(second).unwrap().content, "borrowing #rust");
            assert_eq!(graph.visible(today), vec![(first, 0), (second, 1)]);
            second
        });

        // Undo Takes Back the Indent, Then the Text of the New Block
        act(window, cx, |window, cx| window.press(&secondary("z"), cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.workspace.read(|graph| graph.visible(today)), vec![(first, 0), (second, 0)], "undo outdents");
        });

        // Then the New Block's Text, Then the Whole Split in One Step
        act(window, cx, |window, cx| window.press(&secondary("z"), cx));
        act(window, cx, |window, cx| window.press(&secondary("z"), cx));
        outliner.read_with(cx, |this, _| {
            let graph = this.workspace.read(kastalia_domain::Graph::clone);
            assert!(graph.node(second).is_none(), "one undo removes the block enter made");
            assert_eq!(graph.node(first).unwrap().content, "", "and gives back the text before enter");
        });
    }

    #[gpui_kit::test]
    fn leaving_an_untouched_edit_keeps_a_change_made_meanwhile(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));
        // An Agent Writes the Block While It Is Open Here; Nothing Was Typed, So Escape Keeps It.
        outliner.update(cx, |this, _| {
            this.workspace
                .apply(EditBlock {
                    block: first,
                    content: "from an agent".into(),
                })
                .unwrap()
        });
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.editing, None);
            assert_eq!(this.workspace.read(|graph| graph.node(first).unwrap().content.clone()), "from an agent");
        });

        // Typed Text Still Wins.
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));
        act(window, cx, |window, cx| window.input(" and me", cx));
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.workspace.read(|graph| graph.node(first).unwrap().content.clone()), "from an agent and me");
        });
    }

    #[gpui_kit::test]
    fn templates_are_made_from_the_palette_and_inserted_as_one_undo(cx: &mut TestAppContext) {
        use kastalia_domain::template::TEMPLATE;
        let (window, outliner) = open(cx);
        // A Templates Page With a Meeting Block Whose Child Holds a Variable, and an Empty Block on Today.
        let (today, first, template, page) = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            let first = this.workspace.read(|graph| graph.node(today).unwrap().children[0]);
            let page = this.workspace.page("Templates").unwrap();
            let template = this.workspace.read(|graph| graph.node(page).unwrap().children[0]);
            let child = this.workspace.allocate();
            let order = this.workspace.read(|graph| graph.order_at(template, 0, None));
            this.workspace
                .apply(InsertBlock {
                    block: child,
                    parent: template,
                    order,
                    content: "Notes for #page.title".into(),
                })
                .unwrap();
            (today, first, template, page)
        });

        // `/make-template` Opens the Naming Dialog With the Block's First Line; Enter Names It.
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| window.click(("block", key(template)), cx));
        act(window, cx, |window, cx| window.input("/make-tem", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.template_form.target, Some(template));
            assert_eq!(this.template_form.name.read(cx).value().as_ref(), "");
        });
        act(window, cx, |window, cx| {
            let input = outliner.read(cx).template_form.name.clone();
            input.update(cx, |input, cx| input.set_value("Meeting", window, cx));
        });
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| {
            let named = this.workspace.read(|graph| graph.node(template).unwrap().properties.get(TEMPLATE).map(|name| name.value.clone()));
            assert_eq!(named.as_deref(), Some("Meeting"));
            assert_eq!(this.workspace.read(|graph| graph.node(template).unwrap().content.clone()), "", "the command leaves no text");
        });

        // Typing the Template's Name in an Empty Block Inserts Its Children There.
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open_today(window, cx)));
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));
        act(window, cx, |window, cx| window.input("/meet", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        let title = outliner.read_with(cx, |this, cx| {
            let title = this.workspace.read(|graph| graph.node(today).unwrap().name.clone());
            assert_eq!(this.editing, Some(first));
            assert_eq!(this.editor.read(cx).value().to_string(), format!("Notes for [[{title}]]"));
            title
        });
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.workspace.read(|graph| graph.node(first).unwrap().content.clone()), format!("Notes for [[{title}]]"));
            assert!(this.workspace.read(|graph| graph.tasks().is_empty()));
        });
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.workspace.read(|graph| graph.node(first).unwrap().content.clone()), "", "one undo takes the template back");
        });
    }

    #[gpui_kit::test]
    fn typed_links_and_tags_complete_from_page_titles(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, _| {
            this.workspace.page("Odyssey").unwrap();
            let notes = this.workspace.page("Notes").unwrap();
            let note = this.workspace.read(|graph| graph.node(notes).unwrap().children[0]);
            this.workspace
                .apply(EditBlock {
                    block: note,
                    content: "filed #tag(\"Big Project\")".into(),
                })
                .unwrap();
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));
        act(window, cx, |window, cx| window.input("read [[ody", cx));
        outliner.read_with(cx, |this, _| {
            let open = this.completion.open.as_ref().expect("[[ opens the list");
            assert_eq!(open.items[0].title(), "Odyssey");
        });
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, cx| {
            assert!(this.completion.open.is_none());
            assert_eq!(this.editing, Some(first), "Enter picks the title rather than splitting the block");
            assert_eq!(this.editor.read(cx).value().as_ref(), "read [[Odyssey]]");
        });

        // A Tag of Two Words Is Written With the Tag Function; Escape Leaves the Text as Typed
        act(window, cx, |window, cx| window.input(" #big", cx));
        act(window, cx, |window, cx| window.press("tab", cx));
        outliner.read_with(cx, |this, cx| assert_eq!(this.editor.read(cx).value().as_ref(), "read [[Odyssey]] #tag(\"Big Project\")"));
        act(window, cx, |window, cx| window.input(" #od", cx));
        outliner.read_with(cx, |this, _| {
            let open = this.completion.open.as_ref().expect("a tag nothing uses yet is offered as new");
            assert!(
                matches!(open.items.as_slice(), [crate::complete::Item::New(title)] if title == "od"),
                "# lists tags in use, not pages such as Odyssey: {:?}",
                open.items
            );
        });
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, cx| {
            assert!(this.completion.open.is_none());
            assert_eq!(this.editing, Some(first), "Escape closes the list before it stops editing");
            assert_eq!(this.editor.read(cx).value().as_ref(), "read [[Odyssey]] #tag(\"Big Project\") #od");
        });

        // Typing [[ Closes It, and a Title No Page Has Is Offered as a New Page That the Pick Creates.
        act(window, cx, |window, cx| window.input(" and [[", cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editor.read(cx).value().as_ref(), "read [[Odyssey]] #tag(\"Big Project\") #od and [[]]")
        });
        act(window, cx, |window, cx| window.input("Anoth", cx));
        outliner.read_with(cx, |this, _| {
            let open = this.completion.open.as_ref().expect("a title nothing has still opens the list");
            assert!(matches!(open.items.as_slice(), [crate::complete::Item::New(title)] if title == "Anoth"));
        });
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editor.read(cx).value().as_ref(), "read [[Odyssey]] #tag(\"Big Project\") #od and [[Anoth]]");
            assert!(this.workspace.read(|graph| graph.find_page("Anoth").is_some()), "picking New Page creates it");
        });
        act(window, cx, |window, cx| window.input(" #fresh", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, cx| {
            assert!(this.editor.read(cx).value().ends_with("#fresh"));
            assert!(this.workspace.read(|graph| graph.find_page("fresh").is_none()), "a new tag makes no page");
        });
    }

    #[gpui_kit::test]
    fn the_outline_panel_lists_headings_and_goes_to_one(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (notes, first) = outliner.update(cx, |this, _| {
            let notes = this.workspace.page("Notes").unwrap();
            let first = this.workspace.read(|graph| graph.node(notes).unwrap().children[0]);
            this.workspace.apply(EditBlock { block: first, content: "== Plans".into() }).unwrap();
            (notes, first)
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(notes, window, cx)));
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::menu::ShowOutline), cx));
        outliner.read_with(cx, |this, _| {
            assert!(
                this.settings.right_sidebar && this.settings.panel == crate::settings::Panel::Outline,
                "View > Panels > Outline opens it"
            );
            let headings = this.workspace.read(|graph| kastalia_domain::toc::headings(graph, notes));
            assert_eq!(headings.iter().map(|heading| heading.text.as_str()).collect::<Vec<_>>(), ["Plans"]);
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.go_to_heading(notes, first, window, cx)));
        outliner.read_with(cx, |this, _| assert_eq!(this.editing, Some(first), "a heading's row puts the caret in it"));
    }

    #[gpui_kit::test]
    fn the_task_reminder_shows_once_a_day_from_its_hour(cx: &mut TestAppContext) {
        let (_window, outliner) = open(cx);
        outliner.update(cx, |this, _| {
            let notes = this.workspace.page("Notes").unwrap();
            let first = this.workspace.read(|graph| graph.node(notes).unwrap().children[0]);
            this.workspace
                .apply(EditBlock {
                    block: first,
                    content: "Send the draft".into(),
                })
                .unwrap();
            let status = this
                .workspace
                .read(|graph| {
                    kastalia_domain::task::set_status(
                        graph,
                        first,
                        Some(kastalia_domain::task::Status::Todo),
                        0,
                        "local",
                        NodeId(9),
                        "2026-12-20",
                    )
                })
                .unwrap();
            this.workspace.apply(status).unwrap();
            this.workspace.apply(kastalia_domain::task::set_date(first, kastalia_domain::task::DEADLINE, Some("2026-12-19"))).unwrap();
        });
        outliner.update(cx, |this, cx| {
            assert!(this.remind("2026-12-20", 8, cx).is_empty(), "nothing before the reminder's hour");
            let due = this.remind("2026-12-20", 9, cx);
            assert_eq!(due.len(), 1);
            assert!(due[0].overdue && due[0].text == "Send the draft");
            assert!(this.remind("2026-12-20", 15, cx).is_empty(), "once a day");
            assert_eq!(this.remind("2026-12-21", 9, cx).len(), 1, "and again the next day");
            this.set_reminders(false, cx);
            assert!(this.remind("2026-12-22", 9, cx).is_empty(), "off means off");
        });
    }

    #[gpui_kit::test]
    fn a_block_turns_into_a_page_and_pages_merge_in_one_undo_each(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (notes, first, child) = outliner.update(cx, |this, _| {
            let notes = this.workspace.page("Notes").unwrap();
            let first = this.workspace.read(|graph| graph.node(notes).unwrap().children[0]);
            this.workspace
                .apply(EditBlock {
                    block: first,
                    content: "Trip to Rome".into(),
                })
                .unwrap();
            let child = this.workspace.allocate();
            let order = this.workspace.read(|graph| graph.order_at(first, 0, None));
            this.workspace
                .apply(InsertBlock {
                    block: child,
                    parent: first,
                    order,
                    content: "book flights".into(),
                })
                .unwrap();
            (notes, first, child)
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.turn_into_page(first, window, cx)));
        let rome = outliner.read_with(cx, |this, _| {
            let rome = this.workspace.index().find_page("Trip to Rome").expect("the block's text names the new page");
            this.workspace.read(|graph| {
                assert_eq!(graph.node(first).unwrap().content, "[[Trip to Rome]]");
                assert_eq!(graph.node(rome).unwrap().children, [child], "the children move to the page");
            });
            rome
        });
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::app::UndoEdit), cx));
        outliner.read_with(cx, |this, _| {
            assert!(this.workspace.index().find_page("Trip to Rome").is_none(), "one undo takes it back");
            assert_eq!(this.workspace.read(|graph| graph.node(first).unwrap().children.clone()), [child]);
        });
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::app::RedoEdit), cx));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.merge_page(rome, "Notes", window, cx)));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.workspace.index().find_page("Trip to Rome"), Some(notes), "the merged title is now an alias");
            assert!(this.workspace.read(|graph| graph.node(notes).unwrap().children.contains(&child)));
        });
    }

    #[gpui_kit::test]
    fn unused_files_list_deleted_files_restore_and_purge(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (block, hash) = outliner.update(cx, |this, _| {
            let notes = this.workspace.page("Notes").unwrap();
            let blocks = this.workspace.add_files(notes, &[("scan.png".into(), b"not really a png".to_vec())]).unwrap();
            let hash = this.workspace.read(|graph| file_block::file_of(graph.node(blocks[0]).unwrap()).unwrap().hash);
            this.workspace.apply(kastalia_domain::DeleteBlock { block: blocks[0] }).unwrap();
            (blocks[0], hash)
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open_unused_files(window, cx)));
        let entry = outliner.read_with(cx, |this, _| {
            let unused = this.unused_files();
            assert_eq!(unused.len(), 1);
            assert_eq!((unused[0].file.name.as_str(), unused[0].page.as_deref()), ("scan.png", Some("Notes")));
            unused[0].clone()
        });
        outliner.update(cx, |this, cx| this.restore_unused(&entry, cx));
        outliner.read_with(cx, |this, _| {
            assert!(this.workspace.read(|graph| graph.node(block).is_some()), "Restore brings the block back");
            assert!(this.unused_files().is_empty());
        });
        outliner.update(cx, |this, cx| {
            this.workspace.apply(kastalia_domain::DeleteBlock { block }).unwrap();
            this.purge_unused(cx);
            assert!(!this.workspace.blobs().has(&hash).unwrap(), "Delete All Permanently frees the bytes");
        });
    }

    #[gpui_kit::test]
    fn empty_past_journals_go_and_pages_open_folded_when_asked(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (empty, written, notes, first) = outliner.update(cx, |this, _| {
            let today = kastalia_runtime::journal::today();
            let empty = this.workspace.journal(today - time::Duration::days(5)).unwrap();
            let written = this.workspace.journal(today - time::Duration::days(6)).unwrap();
            let block = this.workspace.read(|graph| graph.node(written).unwrap().children[0]);
            this.workspace.apply(EditBlock { block, content: "went sailing".into() }).unwrap();
            let notes = this.workspace.page("Notes").unwrap();
            let first = this.workspace.read(|graph| graph.node(notes).unwrap().children[0]);
            let child = this.workspace.allocate();
            let order = this.workspace.read(|graph| graph.order_at(first, 0, None));
            this.workspace
                .apply(InsertBlock {
                    block: child,
                    parent: first,
                    order,
                    content: "nested".into(),
                })
                .unwrap();
            (empty, written, notes, first)
        });
        outliner.update(cx, |this, _| {
            this.settings.editor.prune_journals = true;
            this.prune_journals();
            assert!(this.workspace.read(|graph| graph.node(empty).is_none()), "an empty past day goes");
            assert!(this.workspace.read(|graph| graph.node(written).is_some()), "a day with writing stays");
            assert!(this.workspace.read(|graph| {
                graph
                    .node(this.workspace.index().find_page(&kastalia_runtime::journal::title(kastalia_runtime::journal::today())).unwrap())
                    .is_some()
            }));
        });
        outliner.update(cx, |this, cx| this.set_collapse_by_default(true, cx));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(notes, window, cx)));
        outliner.read_with(cx, |this, _| {
            assert!(this.workspace.read(|graph| graph.node(first).unwrap().collapsed), "opening the page folds its blocks");
        });
    }

    #[gpui_kit::test]
    fn find_steps_through_matches_and_replaces_them_in_one_step(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (first, second) = outliner.update(cx, |this, _| {
            let notes = this.workspace.page("Notes").unwrap();
            let first = this.workspace.read(|graph| graph.node(notes).unwrap().children[0]);
            this.workspace
                .apply(EditBlock {
                    block: first,
                    content: "a cat and a *Cat*".into(),
                })
                .unwrap();
            let second = this.workspace.allocate();
            let order = this.workspace.read(|graph| graph.order_at(notes, 1, None));
            this.workspace
                .apply(InsertBlock {
                    block: second,
                    parent: notes,
                    order,
                    content: "the cat sat".into(),
                })
                .unwrap();
            (first, second)
        });
        let notes = outliner.read_with(cx, |this, _| this.workspace.index().find_page("Notes").unwrap());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(notes, window, cx)));
        act(window, cx, |window, cx| window.press(&secondary("f"), cx));
        act(window, cx, |window, cx| window.input("cat", cx));
        outliner.read_with(cx, |this, cx| {
            assert!(this.find.open, "Ctrl+F opens the bar");
            let matches = this.find_matches(cx);
            assert_eq!(matches.len(), 3, "case is ignored until Match Case is on");
            assert_eq!(matches[1], crate::find::Match { block: first, range: 13..16 });
        });
        act(window, cx, |window, cx| window.press("enter", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.find.current, 2));
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.find.current, 0, "stepping wraps around"));
        act(window, cx, |window, cx| window.press("alt-c", cx));
        outliner.read_with(cx, |this, cx| assert_eq!(this.find_matches(cx).len(), 2, "Match Case drops “Cat”"));

        act(window, cx, |window, cx| window.press(&format!("{}-alt-f", if cfg!(target_os = "macos") { "cmd" } else { "ctrl" }), cx));
        outliner.read_with(cx, |this, _| assert!(this.find.replacing, "Ctrl+Alt+F shows the replace row"));
        act(window, cx, |window, cx| window.input("dog", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        let content = |block: NodeId, cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(block).unwrap().content.clone()))
        };
        assert_eq!(content(first, cx), "a dog and a *Cat*", "Enter in the replace box replaces the current match");
        outliner.read_with(cx, |this, cx| assert_eq!(this.find_matches(cx)[this.find.current].block, second));

        act(window, cx, |window, cx| window.press("alt-c", cx));
        act(window, cx, |window, cx| window.click("replace-all", cx));
        assert_eq!(content(first, cx), "a dog and a *dog*");
        assert_eq!(content(second, cx), "the dog sat");
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.history(true, window, cx)));
        assert_eq!(content(first, cx), "a dog and a *Cat*", "one Undo reverts every replacement");
        assert_eq!(content(second, cx), "the cat sat");

        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, cx| {
            assert!(!this.find.open, "Escape closes the bar");
            let current = this.editing.expect("the current match is selected in its block");
            let range = this.editor.read(cx).selected_range();
            let text = this.workspace.read(|graph| graph.node(current).unwrap().content.clone());
            assert_eq!(text[range].to_lowercase(), "cat");
        });
    }

    #[gpui_kit::test]
    fn the_toolbar_trail_steps_through_a_page_namespace(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (projects, acme, q1) = outliner.update(cx, |this, _| {
            let q1 = this.workspace.page("Projects / Acme/Q1").unwrap();
            let (projects, acme) =
                this.workspace.read(|graph| (graph.find_page("Projects").unwrap(), graph.find_page("Projects/Acme").unwrap()));
            (projects, acme, q1)
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(q1, window, cx)));
        act(window, cx, |window, cx| window.click(("toolbar-path", key(acme)), cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Page(acme), "each namespace level is its own crumb"));
        act(window, cx, |window, cx| window.click(("toolbar-path", key(projects)), cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Page(projects)));
    }

    #[gpui_kit::test]
    fn zooming_into_a_block_and_folding_many_blocks(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (notes, plan, step) = outliner.update(cx, |this, _| {
            let notes = this.workspace.page("Notes").unwrap();
            let plan = this.workspace.read(|graph| graph.node(notes).unwrap().children[0]);
            this.workspace.apply(EditBlock { block: plan, content: "Plan".into() }).unwrap();
            let step = this.workspace.allocate();
            let order = this.workspace.read(|graph| graph.order_at(plan, 0, None));
            this.workspace
                .apply(InsertBlock {
                    block: step,
                    parent: plan,
                    order,
                    content: "Step".into(),
                })
                .unwrap();
            (notes, plan, step)
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(notes, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(step, super::Caret::End, window, cx)));
        act(window, cx, |window, cx| window.press("alt-.", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Block(step), "Alt+. zooms into the edited block"));
        act(window, cx, |window, cx| window.click(("zoom-step", key(plan)), cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Block(plan), "the trail steps out to a block above"));
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::zoom::ZoomOut), cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Page(notes), "zooming out of a top block shows its page"));

        let collapsed =
            |cx: &mut TestAppContext| outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(plan).unwrap().collapsed));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(plan, super::Caret::End, window, cx)));
        act(window, cx, |window, cx| window.press(&secondary("up"), cx));
        assert!(collapsed(cx), "Ctrl+Up folds the edited block");
        act(window, cx, |window, cx| window.press(&secondary("down"), cx));
        assert!(!collapsed(cx), "Ctrl+Down unfolds it");
        act(window, cx, |window, cx| window.press("escape", cx));
        act(window, cx, |window, cx| window.press("escape", cx));
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::zoom::CollapseAll), cx));
        assert!(collapsed(cx), "Collapse All folds every block with children");
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::zoom::ExpandAll), cx));
        assert!(!collapsed(cx));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.history(true, window, cx)));
        assert!(collapsed(cx), "one Undo reverts Expand All");
    }

    #[gpui_kit::test]
    fn settings_follow_edits_made_outside_the_app(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let config = tempfile::tempdir().unwrap();
        let path = config.path().join(super::SETTINGS_FILE);
        outliner.update(cx, |this, _| this.config_dir = Some(config.path().to_owned()));
        let wait = |cx: &mut TestAppContext| {
            cx.executor().advance_clock(super::SETTINGS_CHECK);
            cx.run_until_parked();
        };
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.set_zoom(1.2, window, cx)));
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), "zoom = 120", "only what changed is written");

        std::fs::write(&path, "zoom = 150\nwide_mode = true\nplayback.speed = 1.5\nagents.Test = []").unwrap();
        wait(cx);
        cx.read(|cx| {
            let this = outliner.read(cx);
            assert_eq!((this.settings.zoom, this.settings.wide_mode), (Some(150), true));
            assert!((crate::theme::zoom(cx) - 1.5).abs() < 0.001, "the text grows at once");
            assert_eq!(this.settings.playback.speed, 1.5);
        });

        // An Edit Not Seen Yet Survives a Change Made in the App.
        std::fs::write(&path, "zoom = 90\nwide_mode = true").unwrap();
        outliner.update(cx, |this, cx| this.set_vim(true, cx));
        cx.run_until_parked();
        let saved = crate::settings::Settings::load(&path);
        assert!(saved.editor.vim && saved.wide_mode);
        assert_eq!(saved.zoom, Some(90));
        outliner.read_with(cx, |this, _| assert_eq!(this.settings, saved));

        // A File With a Mistake Is Kept as It Is, and Said to Be Broken, Until It Is Mended.
        std::fs::write(&path, "zoom = ").unwrap();
        wait(cx);
        outliner.update(cx, |this, cx| {
            assert!(this.settings_error.as_deref().unwrap().contains("cannot be read"));
            assert_eq!(this.settings, saved, "the settings stay");
            this.set_wide_mode(false, cx);
        });
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "zoom = ");
        std::fs::write(&path, "zoom = 110\nwide_mode = true").unwrap();
        wait(cx);
        let saved = crate::settings::Settings::load(&path);
        assert_eq!((saved.zoom, saved.wide_mode), (Some(110), false), "the change made meanwhile is saved");
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.settings, saved);
            assert!(this.settings_error.is_none() && this.notice.is_none());
        });
    }

    #[gpui_kit::test]
    fn command_palette_runs_menu_commands(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let before = outliner.read_with(cx, |this, _| this.settings.right_sidebar);
        act(window, cx, |window, cx| window.press(&secondary("shift-p"), cx));
        outliner.read_with(cx, |this, cx| {
            let commands = &this.palette_state.as_ref().expect("Ctrl+Shift+P opens the palette").commands;
            assert!(commands.iter().any(|command| command.title == "Find and Replace" && command.path == "Edit"));
            let find = commands.iter().find(|command| command.title == "Find").unwrap();
            let keys = gpui_kit::Keystroke::parse_with_os(&secondary("f"), cx.platform_info().os).unwrap();
            assert_eq!(find.keys, [keys], "shortcuts show beside commands");
        });
        act(window, cx, |window, cx| window.input("right side", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| {
            assert!(this.palette_state.is_none());
            assert_ne!(this.settings.right_sidebar, before, "Enter runs the picked command");
        });
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::palette::OpenCommandPalette), cx));
        act(window, cx, |window, cx| window.input("theme", cx));
        let state = outliner.read_with(cx, |this, _| this.palette_state.as_ref().unwrap().state.clone());
        let row = |cx: &mut TestAppContext| state.read_with(cx, |state, _| state.selected_index().map(|index| index.row));
        let last = state.read_with(cx, |state, _| state.matched_count() - 1);
        assert_eq!(row(cx), Some(0));
        act(window, cx, |window, cx| window.press("down", cx));
        assert_eq!(row(cx), Some(1));
        act(window, cx, |window, cx| window.press("up", cx));
        act(window, cx, |window, cx| window.press("up", cx));
        assert_eq!(row(cx), Some(last), "Up from the first row goes to the last");
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| assert!(this.palette_state.is_none(), "Escape closes it, whatever was typed"));
    }

    #[gpui_kit::test]
    fn the_palette_offers_only_what_can_run_and_goes_on_editing(cx: &mut TestAppContext) {
        use gpui_kit::component::WindowExt as _;
        let (window, outliner) = open(cx);
        let open_palette = |cx: &mut TestAppContext| act(window, cx, |window, cx| window.press(&secondary("shift-p"), cx));
        let titles = |cx: &mut TestAppContext| -> Vec<String> {
            outliner.read_with(cx, |this, _| this.palette_state.as_ref().unwrap().commands.iter().map(|each| each.title.clone()).collect())
        };
        let block_only = ["Zoom Into Block", "Turn Block Into Page", "Text to Speech", "Dictate"];
        let block = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });

        open_palette(cx);
        let shown = titles(cx);
        for title in
            block_only.iter().chain(&["Back", "Forward", "Zoom Out of Block", "Insert Timestamp", "Page Settings", "Command Palette"])
        {
            assert!(!shown.iter().any(|each| each == title), "{title} cannot run");
        }
        for page in crate::settings_dialog::Page::all() {
            assert!(shown.iter().any(|each| each == page.title()), "{} is a page of Settings", page.title());
        }
        act(window, cx, |window, cx| window.press("escape", cx));

        // While a Block Is Edited, Its Commands Are There, and Closing the Palette Goes On Typing in It.
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(block, super::Caret::End, window, cx)));
        act(window, cx, |window, cx| window.input("one", cx));
        open_palette(cx);
        let shown = titles(cx);
        assert!(block_only.iter().all(|title| shown.iter().any(|each| each == title)), "{shown:?}");
        act(window, cx, |window, cx| window.press("escape", cx));
        act(window, cx, |window, cx| window.input(" two", cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(block));
            assert_eq!(this.editor.read(cx).value().as_ref(), "one two");
        });

        // A Command Acts on the Edited Block.
        open_palette(cx);
        act(window, cx, |window, cx| window.input("zoom into", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Block(block)));
        open_palette(cx);
        let shown = titles(cx);
        assert!(["Back", "Zoom Out of Block"].iter().all(|title| shown.iter().any(|each| each == title)));
        act(window, cx, |window, cx| window.press("escape", cx));

        // A Page of Settings Opens There, and Ends the Edit Like Any Dialog.
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(block, super::Caret::End, window, cx)));
        open_palette(cx);
        act(window, cx, |window, cx| window.input("settings updates", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        act(window, cx, |window, cx| assert!(window.has_active_dialog(cx)));
        outliner.read_with(cx, |this, cx| {
            let page = this.settings_state.read(cx).selected_index().page_ix;
            assert_eq!(crate::settings_dialog::Page::all().nth(page), Some(crate::settings_dialog::Page::Updates));
            assert_eq!(this.editing, None);
            assert_eq!(this.workspace.read(|graph| graph.node(block).unwrap().content.clone()), "one two");
        });
    }

    #[gpui_kit::test]
    fn a_dialog_from_the_palette_gives_the_keys_back_to_the_selected_block(cx: &mut TestAppContext) {
        use gpui_kit::component::WindowExt as _;
        let (window, outliner) = open(cx);
        let block = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.select(block, window, cx)));
        act(window, cx, |window, cx| window.press(&secondary("shift-p"), cx));
        act(window, cx, |window, cx| window.input("about", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        act(window, cx, |window, cx| assert!(window.has_active_dialog(cx), "Enter runs About"));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.editing, None, "Enter in the palette does not edit the selected block too");
            assert!(this.selection.is_some(), "the block stays selected");
        });
        act(window, cx, |window, cx| window.press("escape", cx));
        act(window, cx, |window, cx| {
            assert!(!window.has_active_dialog(cx), "Escape closes the dialog");
            assert!(outliner.read(cx).focus.is_focused(window), "the outline has the keys again");
        });
        act(window, cx, |window, cx| window.press("alt-2", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Pages, "shortcuts work without a click first"));
    }

    #[gpui_kit::test]
    fn resting_on_a_link_previews_its_page(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let block = outliner.update(cx, |this, _| {
            let odyssey = this.workspace.page("Odyssey").unwrap();
            let first = this.workspace.read(|graph| graph.node(odyssey).unwrap().children[0]);
            this.workspace
                .apply(EditBlock {
                    block: first,
                    content: "Sing, O Muse".into(),
                })
                .unwrap();
            first
        });
        let run = (block, 7);
        let bounds = gpui_kit::Bounds::new(gpui_kit::point(px(20.), px(30.)), gpui_kit::size(px(300.), px(20.)));
        let hover = |cx: &mut TestAppContext, title: Option<&str>, x: f32, y: f32| {
            let title = title.map(str::to_owned);
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| this.hover_link(run, bounds, title, gpui_kit::point(px(x), px(y)), window, cx))
            });
        };
        hover(cx, Some("odyssey"), 40., 40.);
        outliner.read_with(cx, |this, _| assert!(!this.link_preview.as_ref().unwrap().shown, "the card waits for the pointer to rest"));
        cx.executor().advance_clock(std::time::Duration::from_millis(500));
        cx.run_until_parked();
        outliner.read_with(cx, |this, _| assert!(this.link_preview.as_ref().unwrap().shown));
        outliner.update(cx, |this, cx| assert!(this.render_link_card(cx).is_some(), "the card is drawn"));
        hover(cx, None, 60., 40.);
        outliner.read_with(cx, |this, _| assert!(this.link_preview.is_none(), "moving off the link within its run closes it"));

        // Leaving the run for anywhere else, where no run hears the pointer, closes it too.
        hover(cx, Some("odyssey"), 40., 40.);
        cx.executor().advance_clock(std::time::Duration::from_millis(500));
        cx.run_until_parked();
        outliner.update(cx, |this, cx| this.pointer_moved(gpui_kit::point(px(45.), px(42.)), cx));
        outliner.read_with(cx, |this, _| assert!(this.link_preview.as_ref().unwrap().shown, "moving within the run keeps it"));
        outliner.update(cx, |this, cx| this.pointer_moved(gpui_kit::point(px(40.), px(400.)), cx));
        outliner.read_with(cx, |this, _| assert!(this.link_preview.is_none(), "leaving the run closes it"));

        // Leaving before the wait ends means it never shows.
        hover(cx, Some("odyssey"), 40., 40.);
        outliner.update(cx, |this, cx| this.pointer_moved(gpui_kit::point(px(400.), px(40.)), cx));
        cx.executor().advance_clock(std::time::Duration::from_millis(500));
        cx.run_until_parked();
        outliner.read_with(cx, |this, _| assert!(this.link_preview.is_none(), "a link left early never previews"));
    }

    #[gpui_kit::test]
    fn typst_calls_are_coloured_while_edited_and_resting_on_one_describes_it(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (odyssey, block) = outliner.update(cx, |this, _| {
            let odyssey = this.workspace.page("Odyssey").unwrap();
            let first = this.workspace.read(|graph| graph.node(odyssey).unwrap().children[0]);
            this.workspace
                .apply(EditBlock {
                    block: first,
                    content: "See #quote[Don Quixote]".into(),
                })
                .unwrap();
            (odyssey, first)
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(odyssey, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(block, super::Caret::End, window, cx)));
        let function = outliner.read_with(cx, |this, _| this.palette.syntax.function);
        let (decorations, bounds) = outliner.read_with(cx, |this, cx| {
            let editor = this.editor.read(cx);
            (editor.decorations().to_vec(), editor.range_to_bounds(&(4..10)))
        });
        assert_eq!(decorations.len(), 1);
        assert_eq!((decorations[0].range.clone(), decorations[0].style.color), (4..10, Some(function)), "#quote takes the function colour");
        let over = bounds.expect("the name is laid out").center();
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.hover_call(over, window, cx)));
        cx.executor().advance_clock(std::time::Duration::from_millis(400));
        cx.run_until_parked();
        outliner.read_with(cx, |this, _| {
            let docs = this.calls.docs.as_ref().expect("resting on the name opens its card");
            assert!(docs.shown);
            assert_eq!(docs.docs.signature(), "quote(body: content) -> content");
        });
        outliner.update(cx, |this, cx| assert!(this.render_call_docs(px(800.), cx).is_some(), "the card is drawn"));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.hover_call(gpui_kit::point(px(5.), px(5.)), window, cx)));
        outliner.read_with(cx, |this, _| assert!(this.calls.docs.is_none(), "leaving the name closes it"));
    }

    #[gpui_kit::test]
    fn repeating_tasks_come_back_with_their_dates_moved_on(cx: &mut TestAppContext) {
        use kastalia_domain::task::{Repeat, Status, Task};
        let (window, outliner) = open(cx);
        let block = outliner.update(cx, |this, _| {
            let notes = this.workspace.page("Notes").unwrap();
            this.workspace.read(|graph| graph.node(notes).unwrap().children[0])
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.set_task_status(block, Some(Status::Todo), window, cx)));
        act(window, cx, |_, cx| outliner.update(cx, |this, cx| this.set_task_repeat(block, Repeat::parse(".+1w"), cx)));
        let task = |cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| this.workspace.read(|graph| Task::of(graph.node(block).unwrap()).unwrap()))
        };
        let today = crate::tasks::today_text();
        assert_eq!(task(cx).scheduled.as_deref(), Some(today.as_str()), "a repeat needs a date, so it schedules today");
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.set_task_status(block, Some(Status::Done), window, cx)));
        let after = task(cx);
        assert_eq!(after.status, Status::Todo, "done on a repeating task leaves it to do");
        let next = kastalia_domain::task::Day::parse(&today).unwrap().add_days(7).to_text();
        assert_eq!(after.scheduled, Some(next));
    }

    #[gpui_kit::test]
    fn hyphenated_tags_keep_their_title_when_the_graph_opens(cx: &mut TestAppContext) {
        let (_window, outliner) = open(cx);
        outliner.update(cx, |this, _| {
            let notes = this.workspace.page("Notes").unwrap();
            let block = this.workspace.read(|graph| graph.node(notes).unwrap().children[0]);
            this.workspace
                .apply(EditBlock {
                    block,
                    content: "plan #to-do and #rust".into(),
                })
                .unwrap();
            this.adopt_all_tags();
            assert_eq!(this.workspace.read(|graph| graph.node(block).unwrap().content.clone()), "plan #to-do and #rust");
            let tags: Vec<String> = this.workspace.index().tags().into_iter().map(|(title, _)| title).collect();
            assert!(tags.iter().any(|tag| tag == "to-do") && !tags.iter().any(|tag| tag == "to"), "the tag keeps its title: {tags:?}");
        });
    }

    #[gpui_kit::test]
    fn search_opens_pages_blocks_and_new_pages(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (odyssey, notes, block) = outliner.update(cx, |this, _| {
            let odyssey = this.workspace.page("Odyssey").unwrap();
            let notes = this.workspace.page("Notes").unwrap();
            let block = this.workspace.read(|graph| graph.node(notes).unwrap().children[0]);
            this.workspace
                .apply(EditBlock {
                    block,
                    content: "Reading the odyssey again".into(),
                })
                .unwrap();
            (odyssey, notes, block)
        });
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::menu::FocusSearch), cx));
        outliner.read_with(cx, |this, _| assert!(this.search.open, "Ctrl+K opens the palette"));
        act(window, cx, |window, cx| window.input("odyssey", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| {
            assert!(!this.search.open);
            assert_eq!(this.route, Route::Page(odyssey), "the title match comes first");
        });

        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::menu::FocusSearch), cx));
        act(window, cx, |window, cx| window.input("odyssey again", cx));
        act(window, cx, |window, cx| window.press("down", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.route, Route::Page(notes));
            assert_eq!(this.editing, Some(block), "a block opens on its page, edited at the match");
            assert_eq!(this.editor.read(cx).cursor(), 12);
        });

        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::menu::FocusSearch), cx));
        act(window, cx, |window, cx| window.input("Iliad", cx));
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| assert!(!this.search.open, "Escape closes it"));
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::menu::FocusSearch), cx));
        act(window, cx, |window, cx| window.input("Iliad", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| {
            let iliad = this.workspace.index().find_page("Iliad").expect("Enter on the Create row makes the page");
            assert_eq!(this.route, Route::Page(iliad));
        });
    }

    #[gpui_kit::test]
    fn renaming_a_title_rewrites_its_references_in_one_undo(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (project, block) = outliner.update(cx, |this, _| {
            let project = this.workspace.page("Project").unwrap();
            this.workspace.page("Taken").unwrap();
            let notes = this.workspace.page("Notes").unwrap();
            let block = this.workspace.read(|graph| graph.node(notes).unwrap().children[0]);
            this.workspace
                .apply(EditBlock {
                    block,
                    content: "see [[Project]] #Project".into(),
                })
                .unwrap();
            (project, block)
        });
        let text = |outliner: &Entity<Outliner>, cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(block).unwrap().content.clone()))
        };
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(project, window, cx)));
        act(window, cx, |window, cx| window.click("page-title", cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.renaming, Some(project), "a click on the title starts renaming");
            assert_eq!(this.title_input.read(cx).value().as_ref(), "Project");
        });
        act(window, cx, |window, cx| window.input("Big Project", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        assert_eq!(text(&outliner, cx), "see [[Big Project]] #tag(\"Big Project\")");
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.renaming, None);
            assert_eq!(this.workspace.read(|graph| graph.node(project).unwrap().name.clone()), "Big Project");
        });

        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        assert_eq!(text(&outliner, cx), "see [[Project]] #Project", "one undo restores the title and the references");

        // Escape Keeps the Old Title, and a Taken Title Is Refused
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.start_rename(project, window, cx)));
        act(window, cx, |window, cx| window.input("Other", cx));
        act(window, cx, |window, cx| window.press("escape", cx));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.start_rename(project, window, cx)));
        act(window, cx, |window, cx| window.input("taken", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.workspace.read(|graph| graph.node(project).unwrap().name.clone()), "Project");
            assert_eq!(this.status.as_deref(), Some("A page named “taken” already exists."));
        });
    }

    #[gpui_kit::test]
    fn selected_blocks_indent_copy_delete_and_paste_as_one_edit_each(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (page, blocks) = outliner.update(cx, |this, _| {
            let page = this.workspace.page("Outline").unwrap();
            let first = this.workspace.read(|graph| graph.node(page).unwrap().children[0]);
            this.workspace.apply(EditBlock { block: first, content: "x".into() }).unwrap();
            let mut blocks = vec![first];
            for text in ["a", "b", "c"] {
                let block = this.workspace.allocate();
                let order = this.workspace.read(|graph| graph.order_at(page, blocks.len(), None));
                this.workspace
                    .apply(InsertBlock {
                        block,
                        parent: page,
                        order,
                        content: text.into(),
                    })
                    .unwrap();
                blocks.push(block);
            }
            (page, blocks)
        });
        let [_, a, b, c] = blocks[..] else { unreachable!() };
        let shape = |outliner: &Entity<Outliner>, cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| {
                this.workspace.read(|graph| {
                    graph.visible(page).into_iter().map(|(id, depth)| (graph.node(id).unwrap().content.clone(), depth)).collect::<Vec<_>>()
                })
            })
        };
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| window.click(("block", key(a)), cx));
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.editing, None);
            assert_eq!(this.selected(), [a], "escape selects the edited block");
        });
        act(window, cx, |window, cx| window.press("shift-down", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.selected(), [a, b]));

        // Tab Indents Both Under X; Copy Writes Them as an Outline
        act(window, cx, |window, cx| window.press("tab", cx));
        assert_eq!(shape(&outliner, cx), [("x".into(), 0), ("a".into(), 1), ("b".into(), 1), ("c".into(), 0)]);
        act(window, cx, |window, cx| window.press(&secondary("c"), cx));
        let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), Some("- a\n- b\n"));

        // Backspace Deletes Both, and One Undo Brings Them Back
        act(window, cx, |window, cx| window.press("backspace", cx));
        assert_eq!(shape(&outliner, cx), [("x".into(), 0), ("c".into(), 0)]);
        outliner.read_with(cx, |this, _| assert_eq!(this.selected(), [c], "the block after them is selected"));
        act(window, cx, |window, cx| window.press("escape", cx));
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        assert_eq!(shape(&outliner, cx), [("x".into(), 0), ("a".into(), 1), ("b".into(), 1), ("c".into(), 0)]);

        // Pasting an Outline Into a Block Makes Blocks of It
        act(window, cx, |window, cx| window.click(("block", key(c)), cx));
        cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("- p\n  - q\n- r".into())));
        act(window, cx, |window, cx| window.press(&secondary("v"), cx));
        assert_eq!(
            shape(&outliner, cx),
            [("x".into(), 0), ("a".into(), 1), ("b".into(), 1), ("cp".into(), 0), ("q".into(), 1), ("r".into(), 0)]
        );
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(c));
            assert_eq!(this.editor.read(cx).value().as_ref(), "cp");
        });
    }

    #[gpui_kit::test]
    fn slash_commands_write_fences_and_enter_stays_in_a_diagram(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));

        // `/` Opens the Palette, Letters Filter It, Escape Keeps the Slash as Text
        act(window, cx, |window, cx| window.input("/", cx));
        outliner.read_with(cx, |this, _| assert!(this.slash.open.is_some(), "a slash at the start opens the palette"));
        act(window, cx, |window, cx| window.input("zzz", cx));
        outliner.read_with(cx, |this, _| assert!(this.slash.open.is_none(), "a filter that finds nothing closes it"));
        act(window, cx, |window, cx| {
            for _ in 0..4 {
                window.press("backspace", cx);
            }
        });
        act(window, cx, |window, cx| window.input("/d2", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.slash.open.as_ref().map(|slash| slash.query.as_str()), Some("d2")));
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, cx| {
            assert!(this.slash.open.is_none());
            assert_eq!(this.editing, Some(first), "escape closes the palette before it stops editing");
            assert_eq!(this.editor.read(cx).value().as_ref(), "/d2");
        });

        // Picking D2 Diagram Writes a Fence With the Caret Inside, Where Ctrl+Enter Writes New Lines
        act(window, cx, |window, cx| {
            for _ in 0..3 {
                window.press("backspace", cx);
            }
        });
        act(window, cx, |window, cx| window.input("/diag", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        act(window, cx, |window, cx| window.input("a -> b", cx));
        act(window, cx, |window, cx| window.press("secondary-enter", cx));
        act(window, cx, |window, cx| window.input("b -> c", cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(first), "ctrl+enter stays in the fence");
            assert_eq!(this.editor.read(cx).value().as_ref(), "```d2\na -> b\nb -> c\n```");
            assert!(this.diagram_preview.source.is_some(), "a D2 block previews its diagram while edited");
        });
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| {
            let content = this.workspace.read(|graph| graph.node(first).unwrap().content.clone());
            assert_eq!(content, "```d2\na -> b\nb -> c\n```");
            assert!(this.diagram_preview.source.is_none());
        });
        // The Diagram Block Draws Without Waiting: a Placeholder or Its Error Shows First.
        cx.run_until_parked();

        // Enter at the End of a Diagram Writes a New Line; Done Ends Editing
        let next_block = |outliner: &Entity<Outliner>, cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| {
                this.workspace
                    .read(|graph| graph.position(first).and_then(|(parent, index)| graph.node(parent)?.children.get(index + 1).copied()))
            })
        };
        let blocks_before = next_block(&outliner, cx);
        act(window, cx, {
            let outliner = outliner.clone();
            move |window, cx| outliner.update(cx, |this, cx| this.edit(first, super::Caret::End, window, cx))
        });
        outliner.read_with(cx, |this, _| assert!(this.code_box.open.is_some(), "fences are edited in the code box"));
        act(window, cx, |window, cx| window.press("enter", cx));
        act(window, cx, |window, cx| window.input("c -> d", cx));
        assert_eq!(next_block(&outliner, cx), blocks_before, "no block is added below the diagram");
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(first), "enter at the end stays in the diagram");
            assert_eq!(this.editor.read(cx).value().as_ref(), "```d2\na -> b\nb -> c\nc -> d\n```");
        });
        act(window, cx, |window, cx| window.click("done", cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.editing, None, "Done ends editing");
            assert_eq!(this.workspace.read(|graph| graph.node(first).unwrap().content.clone()), "```d2\na -> b\nb -> c\nc -> d\n```");
        });
        act(window, cx, {
            let outliner = outliner.clone();
            move |window, cx| outliner.update(cx, |this, cx| this.edit(first, super::Caret::At(8), window, cx))
        });
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.editing, Some(first), "enter in the middle of the fence stays in the code box");
        });
        act(window, cx, |window, cx| window.press("escape", cx));

        // Code Blocks Copy Their Code
        outliner.update(cx, |this, cx| {
            this.copy_text("fn main() {}".into(), "code", cx);
        });
        assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()).as_deref(), Some("fn main() {}"));
    }

    #[gpui_kit::test]
    fn pictures_paste_onto_drawings_and_move_resize_and_delete_as_edits(cx: &mut TestAppContext) {
        use kastalia_ink::{Drawing, Point};
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));
        act(window, cx, |window, cx| window.input("/drawing", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        let drawn = |outliner: &Entity<Outliner>, cx: &mut TestAppContext| {
            let content = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(first).unwrap().content.clone()));
            Drawing::parse(kastalia_domain::markup::fence(&content).unwrap().body)
        };

        // The Secondary Key With V Pastes the Clipboard's Image Into the Middle, Stored as a Blob
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(100, 50, image::Rgba([200, 30, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png.clone())));
        act(window, cx, |window, cx| window.press(&secondary("v"), cx));
        let drawing = drawn(&outliner, cx);
        assert_eq!(drawing.pictures().count(), 1);
        let picture = drawing.pictures().next().unwrap().clone();
        assert_eq!((picture.width, picture.height), (100., 50.), "a small image keeps its size");
        assert_eq!((picture.x + 50., picture.y + 25.), (drawing.width / 2., drawing.height / 2.));
        outliner.read_with(cx, |this, _| {
            assert!(this.workspace.blobs().has(&picture.hash).unwrap());
            let sketch = this.drawing.sketch.as_ref().unwrap();
            assert_eq!((sketch.selected, sketch.brush), (Some(0), crate::drawing::Brush::Select));
        });

        // Dragging the Picture Moves It, Dragging Its Corner Resizes It Keeping Its Shape
        let at = |x: f32, y: f32| Point { x, y, pressure: 0.5 };
        outliner.update(cx, |this, cx| {
            this.sketch_press(at(picture.x + 10., picture.y + 10.), cx);
            this.sketch_drag(at(picture.x + 40., picture.y + 30.), px(0.), false, cx);
            this.sketch_release(cx);
        });
        let moved = drawn(&outliner, cx).pictures().next().unwrap().clone();
        assert_eq!((moved.x, moved.y), (picture.x + 30., picture.y + 20.));
        outliner.update(cx, |this, cx| {
            this.sketch_press(at(moved.x + moved.width, moved.y + moved.height), cx);
            this.sketch_drag(at(moved.x + moved.width + 100., moved.y + moved.height), px(0.), false, cx);
            this.sketch_release(cx);
        });
        let resized = drawn(&outliner, cx).pictures().next().unwrap().clone();
        assert_eq!((resized.width, resized.height), (200., 100.));

        // Delete Removes the Selected Picture, and Undo Brings It Back
        act(window, cx, |window, cx| window.press("delete", cx));
        assert!(drawn(&outliner, cx).pictures().next().is_none());
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        assert_eq!(drawn(&outliner, cx).pictures().cloned().collect::<Vec<_>>(), vec![resized.clone()]);

        // A Stroke Over the Picture Is Selected by a Click on It, and Page Down, Home, End and Page Up Restack It
        outliner.update(cx, |this, cx| {
            this.drawing.sketch.as_mut().unwrap().brush = crate::drawing::Brush::Pen;
            this.sketch_press(at(resized.x - 20., resized.y + 30.), cx);
            this.sketch_drag(at(resized.x + 60., resized.y + 30.), px(0.), false, cx);
            this.sketch_release(cx);
            this.drawing.sketch.as_mut().unwrap().brush = crate::drawing::Brush::Select;
            this.sketch_press(at(resized.x - 20., resized.y + 30.), cx);
            this.sketch_release(cx);
        });
        let order = |outliner: &Entity<Outliner>, cx: &mut TestAppContext| {
            drawn(outliner, cx).items.iter().map(|item| matches!(item, kastalia_ink::Item::Picture(_))).collect::<Vec<_>>()
        };
        assert_eq!(order(&outliner, cx), [true, false], "a new stroke goes on top");
        outliner.read_with(cx, |this, _| assert_eq!(this.drawing.sketch.as_ref().unwrap().selected, Some(1), "the click picks the stroke"));
        act(window, cx, |window, cx| window.press("pagedown", cx));
        assert_eq!(order(&outliner, cx), [false, true], "Page Down sends the stroke under the picture it overlaps");
        outliner.read_with(cx, |this, _| assert_eq!(this.drawing.sketch.as_ref().unwrap().selected, Some(0), "the selection follows it"));
        act(window, cx, |window, cx| window.press("home", cx));
        assert_eq!(order(&outliner, cx), [true, false]);
        act(window, cx, |window, cx| window.press("end", cx));
        assert_eq!(order(&outliner, cx), [false, true]);
        act(window, cx, |window, cx| window.press("pageup", cx));
        assert_eq!(order(&outliner, cx), [true, false]);
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        assert_eq!(order(&outliner, cx), [false, true], "each restack is one edit that undo takes back");

        // A Right-Click Selects What It Is On, and the Menu's Items Restack It
        outliner.update(cx, |this, cx| {
            this.sketch_select_at(at(resized.x + 150., resized.y + 80.), cx);
            assert_eq!(this.drawing.sketch.as_ref().unwrap().selected, Some(1), "the picture is on top here");
            this.arrange_selected(kastalia_ink::Arrange::Back, cx);
        });
        assert_eq!(order(&outliner, cx), [true, false]);
        outliner.update(cx, |this, cx| {
            this.sketch_select_at(at(resized.x - 20., resized.y + 30.), cx);
            this.delete_selected(cx);
        });
        assert_eq!(order(&outliner, cx), [true], "Delete removes the selected stroke");

        // Enter Closes the Drawing and Edits a New Block Below It
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| {
            assert!(this.drawing.sketch.is_none(), "enter closes the drawing");
            let next = this
                .workspace
                .read(|graph| graph.position(first).and_then(|(parent, index)| graph.node(parent)?.children.get(index + 1).copied()));
            assert!(next.is_some() && this.editing == next, "the block after the drawing is edited");
        });
        assert_eq!(drawn(&outliner, cx).pictures().cloned().collect::<Vec<_>>(), vec![resized], "the drawing keeps its pictures");
    }

    #[gpui_kit::test]
    fn formatting_shortcuts_and_markdown_habits_write_typst(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        let value = |outliner: &Entity<Outliner>, cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, cx| this.editor.read(cx).value().to_string())
        };
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));
        act(window, cx, |window, cx| window.input("say hello", cx));
        outliner.update(cx, |this, cx| this.editor.update(cx, |editor, cx| editor.set_selected_range(4..9, cx)));
        act(window, cx, |window, cx| window.press("secondary-b", cx));
        assert_eq!(value(&outliner, cx), "say *hello*");
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::format::ToggleBold), cx));
        assert_eq!(value(&outliner, cx), "say hello", "a second press unwraps");
        outliner.update(cx, |this, cx| this.editor.update(cx, |editor, cx| editor.set_selected_range(9..9, cx)));
        act(window, cx, |window, cx| window.input(" ~~old~~", cx));
        assert_eq!(value(&outliner, cx), "say hello #strike[old]", "a Markdown habit turns into Typst as it completes");
        outliner.update(cx, |this, cx| this.editor.update(cx, |editor, cx| editor.set_selected_range(0..0, cx)));
        act(window, cx, |window, cx| window.input("/heading-2", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        assert_eq!(value(&outliner, cx), "== say hello #strike[old]");
        act(window, cx, |window, cx| window.press("escape", cx));
        let stored = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(first).unwrap().content.clone()));
        assert_eq!(stored, "== say hello #strike[old]");
    }

    #[gpui_kit::test]
    fn typing_is_saved_once_it_pauses_and_undo_stays_in_the_editor(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        let stored = |outliner: &Entity<Outliner>, cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(first).unwrap().content.clone()))
        };
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));
        act(window, cx, |window, cx| window.input("hello", cx));
        assert_eq!(stored(&outliner, cx), "", "nothing is saved while typing goes on");
        cx.executor().advance_clock(super::AUTOSAVE_IDLE);
        cx.run_until_parked();
        assert_eq!(stored(&outliner, cx), "hello", "a pause saves the typed text");
        outliner.read_with(cx, |this, _| assert_eq!(this.editing, Some(first), "the block stays edited"));

        act(window, cx, |window, cx| window.input(" world", cx));
        cx.executor().advance_clock(super::AUTOSAVE_IDLE / 2);
        cx.run_until_parked();
        assert_eq!(stored(&outliner, cx), "hello", "each change restarts the wait");
        cx.executor().advance_clock(super::AUTOSAVE_IDLE);
        cx.run_until_parked();
        assert_eq!(stored(&outliner, cx), "hello world");

        // Undo Takes Back Typing in the Editor, Not the Saved Edit in the Graph's History
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(first));
            assert_ne!(this.editor.read(cx).value().as_ref(), "hello world", "the editor undid its typing");
        });
        assert_eq!(stored(&outliner, cx), "hello world", "the graph's history is untouched until the next save");
    }

    #[gpui_kit::test]
    fn enter_after_a_typed_fence_opener_moves_into_the_code_box(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));
        act(window, cx, |window, cx| window.input("```rust", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        act(window, cx, |window, cx| window.input("fn main() {}", cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(first));
            assert!(this.code_box.open.is_some(), "the fence is edited in the code box");
            assert_eq!(this.editor.read(cx).value().as_ref(), "```rust\nfn main() {}\n```");
        });
        act(window, cx, |window, cx| window.press("enter", cx));
        outliner.read_with(cx, |this, _| {
            assert_ne!(this.editing, Some(first), "enter in the code box starts the next block");
            assert_eq!(this.workspace.read(|graph| graph.node(first).unwrap().content.clone()), "```rust\nfn main() {}\n```");
        });
    }

    #[gpui_kit::test]
    fn drawings_store_each_stroke_as_one_edit_that_undo_takes_back(cx: &mut TestAppContext) {
        use kastalia_ink::{Drawing, Point};
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));

        // `/drawing` Writes an Empty Drawing and Opens It for Drawing
        act(window, cx, |window, cx| window.input("/drawing", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        let content = |outliner: &Entity<Outliner>, cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(first).unwrap().content.clone()))
        };
        assert_eq!(content(&outliner, cx), Drawing::new().fence());
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.editing, None, "the text editor closes");
            assert_eq!(this.drawing.sketch.as_ref().map(|sketch| sketch.block), Some(first));
        });

        // A Press, Drags and a Release Store One Stroke
        let at = |x: f32, y: f32| Point { x, y, pressure: 0.5 };
        outliner.update(cx, |this, cx| {
            this.sketch_press(at(10., 10.), cx);
            for step in 1..=20 {
                this.sketch_drag(at(10. + step as f32 * 5., 10. + step as f32 * 2.), px(0.), false, cx);
            }
            this.sketch_release(cx);
        });
        let drawn = Drawing::parse(kastalia_domain::markup::fence(&content(&outliner, cx)).unwrap().body);
        assert_eq!(drawn.strokes().count(), 1);
        assert_eq!(drawn.strokes().next().unwrap().points.len(), 21);
        assert!(drawn.strokes().next().unwrap().points[20].pressure < 0.75, "movement thins the line");

        // The Eraser Removes It as One More Edit, and Undo Brings It Back Into the Open Drawing
        outliner.update(cx, |this, cx| {
            this.drawing.sketch.as_mut().unwrap().brush = crate::drawing::Brush::Eraser;
            this.sketch_press(at(60., 30.), cx);
            this.sketch_release(cx);
        });
        let erased = Drawing::parse(kastalia_domain::markup::fence(&content(&outliner, cx)).unwrap().body);
        assert!(erased.items.is_empty());
        assert_eq!((erased.width, erased.height), (drawn.width, drawn.height), "the canvas keeps the width it took from its column");
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        assert_eq!(Drawing::parse(kastalia_domain::markup::fence(&content(&outliner, cx)).unwrap().body).strokes().count(), 1);
        outliner.read_with(cx, |this, _| assert!(this.drawing.sketch.is_some(), "undo keeps the drawing open"));

        // Expand Opens the Whiteboard, Where a Stroke Past the Canvas Grows It and the View Keeps Still
        outliner.update(cx, |this, cx| this.expand_sketch(cx));
        cx.run_until_parked();
        let view = outliner.read_with(cx, |this, _| this.drawing.sketch.as_ref().unwrap().board.as_ref().unwrap().get());
        assert!(view.fitted, "the first paint fits the canvas to the board");
        outliner.update(cx, |this, cx| {
            this.drawing.sketch.as_mut().unwrap().brush = crate::drawing::Brush::Pen;
            this.sketch_press(at(-30., 50.), cx);
            this.sketch_drag(at(Drawing::new().width + 200., 60.), px(0.), false, cx);
            this.sketch_release(cx);
        });
        let grown = Drawing::parse(kastalia_domain::markup::fence(&content(&outliner, cx)).unwrap().body);
        assert_eq!(grown.strokes().count(), 2);
        assert!(grown.width > Drawing::new().width + 200., "the canvas grows to hold the stroke");
        assert!(grown.strokes().flat_map(|stroke| &stroke.points).all(|point| point.x > 0.));
        let moved = outliner.read_with(cx, |this, _| this.drawing.sketch.as_ref().unwrap().board.as_ref().unwrap().get());
        assert!(moved.offset.0 < view.offset.0, "the view follows the strokes it shifted");
        outliner.update(cx, |this, cx| this.zoom_board(Some(2.), cx));
        let zoomed = outliner.read_with(cx, |this, _| this.drawing.sketch.as_ref().unwrap().board.as_ref().unwrap().get());
        assert!((zoomed.zoom - moved.zoom * 2.).abs() < 1e-3);

        // Escape Closes the Whiteboard First, Then the Drawing; Copy Puts an Image on the Clipboard
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| assert!(this.drawing.sketch.as_ref().is_some_and(|sketch| sketch.board.is_none())));
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| assert!(this.drawing.sketch.is_none()));
        let body = kastalia_domain::markup::fence(&content(&outliner, cx)).unwrap().body.to_owned();
        outliner.update(cx, |this, cx| this.copy_drawing(&body, cx));
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn diagrams_expand_to_a_full_screen_board_that_escape_closes(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200"><rect width="400" height="200" fill="red"/></svg>"#;
        outliner.update(cx, |this, cx| {
            this.diagrams.show("a -> b", svg);
            let result = this.workspace.apply(kastalia_domain::edits::EditBlock {
                block: first,
                content: "```d2\na -> b\n```".into(),
            });
            this.report(result);
            cx.notify();
        });
        cx.run_until_parked();

        // Expand Shows the Diagram Over the Window, Fitted to the Board, Which Zooms and Fits Again
        act(window, cx, {
            let outliner = outliner.clone();
            move |window, cx| outliner.update(cx, |this, cx| this.expand_diagram(first, "a -> b".into(), window, cx))
        });
        cx.run_until_parked();
        let view = |outliner: &Entity<Outliner>, cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| this.diagram_board.as_ref().unwrap().view.get())
        };
        let fitted = view(&outliner, cx);
        assert!(fitted.fitted, "the first paint fits the diagram to the board");
        assert!(fitted.zoom <= 1., "a board opens no larger than its content");
        outliner.update(cx, |this, cx| this.zoom_diagram(Some(2.), cx));
        assert!((view(&outliner, cx).zoom - fitted.zoom * 2.).abs() < 1e-3);
        outliner.update(cx, |this, cx| this.zoom_diagram(None, cx));
        let filled = view(&outliner, cx);
        let (width, height) = (400. * filled.zoom, 200. * filled.zoom);
        assert!(width <= filled.size.0 && height <= filled.size.1, "Fit shows all of it again");
        assert!(width > filled.size.0 * 0.9 || height > filled.size.1 * 0.9, "and fills the board with it: {filled:?}");
        outliner.update(cx, |this, cx| this.zoom_diagram(Some(1. / filled.zoom), cx));

        // Zoomed In, It Is Drawn Again Sharper; Escape Closes the Board and Leaves the Block As It Was
        outliner.update(cx, |this, cx| this.zoom_diagram(Some(4.), cx));
        cx.run_until_parked();
        cx.run_until_parked();
        outliner.read_with(cx, |this, _| {
            let sharp = this.diagram_board.as_ref().unwrap().sharp_scale();
            assert!(sharp.is_some_and(|scale| scale > this.diagrams.scale()), "{sharp:?}");
        });
        // Export Acts on the Diagram in Full Screen and Writes It in Each Format
        let folder = tempfile::tempdir().unwrap();
        for (format, extension) in [(crate::figure::FigureFormat::Svg, "svg"), (crate::figure::FigureFormat::Png, "png")] {
            let path = folder.path().join(format!("diagram.{extension}"));
            act(window, cx, {
                let (outliner, path) = (outliner.clone(), path.clone());
                move |window, cx| outliner.update(cx, |this, cx| this.save_current_figure(format, path, window, cx))
            });
            cx.run_until_parked();
            let bytes = std::fs::read(&path).unwrap();
            assert!(bytes.starts_with(if extension == "svg" { b"<svg" } else { b"\x89PNG" }), "{extension}");
        }
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| {
            assert!(this.diagram_board.is_none());
            assert_eq!(this.workspace.read(|graph| graph.node(first).unwrap().content.clone()), "```d2\na -> b\n```");
        });
    }

    #[gpui_kit::test]
    fn figures_fill_their_column_with_their_toolbars_centred(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        let write = |content: &'static str, outliner: &Entity<Outliner>, cx: &mut TestAppContext| {
            outliner.update(cx, |this, cx| {
                let result = this.workspace.apply(kastalia_domain::edits::EditBlock { block: first, content: content.into() });
                this.report(result);
                cx.notify();
            });
            cx.run_until_parked();
        };
        let middle = |id: &'static str, cx: &mut TestAppContext| {
            let mut middle = 0.;
            act(window, cx, |window, _| middle = f32::from(window.find(id).bounds().center().x));
            middle
        };
        let near = |a: f32, b: f32| (a - b).abs() < 1.;

        // A Diagram Is Enlarged to Its Column, With the Hover Tools in the Middle, Also in a Graph That Still
        // Holds a Placement From an Older Version.
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="100"><rect width="400" height="100" fill="red"/></svg>"#;
        outliner.update(cx, |this, _| this.diagrams.show("a -> b", svg));
        write("```d2\na -> b\n```", &outliner, cx);
        let mut column = gpui_kit::Bounds::default();
        act(window, cx, |window, _| column = window.find(("diagram", key(first))).bounds());
        assert!(f32::from(column.size.width) > 400. && f32::from(column.size.width) < 1200., "{column:?}");
        let tall = |bounds: gpui_kit::Bounds<gpui_kit::Pixels>, shape: f32| {
            (f32::from(bounds.size.height) - 8. - f32::from(bounds.size.width) / shape).abs() < 1.5
        };
        assert!(tall(column, 4.), "the diagram keeps its shape: {column:?}");
        let old = kastalia_domain::Property {
            kind: kastalia_domain::PropertyKind::Text,
            value: "right".into(),
        };
        outliner.update(cx, |this, cx| {
            let edit = kastalia_domain::edits::SetProperty {
                node: first,
                key: "align".into(),
                value: Some(old),
            };
            let result = this.workspace.apply(edit);
            this.report(result);
            cx.notify();
        });
        cx.run_until_parked();
        let centred = middle("hover-tools", cx);
        assert!(near(centred, column.center().x.into()), "{centred} {column:?}");

        // The Code Box Is as Wide as the Column, and Its Toolbar Sits in the Middle of It
        act(window, cx, {
            let outliner = outliner.clone();
            move |window, cx| outliner.update(cx, |this, cx| this.edit(first, super::Caret::End, window, cx))
        });
        let bar = middle("code-bar", cx);
        assert!(near(bar, column.center().x.into()), "{bar} {column:?}");
        act(window, cx, |window, cx| window.press("escape", cx));

        // A Drawing of Any Size Fills the Column, at Rest and Open, With Its Tools in One Row Over the Middle
        for (content, shape) in
            [("```drawing\nsize 720 200\npen ink 2 5,5 90,90\n```", 3.6), ("```drawing\nsize 200 100\npen ink 2 5,5 90,90\n```", 2.)]
        {
            write(content, &outliner, cx);
            let mut rest = gpui_kit::Bounds::default();
            act(window, cx, |window, _| rest = window.find(("drawing", key(first))).bounds());
            assert!(near(rest.size.width.into(), column.size.width.into()) && tall(rest, shape), "{rest:?} {column:?}");
            act(window, cx, {
                let outliner = outliner.clone();
                move |window, cx| outliner.update(cx, |this, cx| this.start_sketch(first, window, cx))
            });
            let (mut canvas, mut bar) = (gpui_kit::Bounds::default(), gpui_kit::Bounds::default());
            act(window, cx, |window, _| canvas = window.find(("drawing-canvas", key(first))).bounds());
            assert!(near(canvas.size.width.into(), column.size.width.into()), "{canvas:?} {column:?}");
            act(window, cx, |window, _| bar = window.find("sketch-bar").bounds());
            assert!(f32::from(bar.size.height) < 40., "the tools wrap in {bar:?}");
            assert!(near(bar.center().x.into(), column.center().x.into()), "{bar:?} {column:?}");
            act(window, cx, |window, cx| window.press("escape", cx));
        }

        // An Empty Drawing Keeps Its Height, and Its Canvas Becomes as Wide as the Column When Drawn On
        write("```drawing\nsize 720 240\n```", &outliner, cx);
        act(window, cx, {
            let outliner = outliner.clone();
            move |window, cx| outliner.update(cx, |this, cx| this.start_sketch(first, window, cx))
        });
        cx.run_until_parked();
        let mut canvas = gpui_kit::Bounds::default();
        act(window, cx, |window, _| canvas = window.find(("drawing-canvas", key(first))).bounds());
        assert!(near(canvas.size.height.into(), 240.), "{canvas:?}");
        act(window, cx, |window, cx| {
            let at = |x: f32, y: f32| gpui_kit::point(canvas.right() - px(x), canvas.top() + px(y));
            window.drag(at(60., 50.), at(20., 100.), cx);
        });
        let drawn = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(first).unwrap().content.clone()));
        let drawing = kastalia_ink::Drawing::parse(drawn.trim_start_matches("```drawing\n").trim_end_matches("\n```"));
        assert!(near(drawing.width, canvas.size.width.into()) && drawing.height == 240., "{drawn}");
        assert!((drawing.strokes().next().unwrap().points[0].x - (drawing.width - 60.)).abs() < 2., "it is drawn where pressed: {drawn}");
        let mut after = gpui_kit::Bounds::default();
        act(window, cx, |window, _| after = window.find(("drawing-canvas", key(first))).bounds());
        assert!(near(after.size.height.into(), canvas.size.height.into()), "nothing moves when the first stroke ends: {after:?}");
        act(window, cx, |window, cx| window.press("escape", cx));

        // In a Narrow Window With Large Text the Code Box Still Holds Its Toolbar, in Its Middle
        write("```d2\na -> b\n```", &outliner, cx);
        act(window, cx, |window, _| window.resize(size(px(900.), px(800.))));
        act(window, cx, {
            let outliner = outliner.clone();
            move |window, cx| outliner.update(cx, |this, cx| this.set_zoom(1.5, window, cx))
        });
        act(window, cx, |window, _| column = window.find(("diagram", key(first))).bounds());
        act(window, cx, {
            let outliner = outliner.clone();
            move |window, cx| outliner.update(cx, |this, cx| this.edit(first, super::Caret::End, window, cx))
        });
        let mut bar = gpui_kit::Bounds::default();
        act(window, cx, |window, _| bar = window.find("code-bar").bounds());
        assert!(near(bar.center().x.into(), column.center().x.into()), "{bar:?} {column:?}");
        assert!(bar.left() >= column.left() && bar.right() <= column.right(), "{bar:?} {column:?}");
    }

    #[gpui_kit::test]
    fn code_blocks_name_their_language_in_the_code_box(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));
        act(window, cx, |window, cx| window.input("/code-block", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        act(window, cx, |window, cx| window.input("let x = 1;", cx));
        outliner.read_with(cx, |this, cx| {
            assert!(this.code_box.open.is_some());
            assert_eq!(this.editor.read(cx).value().as_ref(), "```\nlet x = 1;\n```");
        });
        act(window, cx, {
            let outliner = outliner.clone();
            move |window, cx| {
                let field = outliner.read(cx).code_box.language.clone();
                field.update(cx, |field, cx| field.focus(window, cx));
            }
        });
        act(window, cx, |window, cx| window.input("rust", cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(first), "moving to the language field keeps the block edited");
            assert_eq!(this.editor.read(cx).value().as_ref(), "```rust\nlet x = 1;\n```");
        });
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.editing, None);
            assert_eq!(this.workspace.read(|graph| graph.node(first).unwrap().content.clone()), "```rust\nlet x = 1;\n```");
        });
    }

    /// Click a time at the start of the block, just past the bullet.
    pub(crate) fn click_timestamp(window: &mut Window, block: NodeId, cx: &mut App) {
        let row = ("block", key(block));
        let bounds = window.find(row).bounds();
        let bullet = window.within(row).find("bullet").bounds();
        let offset = gpui_kit::point(bullet.right() - bounds.left() + px(12.), bullet.center().y - bounds.top());
        window.click_at(row, offset, cx);
    }

    #[gpui_kit::test]
    fn timestamp_leaves_the_caret_inside_the_call(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let block = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        act(window, cx, |window, cx| window.click(("block", key(block)), cx));
        act(window, cx, |window, cx| window.input("/timestamp", cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        act(window, cx, |window, cx| window.input("12:34", cx));
        outliner.read_with(cx, |this, cx| assert_eq!(this.editor.read(cx).value().as_ref(), "#time(12:34)"));
    }

    #[gpui_kit::test]
    fn recording_picks_keep_their_order_and_undo_together(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let folder = tempfile::tempdir().unwrap();
        let paths: Vec<_> =
            ["one.OGG", "two.mp4", "three.png", "four.flac", "five.mov"].iter().map(|name| folder.path().join(name)).collect();
        for path in &paths {
            std::fs::write(path, path.to_string_lossy().as_bytes()).unwrap();
        }
        let block = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        for (kind, expected, wrong) in [(FileKind::Audio, ["one.OGG", "four.flac"], 1), (FileKind::Video, ["two.mp4", "five.mov"], 0)] {
            act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.attach_picks(block, &paths, kind, window, cx)));
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    assert!(this.notice.as_ref().unwrap().contains("File (/file)"));
                    this.attach_picks(block, std::slice::from_ref(&paths[wrong]), kind, window, cx);
                    assert!(this.notice.as_ref().unwrap().contains("No files were added."));
                    this.workspace.read(|graph| {
                        let names: Vec<_> = file_block::files(graph.node(block).unwrap()).into_iter().map(|file| file.name).collect();
                        assert_eq!(names, expected);
                    });
                    this.history(true, window, cx);
                    assert!(this.workspace.read(|graph| graph.node(block).unwrap().content.is_empty()));
                })
            });
        }
    }

    #[gpui_kit::test]
    fn dropped_files_join_the_text_and_leave_it_one_by_one(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let folder = tempfile::tempdir().unwrap();
        let paths: Vec<std::path::PathBuf> = ["notes.txt", "data.csv"].iter().map(|name| folder.path().join(name)).collect();
        for path in &paths {
            std::fs::write(path, format!("bytes of {}", path.display())).unwrap();
        }
        let block = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        outliner.update(cx, |this, _| this.workspace.apply(EditBlock { block, content: "Numbers".into() }).unwrap());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.attach_paths(block, &paths, window, cx)));
        let held = |cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| this.workspace.read(|graph| file_block::files(graph.node(block).unwrap())))
        };
        let content = |cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(block).unwrap().content.clone()))
        };
        let files = held(cx);
        assert_eq!(files.iter().map(|file| file.name.as_str()).collect::<Vec<_>>(), ["notes.txt", "data.csv"], "in the order dropped");
        assert!(content(cx).starts_with("Numbers\n#file("), "on a line under the words: {}", content(cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.notice.as_deref(), Some("Added 2 files."));
            assert_eq!(this.workspace.blobs().get(&files[0].hash).unwrap(), format!("bytes of {}", paths[0].display()).as_bytes());
        });
        let both = content(cx);
        let remove = crate::files::FileCommand::Delete;
        let holder = crate::files::Holder::Text(block);
        for file in &files {
            act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.run_file_command(holder, file, remove, window, cx)));
        }
        assert_eq!(content(cx), "Numbers", "the words stay");
        for _ in 0..2 {
            act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.history(true, window, cx)));
        }
        assert_eq!(content(cx), both, "undo brings the files back");
        // Deleting the File That Is All of a Block Deletes the Block.
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                this.workspace
                    .apply(EditBlock {
                        block,
                        content: InlineFile::new(files[0].clone()).markup(),
                    })
                    .unwrap();
                this.run_file_command(holder, &files[0], remove, window, cx);
                assert!(this.workspace.read(|graph| graph.node(block).is_none()));
            })
        });
    }

    #[gpui_kit::test]
    fn deleting_a_graph_waits_until_the_app_is_free(cx: &mut TestAppContext) {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let (window, outliner) = open(cx);
        outliner.update(cx, |this, _| {
            this.registry.add("Old", std::path::Path::new("/graphs/old/graph.db")).unwrap();
        });
        for fails in [true, false] {
            let asked = Arc::new(AtomicBool::new(false));
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    let seen = asked.clone();
                    let trash = move |graph: &kastalia_registry::Graph| {
                        assert_eq!(graph.name, "Old");
                        seen.store(true, Ordering::SeqCst);
                        if fails { Err(kastalia_registry::Error::Trash("busy".into())) } else { Ok(Vec::new()) }
                    };
                    this.delete_graph_with("old", "Gone.".into(), trash, cx);
                    assert!(!asked.load(Ordering::SeqCst), "the system is not called while the app is borrowed");
                    this.switch_graph("Old", window, cx);
                    assert_eq!(this.status.as_deref(), Some("Old is being deleted."), "a graph on its way out is not opened");
                });
            });
            cx.run_until_parked();
            assert!(asked.load(Ordering::SeqCst));
            outliner.read_with(cx, |this, _| {
                assert_eq!(this.registry.get("Old").is_some(), fails, "a graph that cannot be deleted stays listed");
                assert!(this.busy.is_empty());
                assert_eq!(this.notice.as_deref() == Some("Gone."), !fails);
            });
        }
    }

    #[gpui_kit::test]
    fn opening_a_file_waits_until_the_app_is_free(cx: &mut TestAppContext) {
        use crate::system::Opening;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let (window, outliner) = open(cx);
        let path = std::env::temp_dir().join(format!("kastalia-open-{}.txt", std::process::id()));
        std::fs::write(&path, b"opened bytes").unwrap();
        let block = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| this.attach_paths(block, std::slice::from_ref(&path), window, cx));
        });
        std::fs::remove_file(&path).ok();
        let file = outliner.read_with(cx, |this, _| this.workspace.read(|graph| file_block::file_of(graph.node(block).unwrap()).unwrap()));
        let name = file.name.clone();
        for (result, status) in [(Opening::Failed, Some(format!("The system could not open {name}."))), (Opening::Done, None)] {
            let asked = Arc::new(AtomicBool::new(false));
            outliner.update(cx, |this, cx| {
                let (seen, name) = (asked.clone(), name.clone());
                let opener = move |path: &std::path::Path| {
                    assert_eq!(path.file_name().unwrap().to_str(), Some(name.as_str()), "the copy has the file's own name");
                    seen.store(true, Ordering::SeqCst);
                    result
                };
                this.open_file_with(&file, opener, cx);
                assert!(!asked.load(Ordering::SeqCst), "the system is not called while the app is borrowed");
            });
            cx.run_until_parked();
            assert!(asked.load(Ordering::SeqCst));
            outliner.read_with(cx, |this, _| assert_eq!(this.status.as_deref(), status.as_deref()));
        }
    }

    #[gpui_kit::test]
    fn typed_markers_and_ctrl_enter_make_tasks_that_log_time(cx: &mut TestAppContext) {
        use kastalia_domain::task::{Status, Task};
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        let task = |outliner: &Entity<Outliner>, cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(first).and_then(Task::of)))
        };
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));

        // Typing a Marker Makes the Block a Task and Leaves Only the Text
        act(window, cx, |window, cx| window.input("TODO buy milk", cx));
        assert_eq!(task(&outliner, cx).map(|task| task.status), Some(Status::Todo));
        outliner.read_with(cx, |this, cx| assert_eq!(this.editor.read(cx).value().as_ref(), "buy milk"));

        // Ctrl+Enter Moves It to Doing, Which Starts the Clock, Then to Done, Which Stops It
        act(window, cx, |window, cx| window.press("secondary-enter", cx));
        let doing = task(&outliner, cx).unwrap();
        assert_eq!(doing.status, Status::Doing);
        assert!(doing.running().is_some(), "doing starts a clock");
        act(window, cx, |window, cx| window.press("secondary-enter", cx));
        let done = task(&outliner, cx).unwrap();
        assert_eq!(done.status, Status::Done);
        assert!(done.running().is_none() && done.clocks.len() == 1, "done stops it");
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.workspace.read(|graph| graph.node(first).unwrap().content.clone()), "buy milk");
        });

        // One Undo Takes Back the Status With the Clock It Stopped
        act(window, cx, |window, cx| window.press("escape", cx));
        act(window, cx, |window, cx| window.press(&secondary("z"), cx));
        let undone = task(&outliner, cx).unwrap();
        assert_eq!(undone.status, Status::Doing);
        assert!(undone.running().is_some());

        // The Tasks View Lists It
        act(window, cx, |window, cx| window.press("alt-6", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Tasks));
    }

    #[gpui_kit::test]
    fn vim_mode_moves_between_blocks_and_edits_them_from_normal_mode(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (today, first) = outliner.update(cx, |this, cx| {
            this.set_vim(true, cx);
            let today = this.workspace.today().unwrap();
            (today, this.workspace.read(|graph| graph.node(today).unwrap().children[0]))
        });
        let content = |cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| {
                this.workspace.read(|graph| {
                    graph.node(today).unwrap().children.iter().map(|id| graph.node(*id).unwrap().content.clone()).collect::<Vec<_>>()
                })
            })
        };
        let selected = |cx: &mut TestAppContext| outliner.read_with(cx, |this, _| this.selection.map(|selection| selection.head));

        // j Selects the First Block; i Edits It, and Letters Typed There Are Text
        act(window, cx, |window, cx| window.press("j", cx));
        assert_eq!(selected(cx), Some(first));
        act(window, cx, |window, cx| window.press("i", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.editing, Some(first), "insert mode"));
        act(window, cx, |window, cx| window.input("jk", cx));
        // Escape Returns to Normal Mode With the Block Selected; o Opens a Block Below
        act(window, cx, |window, cx| window.press("escape", cx));
        assert_eq!(selected(cx), Some(first));
        act(window, cx, |window, cx| window.press("o", cx));
        act(window, cx, |window, cx| window.input("second", cx));
        act(window, cx, |window, cx| window.press("escape", cx));
        assert_eq!(content(cx), ["jk", "second"]);

        // k Moves Up, dd Deletes, u Undoes, G Jumps to the Last Block
        act(window, cx, |window, cx| window.press("k", cx));
        assert_eq!(selected(cx), Some(first));
        act(window, cx, |window, cx| {
            window.press("d", cx);
            window.press("d", cx);
        });
        assert_eq!(content(cx), ["second"]);
        act(window, cx, |window, cx| window.press("u", cx));
        assert_eq!(content(cx), ["jk", "second"]);
        act(window, cx, |window, cx| window.press("shift-g", cx));
        let last = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(today).unwrap().children[1]));
        assert_eq!(selected(cx), Some(last));

        // The Menu and Settings Turn It Off; Then j Does Nothing
        let menus = outliner.read_with(cx, |this, _| crate::menu::Menus::standard(&this.settings));
        assert!(menus.commands().iter().any(|(name, _, _)| name == "Vim Mode"));
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::vim::ToggleVimMode), cx));
        outliner.read_with(cx, |this, _| assert!(!this.settings.editor.vim));
        act(window, cx, |window, cx| window.press("escape", cx));
        act(window, cx, |window, cx| window.press("j", cx));
        assert_eq!(selected(cx), None, "without Vim mode, j is no command");
    }

    #[gpui_kit::test]
    fn a_page_switches_to_document_layout_and_back_in_one_undo(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let page = outliner.update(cx, |this, _| this.workspace.page("Essay").unwrap());
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::document::ToggleDocumentLayout), cx));
        outliner.read_with(cx, |this, _| assert!(!this.is_document(page), "only an open page switches"));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::document::ToggleDocumentLayout), cx));
        outliner.read_with(cx, |this, _| {
            assert!(this.is_document(page));
            let first = this.workspace.read(|graph| graph.node(page).unwrap().children[0]);
            assert!(this.workspace.read(|graph| graph.in_document(first)), "its blocks show as paragraphs");
        });
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::app::UndoEdit), cx));
        outliner.read_with(cx, |this, _| assert!(!this.is_document(page), "one undo brings the outline back"));
    }

    #[gpui_kit::test]
    fn page_settings_edit_the_page_and_its_attributes(cx: &mut TestAppContext) {
        use gpui_kit::component::input::InputEvent;
        use kastalia_domain::graph::PropertyKind;
        let (window, outliner) = open(cx);
        let page = outliner.update(cx, |this, _| this.workspace.page("Acme").unwrap());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::page_settings::OpenPageSettings), cx));
        act(window, cx, |window, cx| assert!(window.has_active_dialog(cx), "View > Page Settings opens the dialog"));
        let typed = |field: &str, text: &str, window: &mut Window, cx: &mut App| {
            outliner.update(cx, |this, cx| {
                let input = match field {
                    "description" => this.page_form.description.clone(),
                    "tags" => this.page_form.tags.clone(),
                    "aliases" => this.page_form.aliases.clone(),
                    "key" => this.page_form.new_key.clone(),
                    _ => this.page_form.new_value.clone(),
                };
                input.update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
                this.on_page_field(&input, &InputEvent::PressEnter { secondary: false, shift: false }, window, cx);
            });
        };
        act(window, cx, |window, cx| {
            typed("description", "A client", window, cx);
            typed("tags", "client, #active", window, cx);
            typed("aliases", "ACME Corp", window, cx);
        });
        outliner.read_with(cx, |this, _| {
            this.workspace.read(|graph| {
                let node = graph.node(page).unwrap();
                assert_eq!(node.properties[kastalia_domain::metadata::DESCRIPTION].value, "A client");
                assert_eq!(kastalia_domain::metadata::tags(node), ["active", "client"], "tags list in order");
                assert_eq!(graph.find_alias("acme corp"), Some(page));
            })
        });
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, _| this.page_form.new_kind = PropertyKind::Number);
            typed("key", "Budget", window, cx);
            typed("value", "lots", window, cx);
        });
        outliner.read_with(cx, |this, _| {
            assert!(this.page_form.error.is_some(), "a number attribute refuses words");
            assert!(this.workspace.read(|graph| !graph.node(page).unwrap().properties.contains_key("budget")));
        });
        act(window, cx, |window, cx| typed("value", "1200", window, cx));
        outliner.read_with(cx, |this, _| {
            let budget = this.workspace.read(|graph| graph.node(page).unwrap().properties["budget"].clone());
            assert_eq!((budget.kind, budget.value.as_str()), (PropertyKind::Number, "1200"), "names are lowercased");
            assert!(this.page_form.error.is_none());
        });
        act(window, cx, |window, cx| window.close_dialog(cx));
        act(window, cx, |window, cx| window.dispatch_action(Box::new(crate::app::UndoEdit), cx));
        outliner.read_with(cx, |this, _| {
            assert!(this.workspace.read(|graph| !graph.node(page).unwrap().properties.contains_key("budget")), "Undo takes it back");
        });
    }

    #[gpui_kit::test]
    fn the_graph_names_its_own_task_statuses_and_done_records_the_day(cx: &mut TestAppContext) {
        use kastalia_domain::task::Status;
        let (window, outliner) = open(cx);
        let first = outliner.update(cx, |this, cx| {
            this.set_statuses("Todo, Delegated, Doing, Done, Canceled", cx);
            let today = this.workspace.today().unwrap();
            this.workspace.read(|graph| graph.node(today).unwrap().children[0])
        });
        let task = |cx: &mut TestAppContext| outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.task(first)));
        act(window, cx, |window, cx| window.click(("block", key(first)), cx));

        // A Typed Marker May Name One of the Graph's Own Statuses
        act(window, cx, |window, cx| window.input("DELEGATED call Ana", cx));
        let delegated = task(cx).unwrap();
        assert_eq!((delegated.label.as_str(), delegated.status), ("Delegated", Status::Todo));
        outliner.read_with(cx, |this, cx| assert_eq!(this.editor.read(cx).value().as_ref(), "call Ana"));

        // Ctrl+Enter Walks the Graph's List to Done, Which Records the Day
        act(window, cx, |window, cx| window.press("secondary-enter", cx));
        assert_eq!(task(cx).unwrap().status, Status::Doing);
        act(window, cx, |window, cx| window.press("secondary-enter", cx));
        let done = task(cx).unwrap();
        assert_eq!(done.status, Status::Done);
        assert_eq!(done.completed, Some(crate::tasks::today_text()));

        // A Click on the Marker Reopens It at the First Status and Clears the Day
        act(window, cx, |window, cx| window.press("escape", cx));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.advance_task(first, window, cx)));
        let reopened = task(cx).unwrap();
        assert_eq!((reopened.state.as_str(), reopened.completed), ("todo", None));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.advance_task(first, window, cx)));
        assert_eq!(task(cx).unwrap().state, "delegated");

        // The Tasks View Groups by the Graph's Status Names, and the Dialog Edits the List
        act(window, cx, |window, cx| window.press("alt-6", cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.route, Route::Tasks));
        act(window, cx, |window, cx| window.click("edit-statuses", cx));
        act(window, cx, |window, cx| {
            window.press(&secondary("a"), cx);
            window.input("Todo, Blocked, Doing, Done", cx);
            window.press("enter", cx);
        });
        let workflow = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.workflow()));
        assert_eq!(workflow.states[1].label, "Blocked");
        let kept = task(cx).unwrap();
        assert_eq!((kept.label.as_str(), kept.status), ("delegated", Status::Todo), "a removed status keeps its text and counts as open");
    }

    #[gpui_kit::test]
    fn deleting_a_page_asks_first_leaves_its_view_and_undo_brings_it_back(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let page = outliner.update(cx, |this, _| {
            let today = this.workspace.today().unwrap();
            let block = this.workspace.read(|graph| graph.node(today).unwrap().children[0]);
            this.workspace.apply(EditBlock { block, content: "see [[Project]]".into() }).unwrap();
            this.workspace.page("Project").unwrap()
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.confirm_delete_page(page, window, cx)));
        outliner.read_with(cx, |this, _| {
            let impact = this.deletion_impact(page).unwrap();
            assert_eq!((impact.blocks, impact.references, impact.referencing_pages, impact.today), (1, 1, 1, false));
            assert!(this.workspace.read(|graph| graph.node(page).is_some()), "nothing is deleted before the user confirms");
        });
        act(window, cx, |window, cx| {
            assert!(window.has_active_dialog(cx), "deleting a page asks first");
            window.close_dialog(cx);
        });

        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.delete_page(page, window, cx)));
        outliner.read_with(cx, |this, _| {
            assert!(this.workspace.read(|graph| graph.node(page).is_none() && graph.tombstone(page).is_some()));
            assert_eq!(this.route, Route::Journals, "the deleted page's view closes");
            assert!(this.workspace.index().find_page("Project").is_none(), "Recent and Favorites list only live pages");
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.history(true, window, cx)));
        outliner.read_with(cx, |this, _| assert!(this.workspace.read(|graph| graph.node(page).is_some()), "undo brings the page back"));
    }

    /// A page titled `title` holding top-level blocks with `texts`, then `child` under the last one.
    fn outline_page(
        outliner: &Entity<Outliner>, title: &str, texts: &[&str], child: &str, cx: &mut TestAppContext,
    ) -> (NodeId, Vec<NodeId>) {
        outliner.update(cx, |this, _| {
            let page = this.workspace.page(title).unwrap();
            let first = this.workspace.read(|graph| graph.node(page).unwrap().children[0]);
            this.workspace.apply(EditBlock { block: first, content: texts[0].into() }).unwrap();
            let mut blocks = vec![first];
            for text in &texts[1..] {
                let block = this.workspace.allocate();
                let order = this.workspace.read(|graph| graph.order_at(page, blocks.len(), None));
                this.workspace
                    .apply(InsertBlock {
                        block,
                        parent: page,
                        order,
                        content: (*text).into(),
                    })
                    .unwrap();
                blocks.push(block);
            }
            let parent = *blocks.last().unwrap();
            let block = this.workspace.allocate();
            let order = this.workspace.read(|graph| graph.order_at(parent, 0, None));
            this.workspace
                .apply(InsertBlock {
                    block,
                    parent,
                    order,
                    content: child.into(),
                })
                .unwrap();
            blocks.push(block);
            (page, blocks)
        })
    }

    fn outline_shape(outliner: &Entity<Outliner>, page: NodeId, cx: &mut TestAppContext) -> Vec<(String, usize)> {
        outliner.read_with(cx, |this, _| {
            this.workspace
                .read(|graph| graph.visible(page).into_iter().map(|(id, depth)| (graph.node(id).unwrap().content.clone(), depth)).collect())
        })
    }

    #[gpui_kit::test]
    fn backspace_at_the_start_deletes_an_empty_block_above_then_joins_keeping_children(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Joins", &["x", "", "b"], "c", cx);
        let [x, _, b, _] = blocks[..] else { unreachable!() };
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(b, Caret::Start, window, cx)));
        act(window, cx, |window, cx| window.press("backspace", cx));
        assert_eq!(outline_shape(&outliner, page, cx), [("x".into(), 0), ("b".into(), 0), ("c".into(), 1)], "the empty block above goes");
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(b), "the block stays edited");
            assert_eq!(this.editor.read(cx).cursor(), 0);
        });
        act(window, cx, |window, cx| window.press("backspace", cx));
        assert_eq!(outline_shape(&outliner, page, cx), [("xb".into(), 0), ("c".into(), 1)], "the text joins and the child stays in sight");
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(x));
            assert_eq!(this.editor.read(cx).cursor(), 1, "the caret sits where the texts meet");
        });
        act(window, cx, |window, cx| window.dispatch_action(Box::new(UndoEdit), cx));
        assert_eq!(outline_shape(&outliner, page, cx), [("x".into(), 0), ("b".into(), 0), ("c".into(), 1)], "one undo splits them again");
    }

    #[gpui_kit::test]
    fn ctrl_a_selects_the_text_then_every_block_on_the_page(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "All", &["one", "two"], "three", cx);
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(blocks[0], Caret::End, window, cx)));
        act(window, cx, |window, cx| window.press(&secondary("a"), cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(blocks[0]), "the first press stays in the block");
            assert_eq!(this.editor.read(cx).selected_range(), 0..3, "and selects its text");
        });
        act(window, cx, |window, cx| window.press(&secondary("a"), cx));
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.editing, None);
            assert_eq!(this.selected(), blocks, "the second press selects every block on the page");
        });
        // Shift+Tab Then Acts on Them All: Nothing Moves, as They Are Already at the Top Level.
        act(window, cx, |window, cx| window.press("shift-tab", cx));
        assert_eq!(outline_shape(&outliner, page, cx), [("one".into(), 0), ("two".into(), 0), ("three".into(), 1)]);
    }

    #[gpui_kit::test]
    fn the_bullet_menu_indents_outdents_and_moves_and_bullets_drag(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Moves", &["a", "b"], "c", cx);
        let [a, b, c] = blocks[..] else { unreachable!() };
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.shift_block(c, true, window, cx)));
        assert_eq!(outline_shape(&outliner, page, cx), [("a".into(), 0), ("b".into(), 0), ("c".into(), 0)], "Outdent");
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.shift_block(b, false, window, cx)));
        assert_eq!(outline_shape(&outliner, page, cx), [("a".into(), 0), ("b".into(), 1), ("c".into(), 0)], "Indent");
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.move_block(c, -1, window, cx)));
        assert_eq!(outline_shape(&outliner, page, cx), [("c".into(), 0), ("a".into(), 0), ("b".into(), 1)], "Move Up");
        act(window, cx, |_, cx| {
            outliner.update(cx, |this, cx| this.clear_selection(cx));
        });

        // Dragging a's Bullet Onto the Top Half of c Puts It, With Its Child, Before c.
        act(window, cx, |window, cx| {
            let bullet = window.within(("block", key(a))).find("bullet").bounds();
            let target = window.find(("block", key(c))).bounds();
            window.drag(bullet.center(), gpui_kit::point(target.center().x, target.top() + px(3.)), cx);
        });
        assert_eq!(outline_shape(&outliner, page, cx), [("a".into(), 0), ("b".into(), 1), ("c".into(), 0)], "drag before");
    }

    #[gpui_kit::test]
    fn the_quiet_bullet_and_label_of_a_layout_still_take_clicks(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Side by Side", &["#columns(2)"], "left", cx);
        let layout = blocks[0];
        let cell = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(layout).unwrap().children[0]));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));

        // The Label, Out of Sight Until Hovered, Still Opens the Call to Edit.
        act(window, cx, |window, cx| {
            let (row, column) = (window.find(("block", key(layout))).bounds(), window.find(("block", key(cell))).bounds());
            assert!(column.top() - row.top() < px(16.), "the columns start on the layout's own line");
            // Near Its Start, as Its End Is the Button That Adds a Column.
            window.click_at(("layout-head", key(layout)), gpui_kit::point(px(8.), px(8.)), cx);
        });
        outliner.read_with(cx, |this, _| assert_eq!(this.editing, Some(layout)));

        // The Column's Bullet Still Zooms Into Its Block.
        act(window, cx, |window, cx| window.within(("block", key(cell))).click("bullet", cx));
        outliner.read_with(cx, |this, _| assert!(matches!(this.route, Route::Block(block) if block == cell)));
    }

    #[gpui_kit::test]
    fn the_label_of_a_layout_in_a_column_is_clear_of_the_outer_layouts(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Nested", &["#columns(2)"], "#columns(2)", cx);
        let outer = blocks[0];
        let inner = outliner.update(cx, |this, _| {
            let inner = this.workspace.read(|graph| graph.node(outer).unwrap().children[0]);
            let block = this.workspace.allocate();
            let order = this.workspace.read(|graph| graph.order_at(inner, 0, None));
            this.workspace
                .apply(InsertBlock {
                    block,
                    parent: inner,
                    order,
                    content: "inside".into(),
                })
                .unwrap();
            inner
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));

        act(window, cx, |window, cx| {
            let (outer, inner) = (("layout-head", key(outer)), ("layout-head", key(inner)));
            assert!(window.find(inner).bounds().top() > window.find(outer).bounds().bottom(), "the labels do not overlap");
            window.click_at(inner, gpui_kit::point(px(8.), px(8.)), cx);
        });
        outliner.read_with(cx, |this, _| assert_eq!(this.editing, Some(inner)));
    }

    #[gpui_kit::test]
    fn a_pasted_image_goes_in_at_the_caret_and_is_described_in_place(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Pictures", &["above", "left right"], "", cx);
        let block = blocks[1];
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(block, Caret::At(4), window, cx)));
        copy_picture(2, 2, cx);
        act(window, cx, |window, cx| window.press(&secondary("v"), cx));
        act(window, cx, |window, cx| window.input("!", cx));
        let value = |cx: &mut TestAppContext| outliner.read_with(cx, |this, cx| this.editor.read(cx).value().to_string());
        let written = value(cx);
        let (range, held) = file_block::spans(&written).remove(0);
        assert_eq!((&written[..range.start], &written[range.end..]), ("left ", "! right"), "typing goes on after the image");
        assert!(held.file.name.starts_with("Pasted Image"));

        // Its Name and Caption Change While the Block Is Edited, and the Caret Stays by the Image.
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| this.describe_file(block, &held.file.hash, "valley.png", "The valley", window, cx))
        });
        outliner.read_with(cx, |this, _| {
            assert_eq!(this.editing, Some(block));
            let found = this.workspace.read(|graph| file_block::find(graph.node(block).unwrap(), &held.file.hash)).unwrap();
            assert_eq!((found.file.name.as_str(), found.caption.as_deref()), ("valley.png", Some("The valley")));
        });
        assert!(value(cx).contains("valley.png"), "the editor shows the new name");
    }

    /// Puts a white image `width` by `height` pixels on the clipboard.
    fn copy_picture(width: u32, height: u32, cx: &mut TestAppContext) {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(width, height, image::Rgba([255; 4])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let picture = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png.into_inner());
        cx.update(|cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&picture)));
    }

    #[gpui_kit::test]
    fn the_caret_goes_around_a_file_and_the_keys_move_it_like_text(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Files", &["plan"], "", cx);
        let block = blocks[0];
        let file = outliner.update(cx, |this, _| {
            // Without Children, a Split Makes the Next Block a Sibling.
            let child = this.workspace.read(|graph| graph.node(block).unwrap().children[0]);
            this.workspace.apply(kastalia_domain::DeleteBlock { block: child }).unwrap();
            let file = kastalia_runtime::store_bytes(this.workspace.blobs(), "plan.pdf", b"%PDF").unwrap();
            this.workspace.place_stored(block, Some(4), vec![file]).unwrap();
            this.workspace.read(|graph| file_block::file_of(graph.node(block).unwrap()).unwrap())
        });
        let call = InlineFile::new(file).markup();
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        let texts = |cx: &mut TestAppContext| -> Vec<String> {
            outliner.read_with(cx, |this, _| {
                this.workspace.read(|graph| {
                    let children = &graph.node(page).unwrap().children;
                    children.iter().map(|id| graph.node(*id).unwrap().content.clone()).collect()
                })
            })
        };
        let cursor = |cx: &mut TestAppContext| outliner.read_with(cx, |this, cx| this.editor.read(cx).cursor());
        assert_eq!(texts(cx)[0], format!("plan {call}"));

        // The Card Shows at Rest, and a Click After It Puts the Caret There.
        act(window, cx, |window, cx| {
            let mut row = window.within(("block", key(block)));
            assert!(row.find(("file", 1usize)).bounds().size.width > px(40.));
            row.click(("line-end", 2usize), cx);
        });
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editing, Some(block));
            assert_eq!(this.editor.read(cx).tokens().len(), 1, "the editor holds it as one unit");
        });
        assert_eq!(cursor(cx), 5 + call.len());

        // One Step Left Passes the Whole File, and Enter There Moves It to a Block of Its Own.
        act(window, cx, |window, cx| window.press("left", cx));
        assert_eq!(cursor(cx), 5);
        act(window, cx, |window, cx| window.press("enter", cx));
        assert_eq!(texts(cx)[..2], ["plan ".to_owned(), call.clone()]);
        assert_eq!(cursor(cx), 0);

        // Backspace Before It Joins It to the Block Above Again, and Backspace After It Deletes It.
        act(window, cx, |window, cx| window.press("backspace", cx));
        assert_eq!(texts(cx)[0], format!("plan {call}"));
        act(window, cx, |window, cx| window.press("right", cx));
        assert_eq!(cursor(cx), 5 + call.len());
        act(window, cx, |window, cx| window.press("backspace", cx));
        outliner.read_with(cx, |this, cx| assert_eq!(this.editor.read(cx).value().as_ref(), "plan "));
        act(window, cx, |window, cx| window.press(&secondary("z"), cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editor.read(cx).value().as_ref(), format!("plan {call}"));
            assert_eq!(this.editor.read(cx).tokens().len(), 1, "undo brings the card back");
        });

        // A Press Left of a Card That Opens Its Block Puts the Caret Before It.
        let alone = outliner.update(cx, |this, cx| {
            cx.notify();
            this.workspace.add_files(page, &[("other.pdf".into(), b"%PDF".to_vec())]).unwrap()[0]
        });
        act(window, cx, |window, cx| window.within(("block", key(alone))).click(("line-start", 0usize), cx));
        outliner.read_with(cx, |this, _| assert_eq!(this.editing, Some(alone)));
        assert_eq!(cursor(cx), 0);
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(block, Caret::End, window, cx)));

        // Cut From One Block and Pasted Into Another, the File Goes Along Whole.
        act(window, cx, |window, cx| window.press("end", cx));
        act(window, cx, |window, cx| window.press("shift-left", cx));
        act(window, cx, |window, cx| window.press(&secondary("x"), cx));
        act(window, cx, |window, cx| window.press("enter", cx));
        act(window, cx, |window, cx| window.press(&secondary("v"), cx));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editor.read(cx).value().as_ref(), call);
            assert_eq!(this.editor.read(cx).tokens().len(), 1);
        });
    }

    #[gpui_kit::test]
    fn a_file_block_from_an_older_version_shows_and_edits_as_text(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Old", &["words"], "", cx);
        let block = blocks[0];
        let file = outliner.update(cx, |this, _| {
            this.workspace.attach(block, "old.txt", b"old").unwrap();
            this.workspace.read(|graph| graph.node(block).unwrap().files[0].clone())
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, _| {
            window.within(("block", key(block))).find(("file", 2usize));
        });
        let call = InlineFile::new(file).markup();
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(block, Caret::End, window, cx)));
        outliner.read_with(cx, |this, cx| {
            assert_eq!(this.editor.read(cx).value().as_ref(), format!("words\n{call}"));
            assert!(this.workspace.read(|graph| graph.node(block).unwrap().files.is_empty()));
        });
    }

    #[gpui_kit::test]
    fn shapes_are_drawn_resized_and_coloured_as_edits(cx: &mut TestAppContext) {
        use crate::drawing::Brush;
        use kastalia_ink::{Colour, Drawing, Item, Point, ShapeKind};
        let (window, outliner) = open(cx);
        let (_, blocks) = outline_page(&outliner, "Shapes", &["here"], "", cx);
        let block = blocks[0];
        outliner.update(cx, |this, _| {
            this.workspace.apply(kastalia_domain::edits::EditBlock { block, content: Drawing::new().fence() }).unwrap()
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.start_sketch(block, window, cx)));
        let items = |cx: &mut TestAppContext| {
            let content = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(block).unwrap().content.clone()));
            Drawing::parse(kastalia_domain::markup::fence(&content).unwrap().body).items
        };
        let drag = |brush: Brush, from: (f32, f32), to: (f32, f32), even: bool, cx: &mut TestAppContext| {
            let at = |(x, y): (f32, f32)| Point { x, y, pressure: 0.5 };
            outliner.update(cx, |this, cx| {
                this.drawing.sketch.as_mut().unwrap().brush = brush;
                this.sketch_press(at(from), cx);
                this.sketch_drag(at(to), px(0.), even, cx);
                this.sketch_release(cx);
            });
        };
        for (index, kind) in ShapeKind::ALL.into_iter().enumerate() {
            let left = 20. + index as f32 * 150.;
            drag(Brush::Shape(kind), (left, 20.), (left + 100., 80.), false, cx);
        }
        let shape = |item: &Item| match item {
            Item::Shape(shape) => shape.clone(),
            other => panic!("not a shape: {other:?}"),
        };
        let corners = |item: &Item| {
            let shape = shape(item);
            let ((ax, ay), (bx, by)) = (shape.from, shape.to);
            (ax.min(bx), ay.min(by), ax.max(bx), ay.max(by))
        };
        assert_eq!(items(cx).iter().map(|item| shape(item).kind).collect::<Vec<_>>(), ShapeKind::ALL);
        assert_eq!((shape(&items(cx)[0]).from, shape(&items(cx)[0]).to), ((20., 20.), (120., 80.)));

        // A Click Draws Nothing, and Shift Draws a Square.
        drag(Brush::Shape(ShapeKind::Rectangle), (300., 150.), (301., 150.), false, cx);
        assert_eq!(items(cx).len(), 4);
        drag(Brush::Shape(ShapeKind::Rectangle), (300., 120.), (360., 140.), true, cx);
        let (left, top, right, bottom) = corners(&items(cx)[4]);
        assert_eq!(right - left, bottom - top, "Shift keeps the sides equal");
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        assert_eq!(items(cx).len(), 4, "a shape is one undo step");

        // The Select Tool Picks a Shape by Its Line; Its Handle Resizes It and a Colour Colours It.
        drag(Brush::Select, (70., 20.), (70., 20.), false, cx);
        outliner.read_with(cx, |this, _| assert_eq!(this.drawing.sketch.as_ref().unwrap().selected, Some(0)));
        drag(Brush::Select, (120., 80.), (140., 100.), false, cx);
        let (left, top, right, bottom) = corners(&items(cx)[0]);
        assert_eq!((left, top, right, bottom), (20., 20., 140., 100.));
        outliner.update(cx, |this, cx| this.choose_colour(Colour::Blue, cx));
        assert_eq!(shape(&items(cx)[0]).colour, Colour::Blue);
        outliner.read_with(cx, |this, _| assert_eq!(this.drawing.sketch.as_ref().unwrap().brush, Brush::Select));
    }

    #[gpui_kit::test]
    fn arrows_are_drawn_point_by_point_until_enter(cx: &mut TestAppContext) {
        use crate::drawing::Brush;
        use kastalia_ink::{Colour, Drawing, Item, Point, Shape, ShapeKind};
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Curves", &["here", "after"], "", cx);
        let block = blocks[0];
        outliner.update(cx, |this, _| {
            this.workspace.apply(kastalia_domain::edits::EditBlock { block, content: Drawing::new().fence() }).unwrap()
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.start_sketch(block, window, cx)));
        outliner.update(cx, |this, _| this.drawing.sketch.as_mut().unwrap().brush = Brush::Shape(ShapeKind::Arrow));
        let shapes = |cx: &mut TestAppContext| -> Vec<Shape> {
            let content = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(block).unwrap().content.clone()));
            let drawing = Drawing::parse(kastalia_domain::markup::fence(&content).unwrap().body);
            drawing.items.into_iter().map(|item| if let Item::Shape(shape) = item { shape } else { panic!("a shape") }).collect()
        };
        let at = |x: f32, y: f32| Point { x, y, pressure: 0.5 };
        let click = |x: f32, y: f32, clicks: usize, cx: &mut TestAppContext| {
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    this.canvas_press(at(x, y), clicks, false, window, cx);
                    this.sketch_release(cx);
                })
            });
        };
        let hover = |x: f32, y: f32, cx: &mut TestAppContext| {
            outliner.update(cx, |this, cx| this.sketch_drag(at(x, y), px(0.), false, cx));
        };
        let press = |key: &str, cx: &mut TestAppContext| act(window, cx, |window, cx| window.press(key, cx));
        let placing = |cx: &mut TestAppContext| outliner.read_with(cx, |this, _| this.placing());

        // Each Click Adds a Point, the End Follows the Pointer, and Enter Stores What Is Shown.
        click(20., 200., 1, cx);
        click(120., 40., 1, cx);
        click(220., 200., 1, cx);
        hover(380., 60., cx);
        assert!(shapes(cx).is_empty(), "nothing is stored before Enter");
        press("enter", cx);
        let stored = shapes(cx);
        assert_eq!(stored.len(), 1);
        assert_eq!((stored[0].from, stored[0].to), ((20., 200.), (380., 60.)));
        assert_eq!(stored[0].through, [(120., 40.), (220., 200.)]);
        assert!(!placing(cx));
        outliner.read_with(cx, |this, _| assert!(this.drawing.sketch.is_some(), "Enter ends the arrow, not the drawing"));
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        assert!(shapes(cx).is_empty(), "the arrow is one undo step");

        // Backspace and Undo Take Back a Point, a Colour Colours It, and a Double Click Ends It There.
        for (x, y) in [(20., 200.), (120., 40.), (220., 200.), (300., 20.)] {
            click(x, y, 1, cx);
        }
        press("backspace", cx);
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        outliner.update(cx, |this, cx| this.choose_colour(Colour::Green, cx));
        click(200., 100., 1, cx);
        click(200., 100., 2, cx);
        let stored = shapes(cx).remove(0);
        assert_eq!((stored.through, stored.to, stored.colour), (vec![(120., 40.)], (200., 100.), Colour::Green));

        // Escape Drops It and Leaves the Drawing Open; Leaving the Drawing Keeps the Points Clicked.
        click(20., 20., 1, cx);
        click(60., 60., 1, cx);
        press("escape", cx);
        assert_eq!((shapes(cx).len(), placing(cx)), (1, false));
        outliner.read_with(cx, |this, _| assert!(this.drawing.sketch.is_some()));
        click(20., 20., 1, cx);
        press("backspace", cx);
        assert!(!placing(cx), "without its first point there is no arrow");
        click(20., 20., 1, cx);
        click(60., 60., 1, cx);
        hover(500., 10., cx);
        outliner.update(cx, |this, cx| this.stop_sketch(cx));
        let stored = shapes(cx).remove(1);
        assert_eq!((stored.from, stored.through, stored.to), ((20., 20.), Vec::new(), (60., 60.)));
    }

    #[gpui_kit::test]
    fn text_boxes_are_typed_in_place_and_stored_as_one_edit(cx: &mut TestAppContext) {
        use crate::drawing::Brush;
        use kastalia_ink::{Colour, Drawing, Item, Point, TextBox};
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Notes", &["here", "after"], "", cx);
        let block = blocks[0];
        outliner.update(cx, |this, _| {
            this.workspace.apply(kastalia_domain::edits::EditBlock { block, content: Drawing::new().fence() }).unwrap()
        });
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.start_sketch(block, window, cx)));
        let texts = |cx: &mut TestAppContext| -> Vec<TextBox> {
            let content = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(block).unwrap().content.clone()));
            let drawing = Drawing::parse(kastalia_domain::markup::fence(&content).unwrap().body);
            drawing.items.iter().filter_map(|item| if let Item::Text(text) = item { Some(text.clone()) } else { None }).collect()
        };
        let at = |x: f32, y: f32| Point { x, y, pressure: 0.5 };
        let press = |x: f32, y: f32, clicks: usize, cx: &mut TestAppContext| {
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    if !this.type_at(at(x, y), clicks, window, cx) {
                        this.sketch_press(at(x, y), cx);
                        this.sketch_release(cx);
                    }
                })
            });
        };

        // The Text Tool Opens a Field Where It Is Clicked; Nothing Is Stored Until It Ends.
        outliner.update(cx, |this, _| this.drawing.sketch.as_mut().unwrap().brush = Brush::Text);
        press(40., 60., 1, cx);
        act(window, cx, |window, cx| window.input("Spring \"here\"", cx));
        assert!(texts(cx).is_empty());
        act(window, cx, |window, cx| window.press("escape", cx));
        let stored = texts(cx);
        assert_eq!(stored.len(), 1);
        assert_eq!((stored[0].text.as_str(), stored[0].x), ("Spring \"here\"", 40.));
        outliner.read_with(cx, |this, _| {
            let sketch = this.drawing.sketch.as_ref().expect("Escape ends the typing, not the drawing");
            assert_eq!((sketch.selected, sketch.brush), (Some(0), Brush::Select));
        });

        // It Is Selected, So a Colour and a Size Apply to It.
        outliner.update(cx, |this, cx| {
            this.choose_colour(Colour::Green, cx);
            this.choose_text_size(32., cx);
        });
        let styled = texts(cx).remove(0);
        assert_eq!((styled.colour, styled.size), (Colour::Green, 32.));

        // A Double Click Types in It Again, and a Click Elsewhere Ends That Without Drawing.
        press(50., 60., 2, cx);
        outliner.read_with(cx, |this, cx| assert_eq!(this.drawing.text_box.state.read(cx).value().as_ref(), "Spring \"here\""));
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| this.drawing.text_box.state.update(cx, |field, cx| field.set_value("Source", window, cx)))
        });
        press(600., 200., 1, cx);
        assert_eq!(texts(cx).iter().map(|text| text.text.clone()).collect::<Vec<_>>(), ["Source"]);
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        assert_eq!(texts(cx)[0].text, "Spring \"here\"", "the typing is one undo step");

        // A Box Left Empty Is Not Kept, New or Not.
        outliner.update(cx, |this, _| this.drawing.sketch.as_mut().unwrap().brush = Brush::Text);
        press(400., 150., 1, cx);
        act(window, cx, |window, cx| window.press("escape", cx));
        assert_eq!(texts(cx).len(), 1);
        outliner.update(cx, |this, _| this.drawing.sketch.as_mut().unwrap().brush = Brush::Select);
        press(50., 60., 2, cx);
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| this.drawing.text_box.state.update(cx, |field, cx| field.set_value("", window, cx)))
        });
        act(window, cx, |window, cx| window.press("escape", cx));
        assert!(texts(cx).is_empty());

        // Leaving the Drawing While Typing Keeps the Text.
        outliner.update(cx, |this, _| this.drawing.sketch.as_mut().unwrap().brush = Brush::Text);
        press(40., 60., 1, cx);
        act(window, cx, |window, cx| window.input("Kept", cx));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(blocks[1], Caret::Start, window, cx)));
        assert_eq!(texts(cx)[0].text, "Kept");
    }

    #[gpui_kit::test]
    fn text_boxes_are_formatted_aligned_and_resized(cx: &mut TestAppContext) {
        use crate::drawing::Brush;
        use kastalia_ink::{Drawing, Item, Mark, Point, TextAlign, TextBox, TextPlace};
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Notes", &["here"], "", cx);
        let block = blocks[0];
        let start = Drawing::parse("size 720 240\ntext ink 20 100,60 200 \"Test Hello World\"").fence();
        outliner.update(cx, |this, _| this.workspace.apply(kastalia_domain::edits::EditBlock { block, content: start }).unwrap());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.start_sketch(block, window, cx)));
        let stored = |cx: &mut TestAppContext| -> TextBox {
            let content = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(block).unwrap().content.clone()));
            let drawing = Drawing::parse(kastalia_domain::markup::fence(&content).unwrap().body);
            let Some(Item::Text(text)) = drawing.items.into_iter().next() else { panic!("the text is kept") };
            text
        };
        let marked = |text: &TextBox, mark: Mark| {
            let marked = text.spans.iter().filter(|span| span.marks.has(mark));
            marked.map(|span| text.text[span.range.clone()].to_owned()).collect::<Vec<_>>()
        };
        let at = |x: f32, y: f32| Point { x, y, pressure: 0.5 };

        // The Shortcuts Format What Is Selected in the Field, and With Nothing Selected What Is Typed Next.
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                this.drawing.sketch.as_mut().unwrap().brush = Brush::Text;
                assert!(this.type_at(at(110., 70.), 1, window, cx));
            })
        });
        let select = |range: std::ops::Range<usize>, cx: &mut TestAppContext| {
            outliner.update(cx, |this, cx| this.drawing.text_box.state.update(cx, |field, cx| field.set_selected_range(range, cx)));
        };
        select(5..10, cx);
        act(window, cx, |window, cx| window.press(&secondary("b"), cx));
        act(window, cx, |window, cx| window.press(&secondary("i"), cx));
        select(16..16, cx);
        act(window, cx, |window, cx| window.press(&secondary("u"), cx));
        act(window, cx, |window, cx| window.input("!", cx));
        // The Bar's Buttons Leave the Field Focused.
        act(window, cx, |window, cx| window.click(("text-align", 1_usize), cx));
        // A Press Selects, and a Drag From It Extends What It Selected.
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.press_text(7, 2, false, window, cx)));
        let selected = |cx: &mut TestAppContext| outliner.read_with(cx, |this, cx| this.drawing.text_box.state.read(cx).selected_range());
        assert_eq!(selected(cx), 5..10);
        outliner.update(cx, |this, cx| this.drag_text(2, cx));
        assert_eq!(selected(cx), 2..10);
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.press_text(17, 1, false, window, cx)));
        act(window, cx, |window, cx| window.input("?", cx));
        act(window, cx, |window, cx| window.press("escape", cx));
        let text = stored(cx);
        assert_eq!((text.text.as_str(), text.align), ("Test Hello World!?", TextAlign::Center));
        assert_eq!(text.text.len(), 18);
        assert_eq!((marked(&text, Mark::Bold), marked(&text, Mark::Italic)), (vec!["Hello".to_owned()], vec!["Hello".to_owned()]));
        assert_eq!(marked(&text, Mark::Underline), ["!?"]);

        // The Selected Box Is Formatted Whole, and Again Takes It Off.
        act(window, cx, |window, cx| window.press(&secondary("b"), cx));
        assert_eq!(marked(&stored(cx), Mark::Bold).concat(), "Test Hello World!?");
        act(window, cx, |window, cx| window.press(&secondary("b"), cx));
        assert_eq!(marked(&stored(cx), Mark::Bold), Vec::<String>::new());
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        assert_eq!(marked(&stored(cx), Mark::Bold).concat(), "Test Hello World!?", "each is one undo step");

        // Its Lower Side Makes Room in It, in Which the Text Can Lie in the Middle.
        let drag = |from: (f32, f32), to: (f32, f32), cx: &mut TestAppContext| {
            outliner.update(cx, |this, cx| {
                let sketch = this.drawing.sketch.as_mut().unwrap();
                (sketch.selected, sketch.brush) = (Some(0), Brush::Select);
                this.sketch_press(at(from.0, from.1), cx);
                this.sketch_drag(at(to.0, to.1), px(0.), false, cx);
                this.sketch_release(cx);
            });
        };
        let bottom = text.y + text.height();
        drag((200., bottom + 4.), (200., bottom + 54.), cx);
        let taller = stored(cx);
        assert!((taller.height() - text.height() - 50.).abs() < 0.5, "{} from {}", taller.height(), text.height());
        act(window, cx, |window, cx| window.click(("text-place", 1_usize), cx));
        let middle = stored(cx);
        assert_eq!(middle.place, TextPlace::Middle);
        assert!((middle.text_top() - middle.y - 25.).abs() < 0.5);

        // Its Left Side Narrows It, and the Other One Stays.
        drag((96., middle.y + middle.height() / 2.), (196., 0.), cx);
        let narrow = stored(cx);
        assert_eq!((narrow.x.round(), narrow.width.round()), (200., 100.));
        assert!(narrow.lines().len() > 1);
    }

    #[gpui_kit::test]
    fn typing_in_a_text_box_ends_safely_wherever_it_is_left(cx: &mut TestAppContext) {
        use crate::drawing::Brush;
        use kastalia_ink::{Colour, Drawing, Item, Point, TextBox};
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Notes", &["here", "image"], "", cx);
        let block = blocks[0];
        let start = Drawing::parse("size 720 240\npen ink 2 300,100,0.5 340,100,0.5").fence();
        outliner.update(cx, |this, _| this.workspace.apply(kastalia_domain::edits::EditBlock { block, content: start }).unwrap());
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(blocks[1], Caret::End, window, cx)));
        copy_picture(400, 300, cx);
        act(window, cx, |window, cx| window.press(&secondary("v"), cx));
        let (file, hash) = outliner.read_with(cx, |this, _| {
            this.workspace.read(|graph| graph.nodes.iter().find_map(|(&id, node)| Some((id, file_block::file_of(node)?.hash))).unwrap())
        });
        let drawn = |cx: &mut TestAppContext| -> Drawing {
            let content = outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(block).unwrap().content.clone()));
            Drawing::parse(kastalia_domain::markup::fence(&content).unwrap().body)
        };
        let texts = |drawing: Drawing| -> Vec<TextBox> {
            drawing.items.into_iter().filter_map(|item| if let Item::Text(text) = item { Some(text) } else { None }).collect()
        };
        let type_at = |x: f32, y: f32, text: &str, cx: &mut TestAppContext| {
            act(window, cx, |window, cx| {
                outliner.update(cx, |this, cx| {
                    this.stop_typing(window, cx);
                    this.drawing.sketch.as_mut().unwrap().brush = Brush::Text;
                    assert!(this.type_at(Point { x, y, pressure: 0.5 }, 1, window, cx));
                })
            });
            act(window, cx, |window, cx| window.input(text, cx));
        };
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.start_sketch(block, window, cx)));

        // A Colour Chosen While Typing Is the Text's, and Choosing a Tool Gives the Keys Back to the Drawing.
        type_at(40., 60., "a\tb", cx);
        outliner.update(cx, |this, cx| this.choose_colour(Colour::Green, cx));
        act(window, cx, |window, cx| window.click("pen", cx));
        act(window, cx, |window, cx| {
            outliner.read_with(cx, |this, _| {
                assert!(this.focus.is_focused(window));
                assert_eq!(this.drawing.sketch.as_ref().unwrap().brush, Brush::Pen);
            })
        });
        let first = texts(drawn(cx)).remove(0);
        assert_eq!((first.text.as_str(), first.colour), ("a    b", Colour::Green), "a tab is the spaces it shows as");

        // A Box Starts Inside the Canvas, Which Grows Down to Hold the Text.
        type_at(300., 1., "top", cx);
        type_at(300., 239., "one\ntwo\nthree", cx);
        act(window, cx, |window, cx| assert!(outliner.update(cx, |this, cx| this.stop_typing(window, cx))));
        let drawing = drawn(cx);
        let [_, top, bottom] = &texts(drawing.clone())[..] else { panic!("three texts are kept") };
        assert_eq!(top.y, 0.);
        assert_eq!(bottom.y, 240. - 20. * TextBox::LINE_HEIGHT);
        assert_eq!(drawing.height, (bottom.y + bottom.height()).ceil());

        // Annotating an Image While Typing Keeps the Text.
        type_at(500., 60., "kept", cx);
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.annotate_image(file, &hash, window, cx)));
        outliner.read_with(cx, |this, _| assert_eq!(this.drawing.sketch.as_ref().map(|sketch| sketch.block), Some(file)));
        assert_eq!(texts(drawn(cx)).last().unwrap().text, "kept");
    }

    #[gpui_kit::test]
    fn images_follow_their_column_when_the_window_is_resized(cx: &mut TestAppContext) {
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Pictures", &["above"], "", cx);
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(blocks[0], Caret::End, window, cx)));
        copy_picture(2000, 400, cx);
        act(window, cx, |window, cx| window.press(&secondary("v"), cx));
        let (block, file) = outliner.read_with(cx, |this, _| {
            this.workspace.read(|graph| graph.nodes.iter().find_map(|(&id, node)| Some((id, file_block::file_of(node)?))).unwrap())
        });
        // No Other Input Comes After the Resize: the Image Is Laid Out Again by Itself.
        let mut widths = Vec::new();
        for width in [1300., 700., 1300.] {
            cx.simulate_window_resize(window.into(), size(px(width), px(900.)));
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, _| {
                let row = window.find(("block", key(block))).bounds();
                let picture = window.find(gpui_kit::SharedString::from(format!("picture-{}", file.id))).bounds();
                assert!(picture.right() <= row.right() + px(1.), "the image leaves its column at {width}: {picture:?} {row:?}");
                widths.push(f32::from(picture.size.width));
            })
            .unwrap();
        }
        assert!(widths[1] < widths[0] && (widths[2] - widths[0]).abs() < 1., "{widths:?}");
    }

    #[gpui_kit::test]
    fn images_are_annotated_without_changing_the_file(cx: &mut TestAppContext) {
        use kastalia_ink::{Drawing, Point};
        let (window, outliner) = open(cx);
        let (page, blocks) = outline_page(&outliner, "Pictures", &["above"], "", cx);
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.open(page, window, cx)));
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.edit(blocks[0], Caret::End, window, cx)));
        copy_picture(400, 40, cx);
        act(window, cx, |window, cx| window.press(&secondary("v"), cx));
        let (block, file) = outliner.read_with(cx, |this, _| {
            this.workspace.read(|graph| graph.nodes.iter().find_map(|(&id, node)| Some((id, file_block::file_of(node)?))).unwrap())
        });
        let content = |cx: &mut TestAppContext| {
            outliner.read_with(cx, |this, _| this.workspace.read(|graph| graph.node(block).unwrap().content.clone()))
        };
        let plain = content(cx);
        let drawn = |cx: &mut TestAppContext| {
            let held =
                outliner.read_with(cx, |this, _| this.workspace.read(|graph| file_block::find(graph.node(block).unwrap(), &file.hash)));
            held.unwrap().drawing.and_then(|body| Drawing::overlay(&body))
        };

        // Annotate Opens the Image on the Board, and Opening Alone Changes Nothing.
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.annotate_image(block, &file.hash, window, cx)));
        assert_eq!(content(cx), plain);
        let at = |x: f32, y: f32| Point { x, y, pressure: 0.5 };
        outliner.update(cx, |this, cx| {
            assert!(this.drawing.sketch.as_ref().is_some_and(|sketch| sketch.board.is_some()));
            this.sketch_press(at(20., 20.), cx);
            this.sketch_drag(at(120., 30.), px(0.), false, cx);
            this.sketch_release(cx);
        });
        let annotations = drawn(cx).expect("the stroke is stored on the file block");
        assert_eq!((annotations.width, annotations.height), (400., 40.), "the canvas is the image, however small");
        assert_eq!(annotations.items.len(), 1);
        outliner.read_with(cx, |this, _| {
            assert!(this.workspace.blobs().has(&file.hash).unwrap());
            assert_eq!(this.workspace.read(|graph| file_block::file_of(graph.node(block).unwrap())), Some(file.clone()));
            assert!(this.annotations(block, &file.hash).is_some());
        });

        // A Caption Keeps Them, an Image on the Clipboard Is Not Placed Among Them, and Escape Closes the Board.
        act(window, cx, |window, cx| {
            outliner.update(cx, |this, cx| {
                this.describe_file(block, &file.hash, "valley.png", "The valley", window, cx);
                assert!(!this.paste_picture(cx));
            })
        });
        assert_eq!(drawn(cx), Some(annotations.clone()));
        act(window, cx, |window, cx| window.press("escape", cx));
        outliner.read_with(cx, |this, _| assert!(this.drawing.sketch.is_none(), "annotations have no place but the board"));

        // In the Page They Lie Exactly Over the Picture.
        act(window, cx, |window, _| {
            let picture = window.find(gpui_kit::SharedString::from(format!("picture-{}", file.id))).bounds();
            let annotations = window.find(gpui_kit::SharedString::from(format!("annotations-{}", file.id))).bounds();
            assert!(picture.size.width > px(0.));
            assert_eq!(annotations, picture);
        });

        // Removing Them Leaves the Image and Its Caption, and Undo Brings Them Back.
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.remove_annotations(block, &file.hash, window, cx)));
        let held = InlineFile {
            caption: Some("The valley".into()),
            ..InlineFile::new(File {
                name: "valley.png".into(),
                ..file.clone()
            })
        };
        assert_eq!(content(cx), format!("above {}", held.markup()));
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        assert_eq!(drawn(cx), Some(annotations));

        // Undo While Annotating Takes Back a Stroke and Keeps the Board Open.
        act(window, cx, |window, cx| outliner.update(cx, |this, cx| this.annotate_image(block, &file.hash, window, cx)));
        outliner.update(cx, |this, cx| {
            this.sketch_press(at(200., 10.), cx);
            this.sketch_drag(at(300., 30.), px(0.), false, cx);
            this.sketch_release(cx);
        });
        assert_eq!(drawn(cx).unwrap().items.len(), 2);
        act(window, cx, |window, cx| window.dispatch_action(Box::new(super::UndoEdit), cx));
        assert_eq!(drawn(cx).unwrap().items.len(), 1);
        outliner.read_with(cx, |this, _| assert!(this.drawing.sketch.is_some()));

        // The Pointer Draws Beside the Image Too, and Fit Fills the Board With Both.
        let view =
            |cx: &mut TestAppContext| outliner.read_with(cx, |this, _| this.drawing.sketch.as_ref().unwrap().board.as_ref().unwrap().get());
        outliner.update(cx, |this, cx| this.zoom_board(None, cx));
        cx.run_until_parked();
        let filled = view(cx);
        assert!(filled.zoom > 1., "a small image fills the board: {filled:?}");
        act(window, cx, |window, cx| {
            let surface = window.find("whiteboard-surface").bounds();
            let on = |x: f32, y: f32| {
                gpui_kit::point(
                    surface.origin.x + px(filled.offset.0 + x * filled.zoom),
                    surface.origin.y + px(filled.offset.1 + y * filled.zoom),
                )
            };
            window.drag(on(50., 20.), on(50., 100.), cx);
        });
        let drawing = drawn(cx).unwrap();
        assert_eq!((drawing.width, drawing.height), (400., 40.), "the image keeps its size");
        let lowest = drawing.strokes().last().unwrap().points.iter().map(|point| point.y).fold(0., f32::max);
        assert!((lowest - 100.).abs() < 1., "{lowest}");
        outliner.update(cx, |this, cx| this.zoom_board(None, cx));
        assert!(view(cx).zoom <= filled.zoom);

        // The Page Shows the Notes in a Box Around the Picture, Which Keeps Its Shape.
        act(window, cx, |window, cx| window.press("escape", cx));
        act(window, cx, |window, _| {
            let picture = window.find(gpui_kit::SharedString::from(format!("picture-{}", file.id))).bounds();
            let annotations = window.find(gpui_kit::SharedString::from(format!("annotations-{}", file.id))).bounds();
            assert_eq!(annotations.origin, picture.origin);
            assert!(annotations.size.height > picture.size.height * 2.);
            assert!((picture.size.width.as_f32() / picture.size.height.as_f32() - 10.).abs() < 0.3, "{picture:?}");
        });
    }
}

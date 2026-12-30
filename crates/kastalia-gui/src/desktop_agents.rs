/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Connecting the desktop apps of Claude and ChatGPT in one click, so that each starts `kastalia mcp
// --open` and works on whichever graph is open. Claude takes an extension, a bundle it asks the person
// to install, because where its settings file is depends on how Claude was installed. ChatGPT has no
// such bundle and reads the settings file it shares with Codex, where one entry is added.

/* === Imports === */

// Standard Library Imports
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

// Third Party Imports
use gpui_kit::{AppContext as _, Context, SharedString};
use toml_edit::{DocumentMut, Item, Table, value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

// Local Imports
use crate::app::Outliner;
use crate::system;

/* === Constants === */

/// What the connection is called in the agents' settings.
const NAME: &str = "kastalia";

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// The bundle's file name, which the person sees when they have to add it themselves.
const BUNDLE: &str = "Kastalia.mcpb";

/// What a bundle must hold as its program. Claude starts the installed one, which the manifest names.
const ENTRY: &str = "server/README.txt";

/// The choices a person may have made for the connection in ChatGPT, kept when it is made again.
const KEPT: [&str; 6] =
    ["default_tools_approval_mode", "tools", "enabled_tools", "disabled_tools", "startup_timeout_sec", "tool_timeout_sec"];

/// Starts the packaged Claude, the one Windows' installer sets up, with the bundle. The package
/// registers no file types, so Windows opens no bundle by itself, but Claude takes one it is started with.
#[cfg(windows)]
const START_CLAUDE: &str = "$ErrorActionPreference = 'Stop'; \
    $claude = Get-AppxPackage -Name '*Claude*' | Where-Object PackageFamilyName -in 'Claude_pzs8sxrjxfjjc', 'AnthropicPBC.Claude_fnn82j28hfe8t' | \
    Select-Object -First 1; \
    Start-Process -FilePath (Join-Path $claude.InstallLocation 'app\\Claude.exe') -ArgumentList ('\"' + $env:KASTALIA_BUNDLE + '\"')";

/* === Enums === */

/// An agent's desktop app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopAgent {
    Claude,
    ChatGpt,
}

/* === Structs === */

/// The command an agent starts to reach the open graph.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Launch {
    command: String,
    arguments: Vec<String>,
    /// The settings folder, when it is not where `kastalia` looks by itself. Agents start their
    /// servers with few of the person's environment variables.
    config: Option<String>,
}

/* === Implementations === */

impl DesktopAgent {
    pub const ALL: [Self; 2] = [Self::Claude, Self::ChatGpt];

    /// The button that connects it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Claude => "Connect Claude Desktop",
            Self::ChatGpt => "Connect ChatGPT",
        }
    }

    /// The principal it edits as.
    fn principal(self) -> &'static str {
        match self {
            Self::Claude => "agent:claude-desktop",
            Self::ChatGpt => "agent:chatgpt",
        }
    }

    /// Connects the app and says what is left to do in it, or why it could not be connected. This
    /// blocks, so call it only off the main thread.
    fn connect(self, data: &Path, icon: &[u8]) -> Result<String, String> {
        let launch = Launch::new(self.principal());
        match self {
            Self::Claude => {
                let folder = data.join("agents");
                let file = folder.join(BUNDLE);
                let failed = |error: &dyn std::fmt::Display| format!("Cannot write {}: {error}", file.display());
                let bundle = launch.bundle(crate::pack::label(), icon).map_err(|error| failed(&error))?;
                std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&file, bundle)).map_err(|error| failed(&error))?;
                let path = file.display();
                if open_in_claude(&file) {
                    return Ok(format!(
                        "Claude opens and asks whether to install Kastalia. Choose Install there, then ask Claude about your notes. If it \
                         does not ask, open Settings > Extensions in Claude and drag this file there: {path}"
                    ));
                }
                system::open(&folder);
                Ok(format!("Open Settings > Extensions in Claude Desktop and drag this file there: {path}"))
            }
            Self::ChatGpt => {
                let file = codex_settings();
                add_to_settings(&file, &launch).map_err(|error| format!("Cannot add Kastalia to {}: {error}", file.display()))?;
                Ok("Kastalia is in ChatGPT's settings. Quit and reopen the ChatGPT desktop app, then ask about your notes in Work or \
                    Codex. ChatGPT's regular Chat may not reach apps on this computer."
                    .to_owned())
            }
        }
    }
}

impl Launch {
    fn new(principal: &str) -> Self {
        let moved = ["KASTALIA_CONFIG", "XDG_CONFIG_HOME"].iter().any(|name| std::env::var_os(name).is_some());
        let config = moved.then(kastalia_registry::config_dir).map(|folder| std::path::absolute(&folder).unwrap_or(folder));
        Self {
            command: crate::panels::command(),
            arguments: ["mcp", "--open", "--principal", principal].map(str::to_owned).to_vec(),
            config: config.map(|folder| folder.to_string_lossy().into_owned()),
        }
    }

    /// A Claude Desktop extension that starts this command, called `title` there.
    fn bundle(&self, title: &str, icon: &[u8]) -> zip::result::ZipResult<Vec<u8>> {
        let mut server = serde_json::json!({ "command": self.command, "args": self.arguments });
        if let Some(config) = &self.config {
            server["env"] = serde_json::json!({ "KASTALIA_CONFIG": config });
        }
        let manifest = serde_json::json!({
            "manifest_version": "0.3",
            "name": NAME,
            "display_name": title,
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Search, read and write the notes, journal and tasks open in the Kastalia desktop app. Runs on your computer.",
            "long_description": "Claude works on the graph open in Kastalia: it finds pages and blocks, reads your journal and tasks, \
                                 and writes new notes.\n\nKeep Kastalia open while you use it. Kastalia asks you before Claude's first \
                                 edit, and View > Panels > Agent Edits lists what Claude changed, with Undo Last.",
            "author": { "name": "Stokker Technologies", "url": "https://github.com/stokker-technologies" },
            "homepage": REPOSITORY,
            "repository": { "type": "git", "url": REPOSITORY },
            "documentation": format!("{REPOSITORY}/blob/main/docs/agents.md"),
            "support": format!("{REPOSITORY}/issues"),
            "license": env!("CARGO_PKG_LICENSE"),
            "icon": "icon.png",
            "tools_generated": true,
            "server": { "type": "binary", "entry_point": ENTRY, "mcp_config": server },
        });
        let mut bundle = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let note = "This extension starts the Kastalia app installed on this computer.\n";
        for (name, content) in [("manifest.json", manifest.to_string().as_bytes()), ("icon.png", icon), (ENTRY, note.as_bytes())] {
            bundle.start_file(name, options)?;
            bundle.write_all(content)?;
        }
        Ok(bundle.finish()?.into_inner())
    }

    /// `settings`, a Codex `config.toml`, with this command as the server called [`NAME`]. Everything
    /// else stays as it is written, comments and line endings included.
    fn added_to(&self, settings: &str) -> Result<String, String> {
        let mut document: DocumentMut = settings.parse().map_err(|error: toml_edit::TomlError| error.to_string())?;
        let mut parent = Table::new();
        parent.set_implicit(true);
        let servers = document.entry("mcp_servers").or_insert(Item::Table(parent));
        let servers = servers.as_table_like_mut().ok_or("mcp_servers is not a table")?;
        let mut server = Table::new();
        server.insert("command", value(self.command.as_str()));
        server.insert("args", value(self.arguments.iter().map(String::as_str).collect::<toml_edit::Array>()));
        if let Some(config) = &self.config {
            let mut environment = toml_edit::InlineTable::new();
            environment.insert("KASTALIA_CONFIG", config.as_str().into());
            server.insert("env", value(environment));
        }
        if let Some(known) = servers.get(NAME).and_then(Item::as_table_like) {
            for key in KEPT {
                if let Some(kept) = known.get(key) {
                    server.insert(key, kept.clone());
                }
            }
        }
        servers.insert(NAME, Item::Table(server));
        let text = document.to_string();
        let windows = settings.contains("\r\n") && !settings.replace("\r\n", "").contains('\n');
        Ok(if windows { text.replace("\r\n", "\n").replace('\n', "\r\n") } else { text })
    }
}

impl Outliner {
    /// Connects `agent`'s desktop app and shows in Agent Edits what is left to do there.
    pub(crate) fn connect_desktop_agent(&mut self, agent: DesktopAgent, cx: &mut Context<Self>) {
        if !crate::policy::get().pairing() {
            self.status = Some("Your organization has disabled agent pairing.".into());
            return cx.notify();
        }
        self.desktop_agent = None;
        let (data, icon) = (self.data_dir.clone(), crate::pack::Pack::get(cx).app_icon().to_vec());
        let connecting = cx.background_spawn(async move { agent.connect(&data, &icon) });
        cx.spawn(async move |this, cx| {
            let connected = connecting.await;
            this.update(cx, |this, cx| {
                this.desktop_agent = Some(connected.map(SharedString::from).map_err(SharedString::from));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

/* === Private Functions === */

/// Opens `bundle` in Claude Desktop, which asks the person whether to install it. False when Claude
/// could not be started with it.
fn open_in_claude(bundle: &Path) -> bool {
    let started = |command: &mut Command| command.status().is_ok_and(|status| status.success());
    if cfg!(target_os = "macos") {
        // Named, So That No Other App That Unpacks Archives Takes the File.
        return started(Command::new("open").args(["-a", "Claude"]).arg(bundle));
    }
    #[cfg(windows)]
    {
        let mut start = Command::new("powershell");
        start.args(["-NoProfile", "-NonInteractive", "-Command", START_CLAUDE]).env("KASTALIA_BUNDLE", bundle);
        kastalia_worker::hide_window(&mut start);
        started(&mut start) || system::open(bundle) == system::Opening::Done
    }
    // On Linux a Bundle Counts as Any Archive, So the Archive Manager Would Open.
    #[cfg(not(windows))]
    false
}

/// The settings file the ChatGPT desktop app shares with Codex.
fn codex_settings() -> PathBuf {
    let folder = std::env::var_os("CODEX_HOME").filter(|folder| !folder.is_empty()).map(PathBuf::from);
    folder.unwrap_or_else(|| system::home().join(".codex")).join("config.toml")
}

/// Adds `launch` to the settings `file`, which is made when there is none. The file is replaced
/// whole, so ChatGPT never reads half of it, and through a link, which stays one.
fn add_to_settings(file: &Path, launch: &Launch) -> Result<(), String> {
    let failed = |error: std::io::Error| error.to_string();
    let (file, settings, permissions) = match std::fs::read_to_string(file) {
        Ok(settings) => {
            let permissions = std::fs::metadata(file).map_err(failed)?.permissions();
            (file.canonicalize().map_err(failed)?, settings, Some(permissions))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (file.to_owned(), String::new(), None),
        Err(error) => return Err(failed(error)),
    };
    let added = launch.added_to(&settings)?;
    if added == settings {
        return Ok(());
    }
    let folder = file.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder).map_err(failed)?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder).map_err(failed)?;
    temporary.write_all(added.as_bytes()).map_err(failed)?;
    if let Some(permissions) = permissions {
        temporary.as_file().set_permissions(permissions).map_err(failed)?;
    }
    temporary.persist(&file).map_err(|error| failed(error.error))?;
    Ok(())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn launch() -> Launch {
        Launch {
            command: r"C:\Program Files\Kastalia\bin\kastalia.exe".to_owned(),
            arguments: ["mcp", "--open"].map(str::to_owned).to_vec(),
            config: None,
        }
    }

    #[::core::prelude::v1::test]
    fn claude_gets_an_extension_that_starts_the_installed_program() {
        let moved = Launch {
            config: Some("/home/me/settings".to_owned()),
            ..launch()
        };
        let mut bundle = zip::ZipArchive::new(Cursor::new(moved.bundle("Kastalia", b"png").unwrap())).unwrap();
        let manifest: serde_json::Value = serde_json::from_reader(bundle.by_name("manifest.json").unwrap()).unwrap();
        let server = &manifest["server"]["mcp_config"];
        assert_eq!(server["command"], r"C:\Program Files\Kastalia\bin\kastalia.exe");
        assert_eq!(server["args"], serde_json::json!(["mcp", "--open"]));
        assert_eq!(server["env"]["KASTALIA_CONFIG"], "/home/me/settings");
        for file in [manifest["icon"].as_str().unwrap(), manifest["server"]["entry_point"].as_str().unwrap()] {
            assert!(bundle.by_name(file).is_ok(), "{file} is in the bundle");
        }
    }

    #[::core::prelude::v1::test]
    fn chatgpt_settings_keep_everything_else_as_written() {
        let before = "# Mine\r\nmodel = 'gpt'   # fast\r\n\r\n[mcp_servers.docs]\r\nurl = \"https://example.com/mcp\"\r\n";
        let after = launch().added_to(before).unwrap();
        assert!(after.starts_with(before) && !after.replace("\r\n", "").contains('\n'), "{after:?}");
        let added: toml::Table = toml::from_str(&after).unwrap();
        let server = &added["mcp_servers"]["kastalia"];
        assert_eq!(server["command"].as_str(), Some(r"C:\Program Files\Kastalia\bin\kastalia.exe"));
        assert_eq!(server["args"].as_array().unwrap().len(), 2);
        assert_eq!(launch().added_to(&after).unwrap(), after, "connecting again changes nothing");
    }

    #[::core::prelude::v1::test]
    fn an_older_chatgpt_entry_is_replaced_but_its_approvals_stay() {
        let before = "[mcp_servers.kastalia]\nurl = \"http://127.0.0.1:47630/mcp\"\nenabled = false\ndefault_tools_approval_mode = \"writes\"\n\n\
                      [mcp_servers.kastalia.tools.search]\napproval_mode = \"approve\"\n\n[mcp_servers.zebra]\ncommand = \"zebra\"\n";
        let after: toml::Table = toml::from_str(&launch().added_to(before).unwrap()).unwrap();
        let server = after["mcp_servers"]["kastalia"].as_table().unwrap();
        assert!(!server.contains_key("url") && !server.contains_key("enabled"));
        assert_eq!(server["default_tools_approval_mode"].as_str(), Some("writes"));
        assert_eq!(server["tools"]["search"]["approval_mode"].as_str(), Some("approve"));
        assert_eq!(after["mcp_servers"]["zebra"]["command"].as_str(), Some("zebra"));
        let inline: toml::Table = toml::from_str(&launch().added_to("mcp_servers = { zebra = { command = 'z' } }").unwrap()).unwrap();
        assert!(inline["mcp_servers"]["zebra"].is_table() && inline["mcp_servers"]["kastalia"]["command"].is_str());
    }

    #[::core::prelude::v1::test]
    fn chatgpt_settings_are_made_when_missing_and_left_alone_when_unreadable() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(".codex").join("config.toml");
        add_to_settings(&file, &launch()).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().starts_with("[mcp_servers.kastalia]\n"));
        std::fs::write(&file, "model = ").unwrap();
        assert!(add_to_settings(&file, &launch()).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "model = ");
        assert_eq!(std::fs::read_dir(file.parent().unwrap()).unwrap().count(), 1, "nothing is left beside it");
    }

    #[cfg(unix)]
    #[::core::prelude::v1::test]
    fn a_linked_chatgpt_settings_file_stays_a_link() {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = tempfile::tempdir().unwrap();
        let (real, link) = (folder.path().join("dotfiles.toml"), folder.path().join("config.toml"));
        std::fs::write(&real, "model = 'gpt'\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        add_to_settings(&link, &launch()).unwrap();
        assert!(link.symlink_metadata().unwrap().is_symlink());
        assert!(std::fs::read_to_string(&real).unwrap().contains("[mcp_servers.kastalia]"));
        assert_eq!(real.metadata().unwrap().permissions().mode() & 0o777, 0o640);
    }
}

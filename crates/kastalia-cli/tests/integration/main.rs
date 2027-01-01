/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The command line run as a person or an agent runs it, with its own config folder.

/* === Imports === */

// Standard Library Imports
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Output, Stdio};

// Third Party Imports
use serde_json::{Value, json};

// Local Imports
use kastalia_crypto::link::LinkSecret;
use kastalia_crypto::phrase::RecoveryPhrase;
use kastalia_domain::NodeId;
use kastalia_engine::sync::sharing::{self, Change, NewMachine, Pins};
use kastalia_engine::sync::{Role, ServerAddress, ShareLink, account, join_server};

/* === Constants === */

const KASTALIA: &str = env!("CARGO_BIN_EXE_kastalia-cli");
const OLD_MCP: &str = env!("CARGO_BIN_EXE_kastalia-mcp");
const OLD_SERVE: &str = env!("CARGO_BIN_EXE_kastalia-serve");

/* === Structs === */

/// `kastalia serve` or its old name, stopped by closing its standard input.
struct Served(Child);

impl Drop for Served {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let _ = self.0.wait();
    }
}

/* === Private Functions === */

fn command(program: &str, config: &Path) -> Command {
    let mut command = Command::new(program);
    command.env("KASTALIA_CONFIG", config).env_remove("KASTALIA_DATA");
    command
}

fn run(config: &Path, arguments: &[&str]) -> Output {
    command(KASTALIA, config).args(arguments).output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn serve(program: &str, config: &Path, arguments: &[&str]) -> Served {
    let mut child = command(program, config)
        .args(arguments)
        .env("KASTALIA_SERVE_STDIN", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut address = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut address).unwrap();
    let served = Served(child);
    assert!(address.starts_with("http://127.0.0.1:"), "{address:?}");
    served
}

/// The tools an agent is offered when it starts `program` with `arguments`.
fn tools(program: &str, config: &Path, arguments: &[&str]) -> Vec<String> {
    fn answer(output: &mut BufReader<ChildStdout>) -> Value {
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
    let mut child = command(program, config).args(arguments).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let client = json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } });
    writeln!(input, "{}", json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": client })).unwrap();
    answer(&mut output);
    writeln!(input, "{}", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).unwrap();
    writeln!(input, "{}", json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap();
    let listed = answer(&mut output);
    drop(input);
    child.wait().unwrap();
    listed["result"]["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap().to_owned()).collect()
}

/* === Tests === */

#[test]
fn help_and_version_print_and_open_nothing() {
    let config = tempfile::tempdir().unwrap();
    let help = run(config.path(), &["--help"]);
    assert!(help.status.success());
    for name in ["serve", "mcp", "export", "auth", "import", "graphs"] {
        assert!(text(&help.stdout).contains(name), "{}", text(&help.stdout));
    }
    let version = run(config.path(), &["--version"]);
    assert_eq!(text(&version.stdout).trim(), format!("kastalia {}", env!("CARGO_PKG_VERSION")));
    assert_eq!(std::fs::read_dir(config.path()).unwrap().count(), 0);
}

#[test]
fn a_mistyped_command_makes_no_graph() {
    let config = tempfile::tempdir().unwrap();
    let output = command(KASTALIA, config.path()).current_dir(config.path()).arg("sevre").output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).contains("no graph is named sevre"), "{}", text(&output.stderr));
    assert_eq!(std::fs::read_dir(config.path()).unwrap().count(), 0);
}

#[test]
fn a_graph_is_imported_listed_and_served_by_name() {
    let config = tempfile::tempdir().unwrap();
    let notes = config.path().join("vault");
    std::fs::create_dir(&notes).unwrap();
    std::fs::write(notes.join("Reading List.md"), "- The Odyssey\n").unwrap();
    let folder = config.path().join("graphs").join("notes");
    let folder = folder.to_str().unwrap();

    let refused = run(config.path(), &["import", notes.to_str().unwrap(), folder]);
    assert!(!refused.status.success() && !Path::new(folder).exists());
    let imported = run(config.path(), &["import", notes.to_str().unwrap(), folder, "--create"]);
    assert!(imported.status.success(), "{}", text(&imported.stderr));
    assert!(text(&imported.stdout).starts_with("Imported 1 blocks"), "{}", text(&imported.stdout));

    let database = Path::new(folder).join("graph.db");
    let list = format!("default = \"Notes\"\n[[graph]]\nname = \"Notes\"\npath = '{}'\n", database.display());
    std::fs::write(config.path().join("graphs.toml"), list).unwrap();
    let listed = text(&run(config.path(), &["graphs"]).stdout);
    assert!(listed.starts_with("Notes  ") && listed.trim_end().ends_with("(default)"), "{listed}");

    let early = tools(KASTALIA, config.path(), &["mcp", "--open"]);
    let _served = serve(KASTALIA, config.path(), &["serve", "notes"]);
    let all = tools(KASTALIA, config.path(), &["mcp"]);
    assert_eq!(early, all, "an agent may start before a graph is open");
    let reading = tools(KASTALIA, config.path(), &["mcp", "Notes", "--read-only"]);
    assert!(!reading.is_empty() && reading.len() < all.len(), "{reading:?} {all:?}");
}

/// Exports `graph` to `output`, with `more` arguments, and returns what the command printed.
fn export(config: &Path, graph: &Path, output: &Path, more: &[&str]) -> String {
    let done = run(config, &[&["export", graph.to_str().unwrap(), output.to_str().unwrap()], more].concat());
    assert!(done.status.success(), "{}", text(&done.stderr));
    text(&done.stdout)
}

#[test]
fn a_graph_exports_the_same_whether_or_not_it_is_served() {
    let config = tempfile::tempdir().unwrap();
    let notes = config.path().join("vault");
    std::fs::create_dir(&notes).unwrap();
    std::fs::write(notes.join("Plans.md"), "- Sail to [[Ithaca]]\n- $x^2$\n- ```d2\n  a -> b\n  ```\n").unwrap();
    let ithaca = "public:: true\n\n- An island in [[Plans]]\n- ```query\n  list from [[Ithaca]]\n  ```\n- ```query\n  list where contains(\"island\")\n  ```\n";
    std::fs::write(notes.join("Ithaca.md"), ithaca).unwrap();
    let graph = config.path().join("graph");
    let imported = run(config.path(), &["import", notes.to_str().unwrap(), graph.to_str().unwrap(), "--create"]);
    assert!(imported.status.success(), "{}", text(&imported.stderr));

    let check = |name: &str| {
        let out = config.path().join(name);
        assert!(export(config.path(), &graph, &out.join("all"), &[]).starts_with("Exported 2 pages to "));
        let plans = std::fs::read_to_string(out.join("all/pages/Plans.md")).unwrap();
        assert!(plans.contains("- Sail to [[Ithaca]]"), "{plans}");
        assert!(out.join("all/pages/Ithaca.md").is_file());
        export(config.path(), &graph, &out.join("Plans.md"), &["--page", "plans"]);
        assert_eq!(std::fs::read_to_string(out.join("Plans.md")).unwrap(), plans);
        for (file, more) in [("Plans.pdf", &["--page", "Plans"][..]), ("Archive.pdf", &["--format", "pdf-a"])] {
            let said = export(config.path(), &graph, &out.join(file), more);
            assert!(std::fs::read(out.join(file)).unwrap().starts_with(b"%PDF-"), "{said}");
        }
        export(config.path(), &graph, &out.join("site"), &["--format", "website", "--title", "Voyage"]);
        let page = std::fs::read_to_string(out.join("site/ithaca.html")).unwrap();
        assert!(page.contains("An island in Plans") && page.contains("<title>Ithaca · Voyage</title>"), "{page}");
        assert!(page.contains("Nothing Matches"), "a query that found only a private page: {page}");
        assert_eq!(page.matches("An island in Plans").count(), 2, "the block and what the query found: {page}");
        assert!(!page.contains("Sail to"), "what it found on a private page stays out: {page}");
        assert!(!out.join("site/plans.html").exists(), "a page not marked public stays out");
        let missing = run(config.path(), &["export", graph.to_str().unwrap(), out.join("x.pdf").to_str().unwrap(), "--page", "Troy"]);
        assert_eq!(missing.status.code(), Some(1));
        assert!(!out.join("x.pdf").exists());
    };
    check("opened");
    let _served = serve(KASTALIA, config.path(), &["serve", graph.to_str().unwrap()]);
    check("served");
}

/// Agents set up before `kastalia mcp` start `kastalia-mcp --graph <folder>`.
#[test]
fn the_old_programs_still_work() {
    let config = tempfile::tempdir().unwrap();
    let folder = config.path().join("graph");
    let folder = folder.to_str().unwrap();
    let _served = serve(OLD_SERVE, config.path(), &[folder, "--create"]);
    assert!(!tools(OLD_MCP, config.path(), &["--graph", folder, "--principal", "agent:claude-code"]).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_token_serves_its_graph_and_sends_every_change_before_the_end() {
    let folder = tempfile::tempdir().unwrap();
    let config = kastalia_server::Config::local(folder.path().join("server"));
    let server = tokio::task::spawn_blocking(move || kastalia_server::Server::open(config)).await.unwrap().unwrap();
    let code = server.setup_code().unwrap().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut address = ServerAddress {
        url: format!("http://{}", listener.local_addr().unwrap()),
        token: String::new(),
    };
    tokio::spawn(async move { server.serve_on(listener, std::future::pending()).await });
    let phrase = RecoveryPhrase::generate().unwrap();
    let owner = account::create(&address, &code, &phrase, "Ana", "Laptop").await.unwrap();
    address.token = owner.token;
    let graph = NodeId::generate();
    sharing::publish(&address, &owner.identity, &graph.to_string(), "Test Reports", "Ana").await.unwrap();
    let secret = LinkSecret::generate(owner.identity.keys.account).unwrap();
    let new_machine = NewMachine {
        secret: secret.clone(),
        name: "Nightly Tests".into(),
        role: Role::Editor,
        expires_at: kastalia_server::now() + 60 * 60 * 1000,
    };
    let change = Change {
        new_machine: Some(new_machine),
        ..Change::default()
    };
    sharing::change(&address, &owner.identity, &graph.to_string(), &Pins::new(), &change).await.unwrap();
    let token = ShareLink { url: address.url.clone(), secret }.to_string();

    // The Job Writes Through the Server It Started, on a Machine Without a Login.
    let job = folder.path().join("job");
    let mut child = command(KASTALIA, &job)
        .arg("serve")
        .env("KASTALIA_TOKEN", &token)
        .env("KASTALIA_SERVE_TOKEN", "local")
        .env("KASTALIA_SERVE_STDIN", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut url = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut url).unwrap();
    let mut client = kastalia::Client::builder().token("local").connect_to_url(url.trim()).await.unwrap();
    client.create_page("Run 42", &["Passed".into()]).await.unwrap();
    drop(client);
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
    assert!(!job.join("graphs.toml").exists(), "the app's list never hears of it");

    // The Owner Has the Page.
    let joined = join_server(&address, graph, &folder.path().join("copy"), Some(owner.identity.into())).await.unwrap();
    let copy = kastalia_engine::Graph::open_read_only(&joined.database).unwrap();
    assert!(copy.page("Run 42").is_some());

    // A Job That Means Another Graph Stops, and So Does One Whose Token Is None.
    let serve = |token: &str, graph: &str| command(KASTALIA, &job).args(["serve", graph]).env("KASTALIA_TOKEN", token).output().unwrap();
    assert!(text(&serve(&token, "Notes").stderr).contains("opens the graph Test Reports, not Notes"));
    assert!(text(&serve("secret", "Notes").stderr).contains("not a token"));
}

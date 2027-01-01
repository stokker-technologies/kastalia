/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The right sidebar and its panels, chosen with its tabs or under View > Panels: Pages, the pages
// opened beside the main column, and Agent Edits, what agents changed in the open graph with
// per-agent undo, together with how to pair an agent with the app's MCP endpoint.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::path::Path;
use std::time::Instant;

// Third Party Imports
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

// Local Imports
use crate::agents::Identity;
use crate::app::{Outliner, Route, key};
use crate::components::{Card, Tab, ToolButton, h_stack, label, v_stack};
use crate::desktop_agents::DesktopAgent;
use crate::page::agent_badge;
use crate::settings::Panel;
use crate::theme::{Palette, mono_family, ui};
use kastalia_domain::{NodeId, toc};

/* === Constants === */

/// The right sidebar's width.
const RIGHT_WIDTH: f32 = 400.;

/// The principal a paired agent edits as unless the person names it; it shows as "Assistant".
const PAIRED: &str = "agent:assistant";

/// The principal Claude Code edits as.
const CLAUDE_CODE: &str = "agent:claude-code";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What to give an agent so it reaches the open graph: a Claude Code command and an `mcpServers`
/// configuration that most other agents read, either for the app's MCP endpoint or for the
/// `kastalia mcp` command that agents start themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pairing {
    pub claude_code: String,
    pub json: String,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Pairing {
    /// The pairing for the app's MCP endpoint at `url`, for the agent whose token is `token`.
    pub fn http(url: &str, token: &str) -> Self {
        let claude_code = format!("claude mcp add --scope user --transport http kastalia {url} --header \"Authorization: Bearer {token}\"");
        let json = serde_json::json!({
            "mcpServers": {
                "kastalia": {
                    "type": "http",
                    "url": url,
                    "headers": { "Authorization": format!("Bearer {token}") },
                }
            }
        });
        Self {
            claude_code,
            json: serde_json::to_string_pretty(&json).unwrap_or_default(),
        }
    }

    /// The pairing for the graph in `folder`, for agents that start `command`, the `kastalia` program.
    pub fn stdio(command: &str, folder: &Path) -> Self {
        let folder = folder.display().to_string();
        let claude_code =
            format!("claude mcp add --scope user kastalia -- {} mcp {} --principal agent:claude-code", quote(command), quote(&folder));
        let json = serde_json::json!({
            "mcpServers": {
                "kastalia": {
                    "command": command,
                    "args": ["mcp", folder, "--principal", PAIRED],
                }
            }
        });
        Self {
            claude_code,
            json: serde_json::to_string_pretty(&json).unwrap_or_default(),
        }
    }
}

impl Outliner {
    pub(crate) fn render_right(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let panel = self.settings.panel;
        let tabs = Panel::ALL.map(|each| {
            Tab::new(SharedString::from(format!("panel-{}", each.title())), each.title())
                .active(each == panel)
                .on_click(cx.listener(move |this, _, _, cx| this.show_panel(each, cx)))
        });
        let body = match panel {
            Panel::Pages => self.render_pages_panel(cx).into_any_element(),
            Panel::AgentEdits => self.render_agent_edits(cx).into_any_element(),
            Panel::Outline => self.render_outline_panel(cx).into_any_element(),
        };
        v_stack()
            .id("right")
            .w(ui(RIGHT_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(palette.sidebar)
            .border_l_1()
            .border_color(palette.rule)
            .child(
                h_stack()
                    .h(px(40.))
                    .px_3()
                    .gap_1()
                    .children(tabs)
                    .child(div().flex_1())
                    .child(ToolButton::new("right-close", "x").on_click(cx.listener(|this, _, _, cx| this.toggle_right(cx)))),
            )
            .child(v_stack().id("right-scroll").flex_1().min_h_0().overflow_y_scroll().px_4().pb_4().gap_4().child(body))
    }

    /// Pages opened side by side; the page open in the main column is left out.
    fn render_pages_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let shown: Vec<(NodeId, String)> = self.workspace.read(|graph| {
            let open = self.right.iter().copied().filter(|page| self.route != Route::Page(*page));
            open.filter(|&page| graph.node(page).is_some()).map(|page| (page, graph.display_title(page))).collect()
        });
        v_stack()
            .gap_4()
            .when(shown.is_empty(), |stack| {
                stack.child(div().text_size(ui(13.)).text_color(palette.faint).child("Shift-click a page or a reference to open it here."))
            })
            .children(shown.into_iter().map(|(page, title)| {
                Card::new(("aside", key(page)), title)
                    .page()
                    .on_title(cx.listener(move |this, _, window, cx| this.open(page, window, cx)))
                    .action(ToolButton::new("close", "x").on_click(cx.listener(move |this, _, _, cx| {
                        this.leave_aside(Some(page));
                        this.right.retain(|open| *open != page);
                        cx.notify();
                    })))
                    .child(self.render_outline(page, cx))
            }))
    }

    /// Outline: the headings of the page in the main column, indented by level, as a table of
    /// contents. A click shows the heading on its page and puts the caret in it.
    fn render_outline_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let page = self.shown_page();
        let headings = page.map(|page| self.workspace.read(|graph| toc::headings(graph, page))).unwrap_or_default();
        let empty = match page {
            None => Some("Open a page to see its outline."),
            Some(_) if headings.is_empty() => {
                Some("Headings on this page show here. Start a block with = for a heading, == for a subheading.")
            }
            Some(_) => None,
        };
        let top = headings.iter().map(|heading| heading.level).min().unwrap_or(1);
        v_stack()
            .gap_0p5()
            .when_some(empty, |stack, text| stack.child(div().text_size(ui(13.)).text_color(palette.faint).child(text)))
            .children(headings.into_iter().map(move |heading| {
                let (block, page) = (heading.block, page.unwrap_or_default());
                div()
                    .id(("outline", key(block)))
                    .pl(px(f32::from(heading.level - top) * 14. + 4.))
                    .pr_1()
                    .py_0p5()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(palette.plate))
                    .text_size(ui(if heading.level == top { 14. } else { 13. }))
                    .text_color(if heading.level == top { palette.ink } else { palette.muted })
                    .when(heading.level == top, |row| row.font_weight(FontWeight::MEDIUM))
                    .truncate()
                    .child(heading.text)
                    .on_click(cx.listener(move |this, _, window, cx| this.go_to_heading(page, block, window, cx)))
            }))
    }

    /// Shows heading `block` of `page`: opens the page when another one is showing, unfolds the
    /// blocks above it and edits it, which scrolls it into view.
    pub(crate) fn go_to_heading(&mut self, page: NodeId, block: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown_page() != Some(page) {
            self.open(page, window, cx);
        }
        self.reveal(block, cx);
        self.edit(block, crate::app::Caret::End, window, cx);
    }

    /// Agent Edits: each agent with its recent changes, newest first, then how to pair an agent,
    /// folded away once one has edited. A change opens its page; Undo Last takes back that agent's
    /// latest edit, and Stop Allowing asks again next time.
    fn render_agent_edits(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let now = Instant::now();
        let titles =
            |page: Option<NodeId>| page.and_then(|page| self.workspace.read(|graph| graph.node(page).map(|_| graph.display_title(page))));
        let agents = self.agents.by_agent().into_iter().enumerate().map(|(index, (identity, changes))| {
            let principal = identity.principal.clone();
            let header = h_stack()
                .gap_2()
                .pt_1()
                .child(agent_badge(&identity))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(identity.name.clone()))
                .when(identity.can_undo(&self.workspace), |row| {
                    row.child(Button::new(("agent-undo", index)).label("Undo Last").xsmall().ghost().on_click(cx.listener({
                        let principal = principal.clone();
                        move |this, _, _, cx| this.undo_agent(&principal, cx)
                    })))
                });
            let rows = changes.into_iter().take(12).enumerate().map(|(row, change)| {
                let page = change.page;
                let place = titles(page).filter(|title| !title.is_empty()).map(|title| format!(" on {title}")).unwrap_or_default();
                let text = change.text.lines().next().unwrap_or("").chars().take(80).collect::<String>();
                v_stack()
                    .id(SharedString::from(format!("agent-change-{index}-{row}")))
                    .pl(px(26.))
                    .py_0p5()
                    .rounded_md()
                    .when(page.is_some(), |item| item.cursor_pointer().hover(|style| style.bg(palette.plate)))
                    .child(div().text_size(ui(13.)).text_color(palette.ink).truncate().child(if text.is_empty() {
                        format!("{} a block{place}", change.what)
                    } else {
                        format!("{} \u{201c}{text}\u{201d}{place}", change.what)
                    }))
                    .child(div().text_size(ui(11.)).text_color(palette.faint).child(crate::agents::ago(change.at, now)))
                    .when_some(page, |item, page| item.on_click(cx.listener(move |this, _, window, cx| this.open(page, window, cx))))
            });
            v_stack().gap_0p5().child(header).children(rows)
        });
        let empty = self.agents.is_empty();
        let open = empty || self.pairing;
        v_stack()
            .gap_3()
            .when(empty, |stack| {
                stack.child(div().text_size(ui(13.)).text_color(palette.faint).child("No agent has edited this graph since it opened."))
            })
            .children(agents)
            .children(self.render_allowed(cx))
            .when(!empty, |stack| {
                stack.child(
                    Button::new("pair-toggle")
                        .label(if self.pairing { "Hide Pairing Steps" } else { "Pair Another Agent" })
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.pairing = !this.pairing;
                            cx.notify();
                        })),
                )
            })
            .when(open, |stack| stack.child(self.render_pairing(cx)))
    }

    /// Everyone allowed to edit the open graph besides the person, agents and plugins alike, each with a
    /// way to stop it. Nothing when there is none.
    fn render_allowed(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let agents = self.agents.approved().iter().map(|principal| Identity::of(principal));
        let plugins = self.plugins.editors().map(|package| Identity {
            name: self.plugins.name(package),
            ..Identity::of(&format!("plugin:{package}"))
        });
        let rows: Vec<_> = agents
            .chain(plugins)
            .enumerate()
            .map(|(index, identity)| {
                h_stack()
                    .gap_2()
                    .child(agent_badge(&identity))
                    .child(div().flex_1().min_w_0().truncate().child(identity.name.clone()))
                    .child(Button::new(("agent-revoke", index)).label("Stop Allowing").xsmall().ghost().on_click(cx.listener(
                        move |this, _, window, cx| match identity.principal.strip_prefix("plugin:") {
                            Some(package) => this.revoke_plugin(package.to_owned(), window, cx),
                            None => this.revoke_agent(&identity.principal, cx),
                        },
                    )))
            })
            .collect();
        (!rows.is_empty()).then(|| Card::new("allowed", "Allowed to Edit").child(v_stack().gap_1().children(rows)).into_any_element())
    }

    /// How to pair an agent with the open graph, with the configuration to copy: a token for the
    /// app's MCP endpoint, or the `kastalia mcp` command for agents that only start commands.
    fn render_pairing(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let folder = self.workspace.path().and_then(Path::parent).map(Path::to_path_buf);
        let server = crate::service::embedded_shown(&self.data_dir).map(|embedded| &embedded.server);
        let url = server.and_then(|server| server.mcp_url());
        let paired = server.and_then(|server| server.paired_agents().ok()).unwrap_or_default();
        let fresh = self.agent_token.clone().zip(url.clone()).map(|((principal, token), url)| (principal, Pairing::http(&url, &token)));
        let stdio = folder.as_deref().map(|folder| Pairing::stdio(&command(), folder));
        let text = |content: &str| div().text_size(ui(13.)).text_color(palette.ink).child(content.to_owned());
        let note = |content: &str| div().text_size(ui(12.)).text_color(palette.faint).child(content.to_owned());
        let step = |number: usize, content: &str| {
            h_stack()
                .items_start()
                .gap_2()
                .child(div().w(px(14.)).flex_shrink_0().text_size(ui(13.)).text_color(palette.faint).child(format!("{number}.")))
                .child(div().flex_1().min_w_0().text_size(ui(13.)).text_color(palette.ink).child(content.to_owned()))
        };
        let pair = |id: &'static str, title: &'static str, principal: &'static str| {
            Button::new(id).label(title).xsmall().outline().on_click(cx.listener(move |this, _, _, cx| this.pair_agent(principal, cx)))
        };
        let paired_rows = paired.into_iter().enumerate().map(|(index, agent)| {
            let identity = Identity::of(&agent.principal);
            let principal = agent.principal.clone();
            h_stack()
                .gap_2()
                .child(agent_badge(&identity))
                .child(div().flex_1().min_w_0().truncate().text_size(ui(13.)).text_color(palette.ink).child(identity.name.clone()))
                .child(
                    Button::new(("agent-unpair", index))
                        .label("Unpair")
                        .xsmall()
                        .ghost()
                        .on_click(cx.listener(move |this, _, _, cx| this.unpair_agent(&principal, cx))),
                )
        });
        let paired_rows: Vec<_> = paired_rows.collect();
        if !crate::policy::get().pairing() {
            return Card::new("pairing", "Pair an Agent")
                .child(v_stack().gap_2().child(text("Your organization has disabled agent pairing.")).children(paired_rows));
        }
        Card::new("pairing", "Pair an Agent").child(
            v_stack()
                .gap_2()
                .pt_1()
                .child(text(
                    "Agents such as Claude Code, Claude Desktop or Cursor read and edit your notes through Kastalia's MCP endpoint. They \
                     work on the graph open here, so their changes show at once and each can be undone.",
                ))
                .child(h_stack().gap_2().children(DesktopAgent::ALL.map(|agent| {
                    Button::new(agent.title())
                        .label(agent.title())
                        .xsmall()
                        .primary()
                        .on_click(cx.listener(move |this, _, _, cx| this.connect_desktop_agent(agent, cx)))
                })))
                .when_some(self.desktop_agent.clone(), |stack, connected| {
                    let color = if connected.is_ok() { palette.ink } else { palette.danger };
                    let (Ok(message) | Err(message)) = connected;
                    stack.child(div().text_size(ui(13.)).text_color(color).child(message))
                })
                .child(label("Other Agents", &palette))
                .child(step(1, "Keep Kastalia open. Agents reach whichever graph is open, and follow you when you switch."))
                .when(self.service.as_ref().is_none_or(|service| service.attached.is_none() || service.host.is_closed()), |stack| {
                    stack.child(
                        div()
                            .text_size(ui(13.))
                            .text_color(palette.danger)
                            .child("This graph is not served right now, so agents cannot reach it. Reopen it without KASTALIA_NO_SERVICE."),
                    )
                })
                .child(step(2, "Create a token for the agent, then add Kastalia to it with the command or the configuration below."))
                .when_some(url.clone(), |stack, _| {
                    stack.child(h_stack().gap_2().child(pair("pair-claude-code", "Token for Claude Code", CLAUDE_CODE)).child(pair(
                        "pair-other",
                        "Token for Another Agent",
                        PAIRED,
                    )))
                })
                .when_some(fresh, |stack, (principal, pairing)| {
                    let name = Identity::of(&principal).name;
                    stack
                        .child(snippet("pair-claude-code-http", "Claude Code (Run in a Terminal)", pairing.claude_code, &palette, cx))
                        .child(snippet("pair-json-http", "Cursor and Other Agents That Take a URL", pairing.json, &palette, cx))
                        .child(note(&format!(
                            "This token is for {name} and is shown only now. Creating another replaces it, and Unpair stops it at once."
                        )))
                })
                .when(url.is_none(), |stack| stack.child(note("The app's server is not running, so agents cannot pair with it right now.")))
                .child(step(3, "Restart the agent and ask it about your notes. Reading never asks; its first edit asks you to allow it."))
                .child(step(4, "Its edits then show here in its colour, with Undo Last taking back only that agent's changes."))
                .when(!paired_rows.is_empty(), |stack| stack.child(label("Paired Agents", &palette)).children(paired_rows))
                .when_some(stdio, |stack, pairing| {
                    stack.child(snippet("pair-json", "Agents That Start a Command", pairing.json, &palette, cx)).child(note(
                        "This starts `kastalia mcp` for this graph and needs no token. Change agent:assistant to the agent's name, such as \
                             agent:desktop, to tell agents apart here. Add --read-only to let it read but never change the graph. \
                             docs/mcp.md has every option.",
                    ))
                })
                .when(folder.is_none(), |stack| stack.child(note("This graph is in memory only, so no agent can reach it."))),
        )
    }
}

/* === Public Functions === */

/// The `kastalia` program agents start, by its full path so it need not be on the `PATH`: the
/// AppImage, the console program Windows installs in `bin`, or this executable.
pub fn command() -> String {
    if let Some(image) = std::env::var_os("APPIMAGE") {
        return image.to_string_lossy().into_owned();
    }
    let Ok(exe) = kastalia_cli::executable() else { return "kastalia".to_owned() };
    let console = exe.with_file_name("bin").join("kastalia.exe");
    if cfg!(windows) && console.is_file() { console } else { exe }.display().to_string()
}

/* === Private Functions === */

/// A labelled block of copyable text in the mono face, with a Copy button.
fn snippet(id: &'static str, title: &str, content: String, palette: &Palette, cx: &mut Context<Outliner>) -> impl IntoElement {
    let copied = content.clone();
    v_stack()
        .gap_1()
        .child(h_stack().child(div().flex_1().child(label(title, palette))).child(ToolButton::new(id, "copy").on_click(cx.listener(
            move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                this.inform("Copied. Paste it into your agent's settings.");
                cx.notify();
            },
        ))))
        .child(
            div()
                .p_2()
                .rounded_md()
                .bg(palette.plate)
                .border_1()
                .border_color(palette.rule)
                .font_family(mono_family())
                .text_size(ui(12.))
                .text_color(palette.ink)
                .child(content),
        )
}

/// `text` as one shell word: quoted when it holds a space.
fn quote(text: &str) -> String {
    if text.contains(' ') { format!("\"{text}\"") } else { text.to_owned() }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn pairing_names_the_graph_folder_and_quotes_spaces() {
        let pairing = Pairing::stdio("/opt/Kastalia App/kastalia", Path::new("/home/me/graphs/default"));
        assert_eq!(
            pairing.claude_code,
            "claude mcp add --scope user kastalia -- \"/opt/Kastalia App/kastalia\" mcp /home/me/graphs/default --principal agent:claude-code"
        );
        let json: serde_json::Value = serde_json::from_str(&pairing.json).unwrap();
        let server = &json["mcpServers"]["kastalia"];
        assert_eq!(server["command"], "/opt/Kastalia App/kastalia");
        let args: Vec<&str> = server["args"].as_array().unwrap().iter().filter_map(serde_json::Value::as_str).collect();
        assert_eq!(args, ["mcp", "/home/me/graphs/default", "--principal", PAIRED]);
    }

    #[::core::prelude::v1::test]
    fn http_pairing_carries_the_url_and_the_agents_token() {
        let pairing = Pairing::http("http://127.0.0.1:47630/mcp", "kst_abc");
        assert_eq!(
            pairing.claude_code,
            "claude mcp add --scope user --transport http kastalia http://127.0.0.1:47630/mcp --header \"Authorization: Bearer kst_abc\""
        );
        let json: serde_json::Value = serde_json::from_str(&pairing.json).unwrap();
        let server = &json["mcpServers"]["kastalia"];
        assert_eq!((server["type"].as_str(), server["url"].as_str()), (Some("http"), Some("http://127.0.0.1:47630/mcp")));
        assert_eq!(server["headers"]["Authorization"], "Bearer kst_abc");
    }

    #[::core::prelude::v1::test]
    fn windows_paths_stay_valid_json() {
        let pairing = Pairing::stdio(r"C:\Program Files\Kastalia\bin\kastalia.exe", Path::new(r"C:\Users\me\graphs\default"));
        let json: serde_json::Value = serde_json::from_str(&pairing.json).unwrap();
        assert_eq!(json["mcpServers"]["kastalia"]["command"], r"C:\Program Files\Kastalia\bin\kastalia.exe");
    }
}

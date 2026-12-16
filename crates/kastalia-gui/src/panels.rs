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
// per-agent undo, together with how to pair an agent through `kastalia-mcp`.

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
use crate::app::{Outliner, Route, key};
use crate::clipboard::{self, Copy};
use crate::components::{Card, ToolButton, h_stack, label, v_stack};
use crate::page::agent_badge;
use crate::settings::Panel;
use crate::theme::{MONO, Palette, ui};
use kastalia_domain::NodeId;

/* === Constants === */

/// The right sidebar's width.
const RIGHT_WIDTH: f32 = 400.;

/// The MCP server's executable, without the platform's suffix.
const MCP: &str = "kastalia-mcp";

/// The principal a paired agent edits as unless the person names it; it shows as "Assistant".
const PAIRED: &str = "agent:assistant";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// What to give an agent so it reaches the open graph: a Claude Code command and an `mcpServers`
/// configuration that most other agents read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pairing {
    pub claude_code: String,
    pub json: String,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Pairing {
    /// The pairing for the graph in `folder`, starting the MCP server with `command`.
    pub fn new(command: &str, folder: &Path) -> Self {
        let folder = folder.display().to_string();
        let claude_code =
            format!("claude mcp add --scope user kastalia -- {} --graph {} --principal agent:claude-code", quote(command), quote(&folder));
        let json = serde_json::json!({
            "mcpServers": {
                "kastalia": {
                    "command": command,
                    "args": ["--graph", folder, "--principal", PAIRED],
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
            let active = each == panel;
            div()
                .id(SharedString::from(format!("panel-{}", each.title())))
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .text_size(ui(13.))
                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(if active { palette.ink } else { palette.muted })
                .when(active, |tab| tab.bg(palette.plate))
                .hover(|tab| tab.bg(palette.plate))
                .child(each.title())
                .on_click(cx.listener(move |this, _, _, cx| this.show_panel(each, cx)))
        });
        let body = match panel {
            Panel::Pages => self.render_pages_panel(cx).into_any_element(),
            Panel::AgentEdits => self.render_agent_edits(cx).into_any_element(),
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
            open.filter_map(|page| Some((page, graph.node(page)?.title.clone()))).collect()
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
                        this.right.retain(|open| *open != page);
                        cx.notify();
                    })))
                    .child(self.render_outline(page, cx))
            }))
    }

    /// Agent Edits: each agent with its recent changes, newest first, then how to pair an agent,
    /// folded away once one has edited. A change opens its page; Undo Last takes back that agent's
    /// latest edit, and Stop Allowing asks again next time.
    fn render_agent_edits(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let now = Instant::now();
        let titles =
            |page: Option<NodeId>| page.and_then(|page| self.workspace.read(|graph| graph.node(page).map(|node| node.title.clone())));
        let agents = self.agents.by_agent().into_iter().enumerate().map(|(index, (identity, changes))| {
            let principal = identity.principal.clone();
            let allowed = self.agents.approved().contains(&principal);
            let header = h_stack()
                .gap_2()
                .pt_1()
                .child(agent_badge(&identity))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(identity.name.clone()))
                .child(Button::new(("agent-undo", index)).label("Undo Last").xsmall().ghost().on_click(cx.listener({
                    let principal = principal.clone();
                    move |this, _, _, cx| this.undo_agent(&principal, cx)
                })))
                .when(allowed, |row| {
                    row.child(Button::new(("agent-revoke", index)).label("Stop Allowing").xsmall().ghost().on_click(cx.listener({
                        let principal = principal.clone();
                        move |this, _, _, cx| this.revoke_agent(&principal, cx)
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

    /// How to pair an agent with the open graph, with the configuration to copy.
    fn render_pairing(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette;
        let folder = self.workspace.path().and_then(Path::parent).map(Path::to_path_buf);
        let pairing = folder.as_deref().map(|folder| Pairing::new(&mcp_command(), folder));
        let text = |content: &str| div().text_size(ui(13.)).text_color(palette.ink).child(content.to_owned());
        let step = |number: usize, content: &str| {
            h_stack()
                .items_start()
                .gap_2()
                .child(div().w(px(14.)).flex_shrink_0().text_size(ui(13.)).text_color(palette.faint).child(format!("{number}.")))
                .child(div().flex_1().min_w_0().text_size(ui(13.)).text_color(palette.ink).child(content.to_owned()))
        };
        Card::new("pairing", "Pair an Agent").child(
            v_stack()
                .gap_2()
                .pt_1()
                .child(text(
                    "Agents such as Claude Code, Claude Desktop or Cursor read and edit this graph through the Kastalia MCP server. They work \
                     on the graph open here, so their changes show at once and each can be undone.",
                ))
                .child(step(1, "Keep Kastalia open on this graph. The agent reaches it through the app."))
                .when(self.service.is_none(), |stack| {
                    stack.child(
                        div()
                            .text_size(ui(13.))
                            .text_color(palette.danger)
                            .child("This graph is not served right now, so agents cannot reach it. Reopen it without KASTALIA_NO_SERVICE."),
                    )
                })
                .child(step(2, "Add Kastalia to your agent, with the command or the configuration below."))
                .when_some(pairing, |stack, pairing| {
                    stack
                        .child(snippet("pair-claude-code", "Claude Code (Run in a Terminal)", pairing.claude_code, &palette, cx))
                        .child(snippet("pair-json", "Claude Desktop, Cursor and Most Other Agents", pairing.json, &palette, cx))
                        .child(div().text_size(ui(12.)).text_color(palette.faint).child(
                            "Claude Desktop: Settings > Developer > Edit Config. Cursor: ~/.cursor/mcp.json. Change agent:assistant to the \
                             agent's name, such as agent:cursor, to tell agents apart here.",
                        ))
                })
                .when(folder.is_none(), |stack| {
                    stack.child(div().text_size(ui(12.)).text_color(palette.faint).child("This graph is in memory only, so no agent can reach it."))
                })
                .child(step(3, "Restart the agent and ask it about your notes. Reading never asks; its first edit asks you to allow it."))
                .child(step(4, "Its edits then show here in its colour, with Undo Last taking back only that agent's changes."))
                .child(
                    div()
                        .text_size(ui(12.))
                        .text_color(palette.faint)
                        .child("Add --read-only to let an agent read the graph but never change it. docs/mcp.md has every option."),
                ),
        )
    }
}

/* === Public Functions === */

/// The command that starts the MCP server: the copy installed beside the app when there is one, so
/// agents find it without it being on the `PATH`, otherwise its bare name.
pub fn mcp_command() -> String {
    let beside = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join(format!("{MCP}{}", std::env::consts::EXE_SUFFIX))));
    match beside.filter(|path| path.is_file()) {
        Some(path) => path.display().to_string(),
        None => MCP.to_owned(),
    }
}

/* === Private Functions === */

/// A labelled block of copyable text in the mono face, with a Copy button.
fn snippet(id: &'static str, title: &str, content: String, palette: &Palette, cx: &mut Context<Outliner>) -> impl IntoElement {
    let copied = content.clone();
    v_stack()
        .gap_1()
        .child(h_stack().child(div().flex_1().child(label(title, palette))).child(ToolButton::new(id, "copy").on_click(cx.listener(
            move |this, _, _, cx| {
                match clipboard::copy(Copy::Text(copied.clone()), cx) {
                    Ok(()) => this.inform("Copied. Paste it into your agent's settings.".to_owned()),
                    Err(error) => this.status = Some(error.into()),
                }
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
                .font_family(MONO)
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
        let pairing = Pairing::new("/opt/Kastalia App/kastalia-mcp", Path::new("/home/me/graphs/default"));
        assert_eq!(
            pairing.claude_code,
            "claude mcp add --scope user kastalia -- \"/opt/Kastalia App/kastalia-mcp\" --graph /home/me/graphs/default --principal agent:claude-code"
        );
        let json: serde_json::Value = serde_json::from_str(&pairing.json).unwrap();
        let server = &json["mcpServers"]["kastalia"];
        assert_eq!(server["command"], "/opt/Kastalia App/kastalia-mcp");
        let args: Vec<&str> = server["args"].as_array().unwrap().iter().filter_map(serde_json::Value::as_str).collect();
        assert_eq!(args, ["--graph", "/home/me/graphs/default", "--principal", PAIRED]);
    }

    #[::core::prelude::v1::test]
    fn windows_paths_stay_valid_json() {
        let pairing = Pairing::new(r"C:\Program Files\Kastalia\kastalia-mcp.exe", Path::new(r"C:\Users\me\graphs\default"));
        let json: serde_json::Value = serde_json::from_str(&pairing.json).unwrap();
        assert_eq!(json["mcpServers"]["kastalia"]["command"], r"C:\Program Files\Kastalia\kastalia-mcp.exe");
    }
}

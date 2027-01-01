/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Fill Missing Audio: speaks every block of a page that says what to speak and has no clip yet and attaches the clips in one
// edit. The clips are made and staged on a worker, then checked against the graph as it is by then.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::time::Duration;

// Third Party Imports
use gpui_kit::{AppContext as _, Context, Window};

// Local Imports
use super::{Mode, explain};
use crate::app::Outliner;
use crate::snippet::BlockSpeech;
use kastalia_domain::{Graph, NodeId};
use kastalia_runtime::workspace::FileBatch;
use kastalia_voice::{Clip, Error, Speech};

/* === Constants === */

/// The most blocks Fill Missing Audio speaks in one go.
const FILL_LIMIT: usize = 200;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Clips staged on a worker, still subject to a final check against the open graph.
struct AudioFill {
    batch: FileBatch,
    targets: HashMap<NodeId, (String, bool)>,
    report: FillReport,
}

#[derive(Default)]
struct FillReport {
    added: usize,
    reused: usize,
    different: usize,
    changed: usize,
    skipped: usize,
    problem: Option<String>,
    stopped: Option<String>,
    attachment: Option<String>,
    unsaved: bool,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl AudioFill {
    fn prepare(
        batch: FileBatch, blocks: Vec<(NodeId, String)>, spoken: Vec<Result<BlockSpeech, String>>,
        mut speak: impl FnMut(String) -> Result<Clip, Error>,
    ) -> Self {
        let mut fill = Self {
            batch,
            targets: HashMap::new(),
            report: FillReport::default(),
        };
        let report = &mut fill.report;
        let mut made = 0;
        report.different = spoken.iter().filter(|words| matches!(words, Ok(BlockSpeech::Different))).count();
        for ((block, content), words) in blocks.into_iter().zip(spoken) {
            let text = match words {
                Ok(BlockSpeech::Silent | BlockSpeech::Different) => continue,
                Ok(BlockSpeech::Words(text)) => text,
                Err(error) => {
                    report.skipped += 1;
                    report.problem.get_or_insert(error);
                    continue;
                }
            };
            if made == FILL_LIMIT {
                break;
            }
            let clip = match speak(text) {
                Ok(clip) => clip,
                Err(error) => {
                    let message = explain(&error, Mode::Speak);
                    if matches!(
                        error,
                        Error::InvalidKey(_) | Error::ApiNotEnabled(_) | Error::PermissionDenied(_) | Error::Network(_) | Error::Quota(_)
                    ) {
                        report.stopped = Some(message);
                        break;
                    }
                    report.skipped += 1;
                    report.problem.get_or_insert(message);
                    continue;
                }
            };
            made += 1;
            let name = clip.key.file_name(clip.audio.format);
            match fill.batch.stage(block, &name, &clip.audio.bytes) {
                Ok(()) => {
                    fill.targets.insert(block, (content, clip.cached));
                }
                Err(error) => {
                    report.attachment.get_or_insert_with(|| error.to_string());
                }
            }
        }
        fill
    }

    fn attach(mut self, workspace: &mut kastalia_runtime::Workspace, current: bool, editing: Option<&(NodeId, String)>) -> FillReport {
        let mut report = self.report;
        let (mut added, mut reused) = (0, 0);
        workspace.read(|graph| {
            self.batch.retain(|block| {
                let (original, cached) = &self.targets[&block];
                let unchanged = current
                    && editing.is_none_or(|(id, text)| *id != block || text == original)
                    && graph.node(block).is_some_and(|node| node.content == *original && !has_clip(graph, node));
                if unchanged {
                    added += 1;
                    reused += usize::from(*cached);
                } else {
                    report.changed += 1;
                }
                unchanged
            })
        });
        let revision = workspace.revision();
        let result = self.batch.commit(workspace);
        // A failed SQLite write can leave the entire edit applied in memory.
        if result.is_ok() || workspace.revision() != revision {
            (report.added, report.reused) = (added, reused);
        }
        if let Err(error) = result {
            report.unsaved = !workspace.is_saved();
            report.attachment.get_or_insert_with(|| error.to_string());
        }
        report
    }
}

impl FillReport {
    fn message(&self, speaking: &str) -> String {
        let mut parts = Vec::new();
        if self.added > 0 || self.attachment.is_some() {
            let plural = if self.added == 1 { "" } else { "s" };
            let reused = if self.reused > 0 { format!(", {} already made", self.reused) } else { String::new() };
            parts.push(format!("Added audio in {speaking} to {} block{plural}{reused}.", self.added));
        }
        if let Some(error) = &self.attachment {
            if self.unsaved {
                parts.push(format!("Not saved: {error}. Recent edits are kept in memory until the next save."));
            } else {
                parts.push(format!("Could not attach audio: {error}"));
            }
        }
        if let Some(error) = &self.stopped {
            parts.push(format!("Stopped. {error}"));
        }
        if self.different > 0 {
            let blocks = if self.different == 1 { "1 block has".to_owned() } else { format!("{} blocks have", self.different) };
            parts.push(format!("{blocks} several texts to speak; give each its own block."));
        }
        if self.changed > 0 {
            parts.push(format!("Skipped {} because the block, audio or Typst project changed.", self.changed));
        }
        if let Some(error) = &self.problem {
            parts.push(format!("Skipped {}. {error}", self.skipped));
        }
        if parts.is_empty() { "Nothing on this page needs audio.".to_owned() } else { parts.join(" ") }
    }
}

impl Outliner {
    /// Adds a spoken clip under every block of the shown page that says what to speak and has none yet, in the
    /// language and voice Text to Speech last used. A word already spoken comes from the cache.
    pub(crate) fn fill_missing_audio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only() {
            self.inform("You can only read this graph, so no audio was added.");
            return cx.notify();
        }
        let Some(page) = self.shown_page() else {
            self.inform("Open a page first.");
            return cx.notify();
        };
        let Some(services) = self.voice_services() else {
            self.inform("Add a Google Cloud API key under Settings > Speech and Translation first.");
            return cx.notify();
        };
        let speech = &self.settings.speech;
        let Some((language, voice)) =
            speech.language.clone().and_then(|language| speech.voices.get(&language).cloned().map(|voice| (language, voice)))
        else {
            self.inform("Add a clip with Text to Speech first. Fill Missing Audio uses that language and voice.");
            return cx.notify();
        };
        let rate = speech.rate;
        // The Block Being Typed In Is Usually One to Speak, so Its Text Reaches the Graph First.
        if !self.commit_text(window, cx) {
            return cx.notify();
        }
        let speaking = format!("{language}, voice {}", voice.strip_prefix(language.as_str()).unwrap_or(&voice).trim_start_matches('-'));
        let evaluator = self.snippets.evaluator();
        let Some(project) = evaluator.current_project() else {
            self.inform("Typst files are still syncing. Try again in a moment.");
            return cx.notify();
        };
        let fingerprint = project.fingerprint();
        let blocks: Vec<(NodeId, String)> = self.workspace.read(|graph| {
            graph
                .subtree(page)
                .into_iter()
                .filter_map(|id| {
                    let node = graph.node(id)?;
                    (node.content.contains('#') && !has_clip(graph, node)).then(|| (id, node.content.clone()))
                })
                .collect()
        });
        if blocks.is_empty() {
            self.inform("Nothing on this page needs audio.");
            return cx.notify();
        }
        self.inform(format!("Filling missing audio in {speaking}…"));
        cx.notify();
        let batch = self.workspace.file_batch();
        let filling = cx.background_spawn(async move {
            let contents: Vec<_> = blocks.iter().map(|(_, content)| content.as_str()).collect();
            let spoken = evaluator.speech(&project, &contents, Duration::from_secs(60));
            AudioFill::prepare(batch, blocks, spoken, |text| {
                services.speaker.speak(&Speech {
                    text,
                    language: language.clone(),
                    voice: voice.clone(),
                    rate,
                })
            })
        });
        cx.spawn(async move |this, cx| {
            let fill = filling.await;
            this.update(cx, |this, cx| {
                if !fill.batch.belongs_to(&this.workspace) {
                    return;
                }
                if this.read_only() {
                    this.inform("You can only read this graph now, so no audio was added.");
                    return cx.notify();
                }
                let current = this.snippets.evaluator().current_project().is_some_and(|p| p.fingerprint() == fingerprint);
                let editing = this.editing.map(|id| (id, this.editor.read(cx).value().to_string()));
                let report = fill.attach(&mut this.workspace, current, editing.as_ref());
                let message = report.message(&speaking);
                if report.attachment.is_some() || report.stopped.is_some() {
                    this.notice = None;
                    this.status = Some(message.into());
                } else {
                    this.inform(message);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn has_clip(graph: &Graph, node: &kastalia_domain::Node) -> bool {
    let clip = |node| kastalia_domain::file_block::files(node).iter().any(is_clip);
    clip(node) || node.children.iter().any(|id| graph.node(*id).is_some_and(clip))
}

/// Whether `file` is a clip Text to Speech or Fill Missing Audio made.
fn is_clip(file: &kastalia_domain::File) -> bool {
    file.mime.starts_with("audio/") && file.name.starts_with("kastalia-")
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_voice::clip_key;

    #[test]
    fn fill_progress() {
        use kastalia_runtime::Workspace;
        use kastalia_voice::{Audio, AudioFormat, Provider, ProviderKind};
        let mut ws = Workspace::open_in_memory().unwrap();
        let blocks: Vec<_> = ["long", "cat", "pair", "quota", "later"]
            .into_iter()
            .map(|title| {
                let page = ws.page(title).unwrap();
                (ws.read(|g| g.node(page).unwrap().children[0]), String::new())
            })
            .collect();
        let cat = blocks[1].0;
        let words = ["long", "cat", "pair", "quota", "later"]
            .map(|text| Ok(if text == "pair" { BlockSpeech::Different } else { BlockSpeech::Words(text.to_owned()) }));
        let fill = AudioFill::prepare(ws.file_batch(), blocks, words.into(), |text| match text.as_str() {
            "long" => Err(Error::Invalid("speech text exceeds 5000 UTF-8 bytes")),
            "quota" => Err(Error::Quota(String::new())),
            "cat" => {
                let speech = Speech {
                    text,
                    language: "en".into(),
                    voice: "en-A".into(),
                    rate: 1.,
                };
                let provider = Provider {
                    id: "test".into(),
                    name: "test".into(),
                    revision: String::new(),
                    kind: ProviderKind::Local,
                };
                Ok(Clip {
                    key: clip_key(&speech, &provider, AudioFormat::Mp3),
                    audio: Audio {
                        bytes: b"ID3".to_vec(),
                        format: AudioFormat::Mp3,
                    },
                    cached: true,
                })
            }
            _ => panic!("unexpected speech: {text}"),
        });
        let report = fill.attach(&mut ws, true, None);
        assert_eq!((report.added, report.reused, report.different, report.skipped), (1, 1, 1, 1));
        assert!(report.stopped.is_some());
        let message = report.message("en-A");
        assert!(message.contains("5000") && message.contains("quota") && message.contains("different words"));
        assert!(ws.read(|g| has_clip(g, g.node(cat).unwrap())));
    }

    #[test]
    fn changed_targets() {
        use kastalia_domain::EditBlock;
        use kastalia_runtime::Workspace;
        let mut ws = Workspace::open_in_memory().unwrap();
        let ids = ["changed", "editing", "already", "current"].map(|title| {
            let page = ws.page(title).unwrap();
            ws.read(|g| g.node(page).unwrap().children[0])
        });
        let prepare = || {
            let mut batch = ws.file_batch();
            for id in ids {
                batch.stage(id, "kastalia-clip.mp3", b"ID3").unwrap();
            }
            AudioFill {
                batch,
                targets: ids.map(|id| (id, (String::new(), false))).into(),
                report: FillReport::default(),
            }
        };
        let stale = prepare();
        let mut fill = prepare();
        assert_eq!(stale.attach(&mut ws, false, None).changed, 4);
        ws.apply(EditBlock {
            block: ids[0],
            content: "different".into(),
        })
        .unwrap();
        ws.add_files(ids[2], &[("kastalia-other.mp3".into(), b"ID3".to_vec())]).unwrap();
        fill.report.attachment = Some("first failure".into());
        let report = fill.attach(&mut ws, true, Some(&(ids[1], "typing".into())));
        assert_eq!((report.added, report.changed), (1, 3));
        assert_eq!(ws.read(|g| ids.map(|id| g.node(id).unwrap().children.len())), [0, 0, 1, 1]);
        let message = report.message("en-A");
        assert!(message.contains("1 block") && message.contains("first failure"));
        let failed = FillReport {
            attachment: Some("disk full".into()),
            ..FillReport::default()
        };
        assert!(failed.message("en-A").contains("disk full"));
    }
}

/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// Images for the Typst function calls in rendered blocks that are not drawn as text, such as
// `#box(stroke: red)[x]`, and for formulas that use Typst code. `kastalia-math` typesets each in a
// sandboxed worker process; this asks for them off the UI thread, turns the answer into an image
// at the window's scale and keeps it. Rendering a block only looks snippets up and notes the ones
// it is missing, and `start` asks the workers for those once the frame is built, so typing and
// scrolling never wait for Typst. A snippet not ready yet shows its source.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

// Third Party Imports
use gpui_kit::*;
use image::{Frame, RgbaImage};
use sha2::{Digest, Sha256};

// Local Imports
use crate::app::Outliner;
use crate::math::Shown;
use crate::page::AtRest;
use crate::theme::TEXT_SIZE;
use kastalia_domain::markup::{Inline, InlineKind, parse};
use kastalia_engine::model::BlockInfo;
use kastalia_math::cards::BlockCards;
use kastalia_math::snippet::{Job, Request};
use kastalia_plugins::runtime::{AnkiEvaluator, EvaluationContext};
use kastalia_protocol::plugin::v1::AnkiNote;
use kastalia_typst::Project;

/* === Constants === */

/// Snippets typeset at once; more wait for the next frame, so a page of them cannot start a crowd
/// of workers.
const IN_FLIGHT: usize = 4;

/// Snippet images kept before the cache starts over.
const IMAGE_LIMIT: usize = 512;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The snippets of the open window, at its scale and text zoom.
pub struct Snippets {
    evaluator: Arc<Evaluator>,
    scale: Cell<f32>,
    zoom: Cell<f32>,

    /// Bumped whenever the scale or zoom changes, so answers to older requests are dropped.
    generation: Cell<u64>,
    states: RefCell<HashMap<Key, State>>,
    wanted: RefCell<Vec<Request>>,
    in_flight: Cell<usize>,
    retired: RefCell<Vec<Arc<RenderImage>>>,
}

/// The window and this graph's plugin manager share the worker cache and project.
pub(crate) struct Evaluator {
    service: Arc<kastalia_math::snippet::Snippets>,
    project: RwLock<ProjectState>,
}

#[derive(Default)]
struct ProjectState {
    project: Arc<Project>,
    current: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    source: String,
    ink: [u8; 4],
    size: u32,
}

/* === Enums === */

/// Every note on a block shares the same audio attachment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BlockSpeech {
    Silent,
    Words(String),
    Different,
}

/// Where one snippet stands.
#[derive(Clone, Debug)]
pub enum State {
    /// Waiting for a worker, or for room to start one.
    Pending,
    Ready(Shown),

    /// Typst's message for a snippet that does not typeset.
    Failed(String),
}

/* === Traits === */

/* === Implementations === */

impl Snippets {
    /// Typesets through workers started from `program`.
    pub fn new(program: PathBuf) -> Self {
        Self::with_service(kastalia_math::snippet::Snippets::new(program))
    }

    pub fn with_service(service: kastalia_math::snippet::Snippets) -> Self {
        Self {
            evaluator: Arc::new(Evaluator {
                service: Arc::new(service),
                project: RwLock::default(),
            }),
            scale: Cell::new(1.),
            zoom: Cell::new(1.),
            generation: Cell::new(0),
            states: RefCell::default(),
            wanted: RefCell::default(),
            in_flight: Cell::new(0),
            retired: RefCell::default(),
        }
    }

    /// Follows the window's scale and the text zoom; a change typesets every snippet again.
    pub fn set_view(&self, scale: f32, zoom: f32) {
        if scale != self.scale.get() || zoom != self.zoom.get() {
            self.scale.set(scale);
            self.zoom.set(zoom);
            self.retire();
        }
    }

    /// A retiring manager must never see the next graph's project.
    pub fn reset_project(&mut self) {
        self.evaluator = Arc::new(Evaluator {
            service: self.service(),
            project: RwLock::default(),
        });
        self.retire();
    }

    pub(crate) fn evaluator(&self) -> Arc<Evaluator> {
        self.evaluator.clone()
    }

    /// Typesets with the Typst files of `project` from now on, every snippet on screen again.
    pub fn set_project(&self, project: Arc<Project>, current: bool) {
        let mut state = self.evaluator.project.write().unwrap_or_else(|e| e.into_inner());
        state.current = current;
        if project.fingerprint() != state.project.fingerprint() {
            state.project = project;
            drop(state);
            self.retire();
        }
    }

    /// Keep drawing the last loaded project while sends wait for a complete pass.
    pub fn project_pending(&self) {
        self.evaluator.project.write().unwrap_or_else(|e| e.into_inner()).current = false;
    }

    /// The workers and cache behind these snippets, for typesetting outside the window, such as exports.
    pub fn service(&self) -> Arc<kastalia_math::snippet::Snippets> {
        self.evaluator.service.clone()
    }

    /// The state of the snippet `source` set in `ink` at `scale` times the text size. One not asked
    /// for yet is noted for [`Self::start`] and is pending meanwhile.
    pub fn state(&self, source: &str, ink: Hsla, scale: f32) -> State {
        let size = TEXT_SIZE * self.zoom.get() * scale;
        let key = Key {
            source: source.to_owned(),
            ink: bytes(ink),
            size: size.to_bits(),
        };
        if let Some(state) = self.states.borrow().get(&key) {
            return state.clone();
        }
        let request = Request {
            source: key.source.clone(),
            size,
            scale: self.scale.get(),
            ink: key.ink,
        };
        // An Answer the Service Already Holds Needs No Worker.
        if let Some(answer) = self.evaluator.service.cached(job(&request, &self.evaluator.project())) {
            let state = state_of(&answer);
            self.states.borrow_mut().insert(key, state.clone());
            return state;
        }
        let mut wanted = self.wanted.borrow_mut();
        if !wanted.contains(&request) {
            wanted.push(request);
        }
        State::Pending
    }

    /// Asks workers for the snippets the last frame was missing, a few at a time.
    pub fn start(&self, cx: &mut Context<Outliner>) {
        let mut wanted = self.wanted.borrow_mut();
        while self.in_flight.get() < IN_FLIGHT && !wanted.is_empty() {
            let request = wanted.remove(0);
            let key = Key {
                source: request.source.clone(),
                ink: request.ink,
                size: request.size.to_bits(),
            };
            if self.states.borrow().contains_key(&key) {
                continue;
            }
            if self.states.borrow().len() >= IMAGE_LIMIT {
                self.retire();
            }
            self.states.borrow_mut().insert(key.clone(), State::Pending);
            self.in_flight.set(self.in_flight.get() + 1);
            let (service, generation, project) = (self.service(), self.generation.get(), self.evaluator.project());
            let typesetting = cx.background_spawn(async move { state_of(&service.get(job(&request, &project))) });
            cx.spawn(async move |this, cx| {
                let state = typesetting.await;
                this.update(cx, |this, cx| {
                    let snippets = &this.snippets;
                    snippets.in_flight.set(snippets.in_flight.get().saturating_sub(1));
                    if snippets.generation.get() == generation {
                        snippets.states.borrow_mut().insert(key, state);
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        // Requests Left Over Are Noted Again by the Frame an Answer's Notify Brings.
        wanted.clear();
    }

    /// Frees the atlas space of images the cache let go of.
    pub fn release(&self, window: &mut Window) {
        for image in self.retired.borrow_mut().drain(..) {
            window.drop_image(image).ok();
        }
    }

    fn retire(&self) {
        self.generation.set(self.generation.get() + 1);
        let mut retired = self.retired.borrow_mut();
        retired.extend(self.states.borrow_mut().drain().filter_map(|(_, state)| match state {
            State::Ready(shown) => Some(shown.image),
            _ => None,
        }));
    }
}

impl AnkiEvaluator for Evaluator {
    fn evaluate(&self, blocks: &[BlockInfo], context: &EvaluationContext<'_>) -> Vec<Result<Vec<AnkiNote>, String>> {
        let contents: Vec<&str> = blocks.iter().map(|block| block.content.as_str()).collect();
        self.notes(&contents, || {
            context.check().map_err(|_| kastalia_math::Error::Stopped)?;
            Ok(context.deadline().saturating_duration_since(tokio::time::Instant::now()))
        })
    }
}

impl Evaluator {
    pub(crate) fn speech(&self, project: &Arc<Project>, contents: &[&str], within: Duration) -> Vec<Result<BlockSpeech, String>> {
        let deadline = std::time::Instant::now() + within;
        let remaining = || deadline.checked_duration_since(std::time::Instant::now()).ok_or(kastalia_math::Error::Stopped);
        self.notes_for(project, contents, remaining)
            .into_iter()
            .map(|notes| {
                notes.map(|notes| {
                    let mut texts = notes.into_iter().flat_map(|note| note.speak).filter(|text| !text.trim().is_empty());
                    let Some(first) = texts.next() else { return BlockSpeech::Silent };
                    if texts.any(|text| text != first) { BlockSpeech::Different } else { BlockSpeech::Words(first) }
                })
            })
            .collect()
    }

    fn project(&self) -> Arc<Project> {
        self.project.read().unwrap_or_else(|e| e.into_inner()).project.clone()
    }

    pub(crate) fn current_project(&self) -> Option<Arc<Project>> {
        let state = self.project.read().unwrap_or_else(|e| e.into_inner());
        state.current.then(|| state.project.clone())
    }

    fn notes(&self, blocks: &[&str], remaining: impl Fn() -> kastalia_math::Result<Duration>) -> Vec<Result<Vec<AnkiNote>, String>> {
        self.notes_for(&self.project(), blocks, remaining)
    }

    fn notes_for(
        &self, project: &Arc<Project>, blocks: &[&str], remaining: impl Fn() -> kastalia_math::Result<Duration>,
    ) -> Vec<Result<Vec<AnkiNote>, String>> {
        let syncing = || vec![Err("Typst files are still syncing; try again in a moment".to_owned()); blocks.len()];
        let changed = || self.current_project().is_none_or(|latest| !Arc::ptr_eq(project, &latest));
        if changed() {
            return syncing();
        }
        // The renderer compiles each inline separately. Keep those boundaries
        // (including citation selection), then regroup by block for the plugin.
        let mut sources = Vec::new();
        let mut ranges = Vec::with_capacity(blocks.len());
        for block in blocks {
            if let Err(error) = remaining() {
                return vec![Err(error.to_string()); blocks.len()];
            }
            let start = sources.len();
            if AtRest::of(block).is_none() {
                sources.extend(parse(block).iter().filter_map(source));
            }
            ranges.push(start..sources.len());
        }
        let overlay = (!project.files().is_empty()).then_some(project.as_ref());
        let cards = self.service.evaluate_with_budget(overlay, &sources, &remaining);
        if changed() {
            return syncing();
        }
        blocks
            .iter()
            .zip(ranges)
            .map(|(block, range)| {
                remaining().map_err(|e| e.to_string())?;
                if range.is_empty() {
                    return Ok(Vec::new());
                }
                let cards = cards.as_ref().map_err(|e| e.to_string())?;
                block_notes(project, block, &cards[range])
            })
            .collect()
    }
}

/* === Public Functions === */

/// Only these runs are sent to Typst, both for drawing and for card evaluation.
pub fn source(inline: &Inline) -> Option<String> {
    match (inline.kind == InlineKind::Typst, inline.style.math) {
        (true, _) => Some(inline.text.clone()),
        (false, true) if kastalia_math::has_code(&inline.text) => Some(format!("${}$", inline.text)),
        _ => None,
    }
}

/// `request` with the project's files, or on its own when the project has none.
pub fn job<'a>(request: &'a Request, project: &'a Project) -> Job<'a> {
    if project.files().is_empty() { Job::from(request) } else { request.with_project(project) }
}

/* === Private Functions === */

fn block_notes(project: &Project, content: &str, cards: &[Arc<BlockCards>]) -> Result<Vec<AnkiNote>, String> {
    if let Some(error) = cards.iter().find_map(|c| c.error.as_ref()) {
        return Err(error.clone());
    }
    let mut hash = Sha256::new();
    hash.update(kastalia_math::cards::fingerprint(Some(project), content));
    Ok(cards
        .iter()
        .flat_map(|c| &c.notes)
        .enumerate()
        .map(|(index, note)| AnkiNote {
            model: note.model.clone(),
            deck: note.deck.clone(),
            fields: note.fields.iter().map(|(name, value)| (name.clone(), value.clone())).collect(),
            speak: note.speak.iter().cloned().collect(),
            tags: note.tags.clone(),
            card_key: index.to_string(),
            fingerprint: hash.clone().chain_update((index as u64).to_le_bytes()).finalize().to_vec(),
            ..Default::default()
        })
        .collect())
}

fn state_of(answer: &kastalia_math::Result<kastalia_math::snippet::Snippet>) -> State {
    match answer {
        Ok(snippet) => {
            let mut pixels = Vec::with_capacity(snippet.rgba.len());
            // GPUI Draws Straight BGRA.
            for [red, green, blue, alpha] in snippet.rgba.as_chunks::<4>().0 {
                pixels.extend_from_slice(&[*blue, *green, *red, *alpha]);
            }
            match RgbaImage::from_raw(snippet.pixel_width, snippet.pixel_height, pixels) {
                Some(buffer) => State::Ready(Shown {
                    image: Arc::new(RenderImage::new([Frame::new(buffer)])),
                    width: snippet.width,
                    height: snippet.height,
                    baseline: snippet.baseline,
                    display: false,
                }),
                None => State::Failed("the image Typst drew is the wrong size".into()),
            }
        }
        Err(error) => State::Failed(error.to_string()),
    }
}

fn bytes(color: Hsla) -> [u8; 4] {
    let rgba = Rgba::from(color);
    [rgba.r, rgba.g, rgba.b, rgba.a].map(|channel| (channel.clamp(0., 1.) * 255.).round() as u8)
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn child() {
        use std::io::Write;
        if std::env::var_os("KASTALIA_TYPST_CHILD").is_some() {
            std::io::stdout().write_all(&[0]).unwrap();
            std::process::exit(if kastalia_math::snippet::serve() == std::process::ExitCode::SUCCESS { 0 } else { 1 });
        }
    }

    #[::core::prelude::v1::test]
    fn plugin_cards() {
        use kastalia_engine::{Graph, Outline};
        let mut snippets = Snippets::with_service(kastalia_math::snippet::Snippets::with_worker(vec![
            std::env::current_exe().unwrap(),
            "--exact".into(),
            "snippet::tests::child".into(),
            "--nocapture".into(),
        ]));
        let evaluator = snippets.evaluator();
        let folder = tempfile::tempdir().unwrap();
        let kinds = r#"#import "/kastalia.typ": anki-note
            #let word(body) = anki-note(model: "Word", deck: "Study", fields: (Front: body), speak: body, tags: ("vocab",))
            #let pair() = [#word[A] #anki-note(model: "Word", deck: "Study", fields: (Front: "B"))]"#;
        let reload = |text: &str| {
            std::fs::write(folder.path().join("anki.typ"), text).unwrap();
            snippets.set_project(Arc::new(Project::load(&folder.path().join("user"), folder.path()).unwrap()), true);
        };
        reload(kinds);
        let mut graph = Graph::in_memory().unwrap();
        let inputs = [
            "= #study [[Page]] #word[*First*] and #word[Second]",
            "#word[discard] #unknown()",
            "#pair()",
            "Other text #word[*First*] and #word[Second]",
            "`#word[raw]` #box[ordinary]",
            "```typst\n#word[example]\n```",
            r"\#word[escaped]",
            "#columns(2)",
            "#grid(columns: 2)",
        ];
        let page = graph.create_page("Study", &inputs.map(Outline::new)).unwrap();
        let blocks = graph.children(page).unwrap();
        let contents: Vec<&str> = blocks.iter().map(|block| block.content.as_str()).collect();
        let evaluate = || evaluator.notes(&contents, || Ok(Duration::MAX));
        let results = evaluate();
        let first = results[0].as_ref().unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].card_key, "0");
        assert_eq!(first[1].card_key, "1");
        assert_eq!(first[0].model, "Word");
        assert_eq!(first[0].deck, "Study");
        assert_eq!(first[0].fields["Front"], "<b>First</b>");
        assert_eq!(first[0].speak, ["First"]);
        assert_eq!(first[0].tags, ["vocab"]);
        assert_eq!(first[1].fields["Front"], "Second");
        let input = kastalia_math::cards::fingerprint(Some(&evaluator.project()), inputs[0]);
        assert_eq!(first[0].fingerprint, Sha256::new().chain_update(input).chain_update(0u64.to_le_bytes()).finalize().to_vec());
        assert_ne!(first[0].fingerprint, first[1].fingerprint);
        assert!(results[1].as_ref().unwrap_err().contains("unknown"));
        let pair = results[2].as_ref().unwrap();
        let positions = pair.iter().map(|n| (n.card_key.as_str(), n.fields["Front"].as_str())).collect::<Vec<_>>();
        assert_eq!(positions, [("0", "A"), ("1", "B")]);
        assert!(pair[1].speak.is_empty());
        let snapshot = evaluator.project();
        let words = ["#word[Hello] #word[Hello]", "#pair()", "plain", "#word[cat] #word[dog]"];
        let spoken = evaluator.speech(&snapshot, &words, Duration::from_secs(60));
        assert_eq!(
            spoken,
            [
                Ok(BlockSpeech::Words("Hello".into())),
                Ok(BlockSpeech::Words("A".into())),
                Ok(BlockSpeech::Silent),
                Ok(BlockSpeech::Different)
            ]
        );
        let other = &results[3].as_ref().unwrap()[0];
        assert_eq!(other.fields, first[0].fields);
        assert_ne!(other.fingerprint, first[0].fingerprint);
        assert!(results[4..].iter().all(|r| r.as_ref().unwrap().is_empty()));
        snippets.project_pending();
        assert_eq!(evaluate(), vec![Err("Typst files are still syncing; try again in a moment".into()); inputs.len()]);
        reload(kinds);
        assert_eq!(evaluate(), results);
        reload(&kinds.replace("Study", "New"));
        assert!(evaluator.speech(&snapshot, &words, Duration::from_secs(60)).iter().all(Result::is_err));
        let changed = evaluate();
        let updated = &changed[0].as_ref().unwrap()[0];
        assert_eq!(updated.deck, "New");
        assert_ne!(updated.fingerprint, first[0].fingerprint);
        snippets.reset_project();
        assert_eq!(evaluate(), changed);
        assert!(snippets.evaluator().project().files().is_empty());
    }

    #[::core::prelude::v1::test]
    fn missing_snippets_are_noted_once_and_kept_answers_need_no_worker() {
        let snippets = Snippets::with_service(kastalia_math::snippet::Snippets::with_worker(vec![PathBuf::from("/no/such/worker")]));
        let ink = hsla(0., 0., 0.1, 1.);
        assert!(matches!(snippets.state("#box[x]", ink, 1.), State::Pending));
        assert!(matches!(snippets.state("#box[x]", ink, 1.), State::Pending));
        assert_eq!(snippets.wanted.borrow().len(), 1);
        let request = snippets.wanted.borrow()[0].clone();
        snippets.service().get(&request);
        assert!(matches!(snippets.state("#box[x]", ink, 1.), State::Failed(message) if message.contains("cannot start Typst")));
    }
}

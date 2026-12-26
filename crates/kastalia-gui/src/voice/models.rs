/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The speech and translation models on this device: which ones are here, the one being downloaded
// or removed, and their rows in Settings. It knows nothing of the graph or the dialogs that use it.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

// Third Party Imports
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

// Local Imports
use super::{Choice, cached_translator};
use crate::components::{h_stack, v_stack};
use crate::theme::{Palette, ui};
use kastalia_voice::{Error, LOCAL_MODELS, LocalModel, LocalTranslator, TRANSLATION_PAIRS, Translations};

/* === Constants === */

/// The languages on-device translation covers, besides English.
pub(super) const TRANSLATION_LANGUAGES: [(&str, &str); 6] =
    [("de", "German"), ("ru", "Russian"), ("zh", "Chinese"), ("it", "Italian"), ("fr", "French"), ("es", "Spanish")];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// The models on this device.
pub(super) struct Models {
    store: kastalia_voice::Models,

    /// Whether each model is here, once a scan has looked.
    installed: HashMap<&'static str, bool>,

    /// Counts scans, so only the latest one's answer is kept.
    scan: u64,

    removing: Option<&'static str>,
    download: Option<Download>,

    /// What went wrong with a model last.
    errors: HashMap<&'static str, String>,

    /// The translator over the installed models, made again when they change.
    translator: Option<Arc<Translations>>,
}

/// A model download in progress.
struct Download {
    model: &'static LocalModel,
    blocked: Option<&'static str>,
    done: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Models {
    pub(super) fn new(store: kastalia_voice::Models) -> Self {
        Self {
            store,
            installed: HashMap::new(),
            scan: 0,
            removing: None,
            download: None,
            errors: HashMap::new(),
            translator: None,
        }
    }

    /// Where the models are kept.
    pub(super) fn store(&self) -> &kastalia_voice::Models {
        &self.store
    }

    pub(super) fn is_removing(&self, id: &str) -> bool {
        self.removing == Some(id)
    }

    /// The translator over the installed models, which remembers what it translated.
    pub(super) fn translator(&mut self) -> Arc<Translations> {
        let store = &self.store;
        self.translator.get_or_insert_with(|| cached_translator(Arc::new(LocalTranslator::new(store)))).clone()
    }

    pub(super) fn can_translate(&self, from: &str, to: &str) -> bool {
        let direct = |a, b| TRANSLATION_PAIRS.iter().any(|pair| pair.from == a && pair.to == b && self.has(pair.model.id));
        from != to && (direct(from, to) || (direct(from, "en") && direct("en", to)))
    }

    /// The languages the installed models translate from, or with `from`, the ones they translate it to.
    pub(super) fn languages(&self, from: Option<&str>) -> Vec<Choice> {
        std::iter::once(("en", "English"))
            .chain(TRANSLATION_LANGUAGES)
            .filter(|&(code, _)| match from {
                Some(from) => self.can_translate(from, code),
                None => TRANSLATION_PAIRS.iter().any(|pair| pair.from == code && self.has(pair.model.id)),
            })
            .map(|(code, name)| Choice { code: code.into(), name: name.into() })
            .collect()
    }

    fn has(&self, id: &str) -> bool {
        self.installed.get(id) == Some(&true)
    }

    /// The models of `group` that are not here; `None` until a scan has looked.
    fn missing(&self, group: &[&'static LocalModel]) -> Option<Vec<&'static LocalModel>> {
        let mut missing = Vec::new();
        for &model in group {
            if !*self.installed.get(model.id)? {
                missing.push(model);
            }
        }
        Some(missing)
    }

    fn message(&self, id: &str) -> Option<String> {
        if self.download.as_ref().is_some_and(|active| active.blocked == Some(id)) {
            Some("Wait for the download to finish or cancel it first.".to_owned())
        } else {
            self.errors.get(id).cloned()
        }
    }

    /// Looks which models are here. Returns whether this scan was still the latest when it finished.
    pub(super) fn scan(&mut self, cx: &mut Context<Self>) -> Task<bool> {
        self.scan += 1;
        let scan = self.scan;
        let store = self.store.clone();
        let status = cx.background_spawn(async move {
            let catalog = LOCAL_MODELS.iter().chain(TRANSLATION_PAIRS.iter().map(|pair| &pair.model));
            catalog.map(|model| (model.id, store.installed(model.id))).collect::<HashMap<_, _>>()
        });
        cx.spawn(async move |this, cx| {
            let installed = status.await;
            this.update(cx, |this, cx| {
                if this.scan != scan {
                    return false;
                }
                if TRANSLATION_PAIRS.iter().any(|pair| installed.get(pair.model.id) != this.installed.get(pair.model.id)) {
                    this.translator = None;
                }
                this.installed = installed;
                cx.notify();
                true
            })
            .unwrap_or(false)
        })
    }

    fn download(&mut self, pending: std::vec::IntoIter<&'static LocalModel>, cx: &mut Context<Self>) {
        self.download_next(pending, Arc::default(), cx);
    }

    /// A click on Cancel applies to the whole sequence, even between directions.
    fn download_next(&mut self, mut pending: std::vec::IntoIter<&'static LocalModel>, cancel: Arc<AtomicBool>, cx: &mut Context<Self>) {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let Some(model) = pending.next() else { return };
        let id = model.id;
        if let Some(active) = &mut self.download {
            active.blocked = Some(id);
            cx.notify();
            return;
        }
        let done = Arc::new(AtomicU64::new(0));
        self.download = Some(Download {
            model,
            blocked: None,
            done: done.clone(),
            cancel: cancel.clone(),
        });
        self.errors.remove(id);
        let store = self.store.clone();
        cx.notify();
        let progress = done.clone();
        let token = cancel.clone();
        let task = cx.background_spawn(async move { store.download(id, |bytes, _| progress.store(bytes, Ordering::Relaxed), &token) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.download = None;
                this.scan(cx).detach();
                if let Err(error) = result {
                    this.errors.insert(
                        id,
                        match error {
                            Error::Cancelled => "Download cancelled.".to_owned(),
                            Error::Network(_) => "The model cannot be downloaded. Check the connection and try again.".to_owned(),
                            other => format!("The model could not be downloaded: {other}"),
                        },
                    );
                } else {
                    this.download_next(pending, cancel, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        // Redraws the Progress Until the Download Ends.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let going = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.download.as_ref().is_some_and(|active| Arc::ptr_eq(&active.done, &done))
                    })
                    .unwrap_or(false);
                if !going {
                    break;
                }
            }
        })
        .detach();
    }

    /// Removes a Whisper model or both directions of a translation language.
    fn remove(&mut self, group: Vec<&'static LocalModel>, cx: &mut Context<Self>) {
        let id = group[0].id;
        if self.removing.is_some() {
            return;
        }
        self.removing = Some(id);
        for model in &group {
            self.errors.remove(model.id);
        }
        cx.notify();
        let store = self.store.clone();
        let task = cx.background_spawn(async move { group.iter().try_for_each(|model| store.remove(model.id)) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.removing = None;
                if let Err(error) = result {
                    this.errors.insert(id, format!("Could not remove the model. {error}"));
                }
                this.scan(cx).detach();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/* === Public Functions === */

/// Both directions between English and the language `code`.
pub(super) fn translation_models(code: &str) -> Vec<&'static LocalModel> {
    TRANSLATION_PAIRS.iter().filter(|pair| pair.from == code || pair.to == code).map(|pair| &pair.model).collect()
}

/// The download in progress, of a translation model or of a speech one, with a button to cancel it. It
/// stays visible even after the provider selection changes.
pub(super) fn transfer(models: &Entity<Models>, translation: bool, palette: &Palette, cx: &App) -> Option<Div> {
    let download = models.read(cx).download.as_ref()?;
    if LOCAL_MODELS.contains(download.model) == translation {
        return None;
    }
    let done = download.done.load(Ordering::Relaxed);
    let percent = (done * 100).checked_div(download.model.bytes()).unwrap_or(0);
    let cancel = download.cancel.clone();
    Some(
        h_stack()
            .gap_2()
            .child(div().text_size(ui(12.)).text_color(palette.muted).child(format!("Downloading {} · {percent}%", download.model.name)))
            .child(Button::new("voice-model-cancel").label("Cancel").small().ghost().on_click(move |_, _, _| {
                cancel.store(true, Ordering::Relaxed);
            })),
    )
}

/// The state of `group` with buttons to download the missing models and remove the installed ones.
pub(super) fn model_row(
    models: &Entity<Models>, name: Option<&'static str>, group: Vec<&'static LocalModel>, palette: &Palette, cx: &App,
) -> Div {
    let this = models.read(cx);
    let id = group[0].id;
    let active = this.download.as_ref().is_some_and(|download| group.contains(&download.model));
    let message = group.iter().find_map(|model| this.message(model.id));
    let models = models.downgrade();
    let missing = this.missing(&group);
    let mut actions = Vec::new();
    let status = if this.removing == Some(id) {
        "Removing…".to_owned()
    } else if let Some(missing) = missing {
        let complete = missing.is_empty();
        let counted = if complete { &group } else { &missing };
        let size = counted.iter().map(|model| model.bytes()).sum::<u64>().div_ceil(1_000_000);
        let status = match (name, missing.as_slice()) {
            (None, []) => format!("Downloaded, {size} MB"),
            (None, _) => String::new(),
            (Some(_), []) => format!("Both directions downloaded, {size} MB"),
            (Some(_), [one]) => format!("{} missing", one.languages),
            (Some(_), _) => "Neither direction downloaded".to_owned(),
        };
        if !active {
            if missing.len() < group.len() {
                let remove = models.clone();
                actions.push(
                    Button::new(SharedString::from(format!("voice-model-remove-{id}")))
                        .small()
                        .label("Remove")
                        .ghost()
                        .disabled(this.removing.is_some())
                        .on_click(move |_, _, cx| {
                            remove.update(cx, |this, cx| this.remove(group.clone(), cx)).ok();
                        }),
                );
            }
            if !complete {
                actions.push(
                    Button::new(SharedString::from(format!("voice-model-{id}")))
                        .small()
                        .label(format!("Download {size} MB"))
                        .outline()
                        .on_click(move |_, _, cx| {
                            models.update(cx, |this, cx| this.download(missing.clone().into_iter(), cx)).ok();
                        }),
                );
            }
        }
        status
    } else {
        "Checking…".to_owned()
    };
    let details = v_stack()
        .when_some(name, |row, name| row.child(name))
        .when(!status.is_empty(), |row| row.child(div().text_size(ui(12.)).text_color(palette.muted).child(status)));
    v_stack()
        .gap_1()
        .child(h_stack().gap_2().justify_between().child(details).child(v_stack().gap_1().items_end().children(actions)))
        .when_some(message, |row, error| row.child(div().max_w(ui(240.)).text_size(ui(12.)).text_color(palette.danger).child(error)))
}

/* === Private Functions === */

/* === Tests === */

#[cfg(test)]
mod tests {
    // Standard Library Imports
    use std::fs;

    // Third Party Imports
    // Named One by One: a Glob Would Bring In `gpui_kit::test` in Place of the Standard `#[test]`.
    use gpui_kit::{AppContext as _, Context, Entity, TestAppContext};

    // Local Imports
    use super::{Arc, AtomicBool, Download, LOCAL_MODELS, Models, TRANSLATION_LANGUAGES, translation_models};

    impl Models {
        /// Makes `id` count as installed, or as missing, without a scan.
        pub(in crate::voice) fn mark(&mut self, id: &'static str, installed: bool) {
            self.installed.insert(id, installed);
        }

        pub(in crate::voice) fn is_installed(&self, id: &str) -> Option<bool> {
            self.installed.get(id).copied()
        }

        pub(in crate::voice) fn has_translator(&self) -> bool {
            self.translator.is_some()
        }

        pub(in crate::voice) fn remove_language(&mut self, code: &str, cx: &mut Context<Self>) {
            self.remove(translation_models(code), cx);
        }
    }

    fn models(cx: &mut TestAppContext, folder: &std::path::Path) -> Entity<Models> {
        let store = kastalia_voice::Models::new(folder);
        cx.new(|_| Models::new(store))
    }

    #[gpui_kit::test]
    fn cancellation_between_directions_stops_the_sequence(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        models(cx, folder.path()).update(cx, |this, cx| {
            let mut pending = translation_models("de").into_iter();
            pending.next().unwrap();
            this.download_next(pending, Arc::new(AtomicBool::new(true)), cx);
            assert!(this.download.is_none());
        });
    }

    #[gpui_kit::test]
    fn rows_wait_for_the_scan_and_retry_only_missing_directions(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        models(cx, folder.path()).update(cx, |this, _| {
            for (code, _) in TRANSLATION_LANGUAGES {
                let group = translation_models(code);
                assert_eq!(group.len(), 2);
                assert_eq!(this.missing(&group), None);
                group.iter().for_each(|model| this.mark(model.id, false));
                assert_eq!(this.missing(&group).unwrap(), group);
                this.mark(group[0].id, true);
                assert_eq!(this.missing(&group).unwrap(), [group[1]]);
                this.mark(group[1].id, true);
                assert!(this.missing(&group).unwrap().is_empty());
            }
            let whisper = &LOCAL_MODELS[0];
            this.mark(whisper.id, false);
            assert_eq!(this.missing(&[whisper]).unwrap(), [whisper]);
            this.mark(whisper.id, true);
            assert!(this.missing(&[whisper]).unwrap().is_empty());
        });
    }

    #[gpui_kit::test]
    fn removing_and_the_scan_after_it_run_in_the_background(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("base");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("current"), "abcdefghijklmnop").unwrap();
        let models = models(cx, folder.path());
        models.update(cx, |this, cx| {
            this.mark("base", true);
            this.remove(vec![&LOCAL_MODELS[0]], cx);
            assert!(this.is_removing("base"));
        });
        cx.run_until_parked();
        models.read_with(cx, |this, _| {
            assert_eq!(this.removing, None);
            assert_eq!(this.is_installed("base"), Some(false));
            assert_eq!(this.is_installed("small"), Some(false));
            assert!(!root.join("current").exists());
        });
    }

    #[gpui_kit::test]
    fn a_second_download_waits_and_messages_stay_with_their_model(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        models(cx, folder.path()).update(cx, |this, cx| {
            this.download = Some(Download {
                model: &LOCAL_MODELS[0],
                blocked: None,
                done: Arc::default(),
                cancel: Arc::default(),
            });
            this.download(vec![&LOCAL_MODELS[1]].into_iter(), cx);
            assert_eq!(this.download.as_ref().unwrap().model.id, "base");
            assert!(this.message("small").unwrap().contains("cancel"));
            this.download = None;
            this.errors.insert("base", "Download cancelled.".into());
            assert_eq!(this.message("small"), None);
            assert_eq!(this.message("base").as_deref(), Some("Download cancelled."));
        });
    }
}

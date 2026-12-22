/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Offline OPUS-MT translation. Dispatch [WORKER_FLAG] to [serve] before application startup.

mod catalog;
mod inference;
mod tokenizer;
mod worker;

pub use catalog::{TRANSLATION_PAIRS, TranslationPair};
pub use worker::serve;

use std::path::Path;
use std::sync::Mutex;

use crate::worker::Worker;
use crate::{Error, Language, Models, Passage, Provider, ProviderKind, Result, Translation, Translator};

/// Re-execute the application as a local translation worker.
pub const WORKER_FLAG: &str = "--translate-marian";
const MAX_CHARS: usize = 5_000;

static WORKERS: [Mutex<Option<Worker>>; TRANSLATION_PAIRS.len()] = [const { Mutex::new(None) }; TRANSLATION_PAIRS.len()];

/// Translate with installed directional models, optionally through English.
pub struct LocalTranslator {
    models: Models,
    provider: Provider,
}

impl LocalTranslator {
    /// Watch the given catalog directory for installed models. No network or model loading.
    pub fn new(models: &Models) -> Self {
        // The provider is shared by all routes. The passage key separately identifies the direction.
        let revisions = TRANSLATION_PAIRS.iter().map(|p| p.model.revision).collect::<Vec<_>>().join("-");
        Self {
            models: models.clone(),
            provider: Provider {
                id: "opus-mt".into(),
                name: "OPUS-MT".into(),
                revision: format!("candle-marian-3-{revisions}"),
                kind: ProviderKind::Local,
            },
        }
    }

    /// Check a specific direction, including a possible two-model route.
    pub fn can_translate(&self, from: &str, to: &str) -> bool {
        self.route(from, to).is_some()
    }

    fn route(&self, from: &str, to: &str) -> Option<(usize, Option<usize>)> {
        let direct =
            |a: &str, b: &str| TRANSLATION_PAIRS.iter().position(|p| p.from == a && p.to == b && self.models.installed(p.model.id));
        if from == to {
            return None;
        }
        if let Some(index) = direct(from, to) {
            return Some((index, None));
        }
        Some((direct(from, "en")?, Some(direct("en", to)?)))
    }

    fn leg(&self, index: usize, text: &str) -> Result<String> {
        validate(text)?;
        let (_generation, path) = self.models.acquire(&TRANSLATION_PAIRS[index].model)?;
        let mut slot = WORKERS[index].lock().map_err(|_| Error::Worker("worker lock poisoned".into()))?;
        worker::request(&mut slot, &path, text)
    }
}

impl Translator for LocalTranslator {
    fn provider(&self) -> &Provider {
        &self.provider
    }

    fn languages(&self, _display: &str) -> Result<Vec<Language>> {
        let installed: Vec<_> = TRANSLATION_PAIRS.iter().filter(|p| self.models.installed(p.model.id)).collect();
        Ok([
            ("zh", "Chinese"),
            ("en", "English"),
            ("fr", "French"),
            ("de", "German"),
            ("it", "Italian"),
            ("ru", "Russian"),
            ("es", "Spanish"),
        ]
        .into_iter()
        .filter(|(code, _)| installed.iter().any(|p| p.from == *code || p.to == *code))
        .map(|(code, name)| Language { code: code.into(), name: name.into() })
        .collect())
    }

    fn translate(&self, passage: &Passage) -> Result<Translation> {
        let from = passage
            .from
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto") && *s != "und")
            .ok_or(Error::Invalid("Local translation cannot detect the language. Choose a From language."))?;
        let text = crate::normalize(&passage.text);
        validate(&text)?;
        let (first, second) = self.route(from, &passage.to).ok_or(Error::Invalid("No installed translation route for these languages"))?;
        let mut text = self.leg(first, &text)?;
        if let Some(next) = second {
            text = self.leg(next, &text)?;
        }
        Ok(Translation { text, detected: None })
    }
}

fn validate(text: &str) -> Result<()> {
    if text.trim().is_empty() {
        return Err(Error::Invalid("translation text is empty"));
    }
    if text.chars().count() > MAX_CHARS {
        return Err(Error::Invalid("Local translation accepts up to 5,000 characters per step"));
    }
    Ok(())
}

pub(crate) fn release(id: &str, path: &Path) {
    if let Some(index) = TRANSLATION_PAIRS.iter().position(|pair| pair.model.id == id)
        && let Ok(mut slot) = WORKERS[index].lock()
        && slot.as_ref().is_some_and(|worker| worker.path == path)
    {
        slot.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn catalog_coverage() {
        let dir = tempfile::tempdir().unwrap();
        let models = Models::new(dir.path());
        let translator = LocalTranslator::new(&models);
        assert_eq!(translator.provider().kind, ProviderKind::Local);
        for language in ["de", "ru", "zh", "it", "fr", "es"] {
            for (from, to) in [("en", language), (language, "en")] {
                let pair = TRANSLATION_PAIRS.iter().find(|p| p.from == from && p.to == to).unwrap();
                let model = &pair.model;
                assert_eq!(model.id, format!("opus-mt-{from}-{to}"));
                assert!(models.path(model.id).is_ok());
                assert!(translator.provider().revision.contains(model.revision));
                assert_eq!(
                    model.files.iter().map(|f| f.name).collect::<Vec<_>>(),
                    ["config.json", "vocab.json", "source.spm", "target.spm", "model.safetensors"]
                );
                for file in model.files {
                    assert!(file.url.ends_with(&format!("/{}/resolve/{}/{}", model.id, model.revision, file.name)));
                    assert_eq!(file.sha256.len(), 64);
                    assert!(file.sha256.bytes().all(|c| c.is_ascii_hexdigit()));
                }
            }
        }
    }

    #[test]
    fn installed_routes() {
        let dir = tempfile::tempdir().unwrap();
        let models = Models::new(dir.path());
        let translator = LocalTranslator::new(&models);
        let languages = || translator.languages("en").unwrap().into_iter().map(|l| l.code).collect::<Vec<_>>();
        assert!(languages().is_empty());
        // Only installation metadata is inspected. No weights are fetched or loaded.
        let install = |id| {
            let pair = TRANSLATION_PAIRS.iter().find(|p| p.model.id == id).unwrap();
            let root = dir.path().join(id);
            let generation = "0123456789abcdef";
            let path = root.join(generation);
            fs::create_dir_all(&path).unwrap();
            for file in pair.model.files {
                fs::File::create(path.join(file.name)).unwrap().set_len(file.bytes).unwrap();
            }
            fs::write(root.join("current"), generation).unwrap();
        };
        install("opus-mt-de-en");
        assert_eq!(languages(), ["en", "de"]);
        assert!(translator.can_translate("de", "en"));
        assert!(!translator.can_translate("en", "de"));
        assert!(!translator.can_translate("de", "ru"));
        install("opus-mt-en-ru");
        assert_eq!(languages(), ["en", "de", "ru"]);
        let (first, second) = translator.route("de", "ru").unwrap();
        assert_eq!(TRANSLATION_PAIRS[first].model.id, "opus-mt-de-en");
        assert_eq!(TRANSLATION_PAIRS[second.unwrap()].model.id, "opus-mt-en-ru");
        assert!(!translator.can_translate("ru", "de"));
        assert!(!translator.can_translate("de", "de"));
        models.remove("opus-mt-de-en").unwrap();
        assert!(!translator.can_translate("de", "ru"));
        assert_eq!(languages(), ["en", "ru"]);
    }

    #[test]
    fn input_limits() {
        let dir = tempfile::tempdir().unwrap();
        let translator = LocalTranslator::new(&Models::new(dir.path()));
        let passage = Passage {
            text: "Hello".into(),
            from: None,
            to: "de".into(),
        };
        assert!(matches!(translator.translate(&passage), Err(Error::Invalid(message)) if message.contains("From")));
        assert!(validate("   ").is_err());
        assert!(validate(&"中".repeat(MAX_CHARS)).is_ok());
        assert!(validate(&"中".repeat(MAX_CHARS + 1)).is_err());
    }
}

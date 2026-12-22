/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Blocking speech synthesis, recognition and translation. Share providers and their caches across worker threads.
#![deny(missing_docs)]

/* === Modules === */

mod audio;
mod cache;
mod error;
mod google;
#[cfg(feature = "translate-local")]
pub mod marian;
mod models;
#[cfg(feature = "whisper")]
pub mod whisper;
#[cfg(any(feature = "whisper", feature = "translate-local"))]
mod worker;

/* === Re-Exports === */

pub use cache::{Clip, ClipKey, Speaker, Translations, clip_key};
pub use error::{Error, Result};
pub use google::{GoogleRecognize, GoogleSpeech, GoogleTranslate};
#[cfg(feature = "translate-local")]
pub use marian::{LocalTranslator, TRANSLATION_PAIRS, TranslationPair};
pub use models::{LOCAL_MODELS, LocalModel, ModelFile, Models};
#[cfg(feature = "whisper")]
pub use whisper::WhisperRecognizer;

/* === Imports === */

// Standard Library Imports

// Third Party Imports
use unicode_normalization::UnicodeNormalization;

// Local Imports

/* === Constants === */

/// Language codes and display names for Google Speech-to-Text v1 with both
/// [latest models](https://docs.cloud.google.com/speech-to-text/docs/v1/speech-to-text-supported-languages).
pub const RECOGNITION_LANGUAGES: &[(&str, &str)] = &[
    ("ar-DZ", "Arabic (Algeria)"),
    ("ar-BH", "Arabic (Bahrain)"),
    ("ar-EG", "Arabic (Egypt)"),
    ("ar-IQ", "Arabic (Iraq)"),
    ("ar-IL", "Arabic (Israel)"),
    ("ar-JO", "Arabic (Jordan)"),
    ("ar-KW", "Arabic (Kuwait)"),
    ("ar-LB", "Arabic (Lebanon)"),
    ("ar-MR", "Arabic (Mauritania)"),
    ("ar-MA", "Arabic (Morocco)"),
    ("ar-OM", "Arabic (Oman)"),
    ("ar-QA", "Arabic (Qatar)"),
    ("ar-SA", "Arabic (Saudi Arabia)"),
    ("ar-PS", "Arabic (State of Palestine)"),
    ("ar-TN", "Arabic (Tunisia)"),
    ("ar-AE", "Arabic (United Arab Emirates)"),
    ("ar-YE", "Arabic (Yemen)"),
    ("bn-BD", "Bengali (Bangladesh)"),
    ("bg-BG", "Bulgarian (Bulgaria)"),
    ("cs-CZ", "Czech (Czech Republic)"),
    ("da-DK", "Danish (Denmark)"),
    ("nl-NL", "Dutch (Netherlands)"),
    ("en-AU", "English (Australia)"),
    ("en-IN", "English (India)"),
    ("en-GB", "English (United Kingdom)"),
    ("en-US", "English (United States)"),
    ("fi-FI", "Finnish (Finland)"),
    ("fr-CA", "French (Canada)"),
    ("fr-FR", "French (France)"),
    ("de-DE", "German (Germany)"),
    ("hi-IN", "Hindi (India)"),
    ("hu-HU", "Hungarian (Hungary)"),
    ("id-ID", "Indonesian (Indonesia)"),
    ("it-IT", "Italian (Italy)"),
    ("ja-JP", "Japanese (Japan)"),
    ("kn-IN", "Kannada (India)"),
    ("km-KH", "Khmer (Cambodia)"),
    ("rw-RW", "Kinyarwanda (Rwanda)"),
    ("ko-KR", "Korean (South Korea)"),
    ("mk-MK", "Macedonian (North Macedonia)"),
    ("ml-IN", "Malayalam (India)"),
    ("mr-IN", "Marathi (India)"),
    ("no-NO", "Norwegian Bokmål (Norway)"),
    ("pl-PL", "Polish (Poland)"),
    ("pt-BR", "Portuguese (Brazil)"),
    ("pt-PT", "Portuguese (Portugal)"),
    ("ro-RO", "Romanian (Romania)"),
    ("ru-RU", "Russian (Russia)"),
    ("st-ZA", "Southern Sotho (South Africa)"),
    ("es-ES", "Spanish (Spain)"),
    ("es-US", "Spanish (United States)"),
    ("ss-Latn-ZA", "Swati (Latin, South Africa)"),
    ("sv-SE", "Swedish (Sweden)"),
    ("ta-IN", "Tamil (India)"),
    ("te-IN", "Telugu (India)"),
    ("th-TH", "Thai (Thailand)"),
    ("ts-ZA", "Tsonga (South Africa)"),
    ("tn-Latn-ZA", "Tswana (Latin, South Africa)"),
    ("tr-TR", "Turkish (Turkey)"),
    ("uk-UA", "Ukrainian (Ukraine)"),
    ("ve-ZA", "Venda (South Africa)"),
    ("vi-VN", "Vietnamese (Vietnam)"),
    ("xh-ZA", "Xhosa (South Africa)"),
];

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Identifies the service or local engine behind an operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provider {
    /// Stable cache namespace shared by installations.
    pub id: String,

    /// Model or engine version for cache identity. Empty for unversioned services.
    pub revision: String,

    /// Display name.
    pub name: String,

    /// How the user accesses the provider.
    pub kind: ProviderKind,
}

/// Plain text to read aloud with a selected voice.
#[derive(Clone, Debug, PartialEq)]
pub struct Speech {
    /// Word or sentence to synthesize.
    pub text: String,

    /// BCP-47 language tag, such as `ru-RU`.
    pub language: String,

    /// Provider's voice identifier.
    pub voice: String,

    /// Speed relative to normal, from 0.25 through 2.0.
    pub rate: f32,
}

/// Mono audio and language hints for recognition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recording {
    /// Signed 16-bit samples without a file header.
    pub pcm: Vec<i16>,

    /// Samples per second.
    pub sample_rate: u32,

    /// Primary BCP-47 language tag.
    pub language: String,

    /// Additional candidate language tags, at most three for Google.
    pub alternatives: Vec<String>,
}

/// Recognized speech in recording order.
#[derive(Clone, Debug, PartialEq)]
pub struct Transcript {
    /// Best hypothesis for each segment, or empty if no speech was recognized.
    pub text: String,

    /// Provider score for the first segment, if supplied. Google's latest models do not calibrate this value.
    pub confidence: Option<f32>,

    /// Language reported for the first segment, if available.
    pub language: Option<String>,
}

/// A transcript with optional timing information.
#[derive(Clone, Debug, PartialEq)]
pub struct DetailedTranscript {
    /// The same result as [`Recognizer::recognize`].
    pub transcript: Transcript,

    /// Timed speech in recording order when supported by the provider.
    pub segments: Option<Vec<Segment>>,
}

/// One recognized span of speech, relative to the start of the recording.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Segment {
    /// Start in milliseconds.
    pub start_ms: u64,

    /// End in milliseconds.
    pub end_ms: u64,

    /// Recognized speech for this span.
    pub text: String,
}

/// An encoded audio file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Audio {
    /// Complete file contents including headers.
    pub bytes: Vec<u8>,

    /// Encoding of the file.
    pub format: AudioFormat,
}

/// One language supported by a voice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Voice {
    /// Value to pass in [`Speech::voice`].
    pub id: String,

    /// BCP-47 language tag for this entry.
    pub language: String,

    /// Display name.
    pub name: String,

    /// Provider's gender label, if supplied.
    pub gender: Option<String>,
}

/// A language supported by a translator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Language {
    /// Language code to use in a passage.
    pub code: String,

    /// Localized display name.
    pub name: String,
}

/// A selection and its translation direction.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Passage {
    /// Plain text to translate.
    pub text: String,

    /// Source language code, or `None` for automatic detection.
    pub from: Option<String>,

    /// Target language code.
    pub to: String,
}

/// A translated selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Translation {
    /// Translated plain text.
    pub text: String,

    /// Automatically detected source language, if reported.
    pub detected: Option<String>,
}

/* === Enums === */

/// Where an operation runs and who supplies credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderKind {
    /// Runs on this device.
    Local,

    /// Remote service using the user's API key.
    OwnKey,

    /// Hosted Kastalia service.
    Cloud,
}

/// Encodings available for speech files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioFormat {
    /// MPEG Layer III.
    Mp3,

    /// Opus in an Ogg container.
    OggOpus,

    /// RIFF waveform audio.
    Wav,
}

/* === Traits === */

/// A blocking speech provider.
pub trait Synthesizer: Send + Sync {
    /// Service identity for display and caching.
    fn provider(&self) -> &Provider;

    /// Encoding returned by [`Self::synthesize`], known before the cache lookup.
    fn format(&self) -> AudioFormat {
        AudioFormat::Mp3
    }

    /// List voices, optionally filtered by language.
    fn voices(&self, language: Option<&str>) -> Result<Vec<Voice>>;

    /// Read the supplied text into a complete audio file.
    fn synthesize(&self, speech: &Speech) -> Result<Audio>;
}

/// A blocking speech recognition provider.
pub trait Recognizer: Send + Sync {
    /// Service identity for display.
    fn provider(&self) -> &Provider;

    /// Transcribe a complete recording.
    fn recognize(&self, recording: &Recording) -> Result<Transcript>;

    /// Include segment timing when available without changing plain transcript literals.
    fn recognize_with_segments(&self, recording: &Recording) -> Result<DetailedTranscript> {
        Ok(DetailedTranscript {
            transcript: self.recognize(recording)?,
            segments: None,
        })
    }
}

/// A blocking translation provider.
pub trait Translator: Send + Sync {
    /// Service identity for display and caching.
    fn provider(&self) -> &Provider;

    /// List supported languages with names localized to `display`.
    fn languages(&self, display: &str) -> Result<Vec<Language>>;

    /// Translate one passage, detecting the source language when omitted.
    fn translate(&self, passage: &Passage) -> Result<Translation>;
}

/* === Implementations === */

impl Speech {
    fn normalized(&self) -> Self {
        Self {
            text: normalize(&self.text),
            language: self.language.clone(),
            voice: self.voice.clone(),
            rate: self.rate,
        }
    }

    fn validate(&self) -> Result<()> {
        if self.text.is_empty() {
            return Err(Error::Invalid("speech text is empty"));
        }
        if !(0.25..=2.0).contains(&self.rate) {
            return Err(Error::Invalid("speaking rate must be between 0.25 and 2"));
        }
        Ok(())
    }
}

impl AudioFormat {
    /// File extension without a leading dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::OggOpus => "ogg",
            Self::Wav => "wav",
        }
    }

    /// Media type for a file attachment.
    pub fn mime(self) -> &'static str {
        match self {
            Self::Mp3 => "audio/mpeg",
            Self::OggOpus => "audio/ogg",
            Self::Wav => "audio/wav",
        }
    }
}

impl Audio {
    /// File extension without a leading dot.
    pub fn extension(&self) -> &'static str {
        self.format.extension()
    }

    /// Media type for a file attachment.
    pub fn mime(&self) -> &'static str {
        self.format.mime()
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn normalize(text: &str) -> String {
    text.nfc().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/* === Tests === */

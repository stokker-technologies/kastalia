/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Google Cloud Text-to-Speech and Speech-to-Text v1, and Cloud Translation Basic v2.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::fmt;
use std::io::Read;
use std::time::Duration;

// Third Party Imports
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use reqwest::blocking::{Client, RequestBuilder};
use reqwest::header::HeaderValue;
use reqwest::{StatusCode, Url, redirect};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

// Local Imports
use crate::{
    Audio, AudioFormat, Error, Language, Passage, Provider, ProviderKind, Recognizer, Recording, Result, Speech, Synthesizer, Transcript,
    Translation, Translator, Voice, normalize,
};

/* === Constants === */

const TRANSLATE: &str = "/language/translate/v2";

const SYNTHESIS_LIMIT: u64 = 16 * 1024 * 1024;
const JSON_LIMIT: u64 = 1024 * 1024;
const ERROR_LIMIT: u64 = 64 * 1024;
const TRANSLATION_REQUEST_LIMIT: usize = 100_000;
// Synchronous inline requests: https://docs.cloud.google.com/speech-to-text/docs/v1/quotas
const RECOGNITION_REQUEST_LIMIT: usize = 10_000_000;
const RECOGNITION_SECONDS: usize = 60;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Google Cloud Text-to-Speech v1 using the caller's API key.
#[derive(Debug)]
pub struct GoogleSpeech(Google);

/// Google Cloud Speech-to-Text v1 using the caller's API key.
#[derive(Debug)]
pub struct GoogleRecognize(Google);

#[derive(Deserialize)]
struct Recognition {
    #[serde(default)]
    results: Vec<Segment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Segment {
    language_code: Option<String>,
    #[serde(default)]
    alternatives: Vec<Hypothesis>,
}

#[derive(Deserialize)]
struct Hypothesis {
    transcript: String,
    confidence: Option<f32>,
}

/// Google Cloud Translation Basic v2 using the caller's API key.
#[derive(Debug)]
pub struct GoogleTranslate(Google);

#[derive(Debug)]
struct Google {
    provider: Provider,
    key: ApiKey,
    base: String,
    client: Client,
}

struct ApiKey(HeaderValue);

#[derive(Deserialize)]
struct Synthesis {
    #[serde(rename = "audioContent")]
    audio: String,
}

#[derive(Deserialize)]
struct Voices {
    #[serde(default)]
    voices: Vec<GoogleVoice>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleVoice {
    name: String,
    language_codes: Vec<String>,
    ssml_gender: Option<String>,
}

#[derive(Deserialize)]
struct Data<T> {
    data: T,
}

#[derive(Deserialize)]
struct Languages {
    languages: Vec<GoogleLanguage>,
}

#[derive(Deserialize)]
struct GoogleLanguage {
    language: String,
    name: Option<String>,
}

#[derive(Deserialize)]
struct Translated {
    translations: Vec<GoogleTranslation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoogleTranslation {
    translated_text: String,
    detected_source_language: Option<String>,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

impl Google {
    fn new(api_key: &str, base: &str, id: &str, name: &str) -> Result<Self> {
        let mut header = HeaderValue::from_str(api_key).map_err(|_| Error::Invalid("invalid API key"))?;
        if api_key.is_empty() || header.to_str().is_err() || api_key.contains(char::is_whitespace) {
            return Err(Error::Invalid("invalid API key"));
        }
        header.set_sensitive(true);

        let url = Url::parse(base).map_err(|_| Error::Invalid("invalid provider URL"))?;
        if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
            return Err(Error::Invalid("provider URL must not include credentials, query or fragment"));
        }
        let loopback = matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
        if url.scheme() != "https" && !(loopback && url.scheme() == "http") {
            return Err(Error::Invalid("provider URL requires HTTPS"));
        }
        let mut builder = Client::builder().use_rustls_tls().timeout(Duration::from_secs(30)).redirect(redirect::Policy::none());
        if loopback {
            builder = builder.no_proxy();
        }
        Ok(Self {
            provider: Provider {
                id: id.into(),
                revision: String::new(),
                name: name.into(),
                kind: ProviderKind::OwnKey,
            },
            key: ApiKey(header),
            base: base.trim_end_matches('/').into(),
            client: builder.build().map_err(network)?,
        })
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.client.get(format!("{}{path}", self.base))
    }

    fn post(&self, path: &str) -> RequestBuilder {
        self.client.post(format!("{}{path}", self.base))
    }

    fn send<T: DeserializeOwned>(&self, request: RequestBuilder, success_limit: u64) -> Result<T> {
        let response = request.header("X-Goog-Api-Key", self.key.0.clone()).send().map_err(network)?;
        let status = response.status();
        let limit = if status.is_success() { success_limit } else { ERROR_LIMIT };
        // Probe one extra byte so chunked responses and missing lengths obey the same cap.
        let mut bytes = Vec::new();
        response.take(limit + 1).read_to_end(&mut bytes).map_err(|_| Error::Network("failed to read response"))?;
        if bytes.len() as u64 > limit {
            return Err(Error::Response("Google response exceeds size limit"));
        }
        if !status.is_success() {
            let json: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            return Err(http_error(status, &json["error"], self.key.0.to_str().unwrap()));
        }
        serde_json::from_slice(&bytes).map_err(|_| Error::Response("malformed Google response"))
    }
}

impl GoogleSpeech {
    /// Connect to Google's speech endpoint with a user-supplied key.
    pub fn new(api_key: impl AsRef<str>) -> Result<Self> {
        Self::with_base_url(api_key, "https://texttospeech.googleapis.com")
    }

    /// Use a trusted service origin, allowing plain HTTP on loopback for tests.
    pub fn with_base_url(api_key: impl AsRef<str>, base: &str) -> Result<Self> {
        Google::new(api_key.as_ref(), base, "google-speech", "Google Cloud Text-to-Speech").map(Self)
    }
}

impl Synthesizer for GoogleSpeech {
    fn provider(&self) -> &Provider {
        &self.0.provider
    }

    fn voices(&self, language: Option<&str>) -> Result<Vec<Voice>> {
        let mut request = self.0.get("/v1/voices");
        if let Some(code) = language {
            request = request.query(&[("languageCode", code)]);
        }
        let response: Voices = self.0.send(request, JSON_LIMIT)?;
        let mut voices = Vec::new();
        for voice in response.voices {
            for language in voice.language_codes {
                voices.push(Voice {
                    id: voice.name.clone(),
                    name: voice.name.clone(),
                    language,
                    gender: voice.ssml_gender.clone(),
                });
            }
        }
        Ok(voices)
    }

    fn synthesize(&self, speech: &Speech) -> Result<Audio> {
        let speech = speech.normalized();
        speech.validate()?;
        if speech.text.len() > 5000 {
            return Err(Error::Invalid("speech text exceeds 5000 UTF-8 bytes"));
        }
        let request = self.0.post("/v1/text:synthesize").json(&json!({
            "input": { "text": speech.text },
            "voice": { "languageCode": speech.language, "name": speech.voice },
            "audioConfig": { "audioEncoding": "MP3", "speakingRate": speech.rate },
        }));
        let response: Synthesis = self.0.send(request, SYNTHESIS_LIMIT)?;
        let bytes = STANDARD.decode(response.audio).map_err(|_| Error::InvalidAudio)?;
        if !AudioFormat::Mp3.accepts(&bytes) {
            return Err(Error::InvalidAudio);
        }
        Ok(Audio { bytes, format: AudioFormat::Mp3 })
    }
}

impl GoogleRecognize {
    /// Connect to Google's synchronous recognition endpoint.
    pub fn new(api_key: impl AsRef<str>) -> Result<Self> {
        Self::with_base_url(api_key, "https://speech.googleapis.com")
    }

    /// Use a trusted service origin, allowing plain HTTP on loopback for tests.
    pub fn with_base_url(api_key: impl AsRef<str>, base: &str) -> Result<Self> {
        Google::new(api_key.as_ref(), base, "google-recognize", "Google Cloud Speech-to-Text").map(Self)
    }
}

impl Recognizer for GoogleRecognize {
    fn provider(&self) -> &Provider {
        &self.0.provider
    }

    fn recognize(&self, recording: &Recording) -> Result<Transcript> {
        let rate = recording.sample_rate;
        if !(8000..=48000).contains(&rate) {
            return Err(Error::Invalid("sample rate must be between 8000 and 48000 Hz"));
        }
        if recording.pcm.is_empty() {
            return Err(Error::Invalid("recording is empty"));
        }
        if recording.pcm.len() > RECOGNITION_SECONDS * rate as usize {
            return Err(Error::RecordingTooLong);
        }
        if recording.alternatives.len() > 3 {
            return Err(Error::Invalid("at most three alternative languages are supported"));
        }
        if recording.language.trim().is_empty() || recording.alternatives.iter().any(|tag| tag.trim().is_empty()) {
            return Err(Error::Invalid("language code is empty"));
        }

        // The 15-second split is our policy. See https://docs.cloud.google.com/speech-to-text/docs/reference/rest/v1/RecognitionConfig
        let model = if recording.pcm.len() < 15 * rate as usize { "latest_short" } else { "latest_long" };
        let bytes: Vec<_> = recording.pcm.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        let body = json!({
            "config": {
                "encoding": "LINEAR16",
                "sampleRateHertz": rate,
                "languageCode": recording.language,
                "alternativeLanguageCodes": recording.alternatives,
                "enableAutomaticPunctuation": true,
                "model": model,
            },
            "audio": {"content": STANDARD.encode(bytes)},
        })
        .to_string();
        if body.len() > RECOGNITION_REQUEST_LIMIT {
            return Err(Error::Invalid("recognition request exceeds 10 MB including JSON and base64 audio"));
        }
        let request = self.0.post("/v1/speech:recognize").header("Content-Type", "application/json").body(body);
        let response: Recognition = self.0.send(request, JSON_LIMIT)?;
        let mut transcript = Transcript {
            text: String::new(),
            confidence: None,
            language: None,
        };
        for segment in response.results {
            let Some(best) = segment.alternatives.first() else { continue };
            let text = best.transcript.trim();
            if text.is_empty() {
                continue;
            }
            if transcript.text.is_empty() {
                transcript.language = segment.language_code;
                transcript.confidence = best.confidence.filter(|score| *score > 0.);
            } else {
                transcript.text.push(' ');
            }
            transcript.text.push_str(text);
        }
        Ok(transcript)
    }
}

impl GoogleTranslate {
    /// Connect to Google's translation endpoint with a user-supplied key.
    pub fn new(api_key: impl AsRef<str>) -> Result<Self> {
        Self::with_base_url(api_key, "https://translation.googleapis.com")
    }

    /// Use a trusted service origin, allowing plain HTTP on loopback for tests.
    pub fn with_base_url(api_key: impl AsRef<str>, base: &str) -> Result<Self> {
        Google::new(api_key.as_ref(), base, "google-translate", "Google Cloud Translation").map(Self)
    }
}

impl Translator for GoogleTranslate {
    fn provider(&self) -> &Provider {
        &self.0.provider
    }

    fn languages(&self, display: &str) -> Result<Vec<Language>> {
        let response: Data<Languages> =
            self.0.send(self.0.get(&format!("{TRANSLATE}/languages")).query(&[("target", display)]), JSON_LIMIT)?;
        Ok(response
            .data
            .languages
            .into_iter()
            .map(|entry| Language {
                name: entry.name.unwrap_or_else(|| entry.language.clone()),
                code: entry.language,
            })
            .collect())
    }

    fn translate(&self, passage: &Passage) -> Result<Translation> {
        let mut body = json!({ "q": normalize(&passage.text), "target": passage.to, "format": "text" });
        if let Some(source) = &passage.from {
            body["source"] = json!(source);
        }
        // Include JSON escaping, language codes and envelope in the on-wire byte count.
        let body = body.to_string();
        if body.len() > TRANSLATION_REQUEST_LIMIT {
            return Err(Error::Invalid("translation request exceeds 100 KB (100,000 UTF-8 bytes including JSON)"));
        }
        let request = self.0.post(TRANSLATE).header("Content-Type", "application/json").body(body);
        let response: Data<Translated> = self.0.send(request, JSON_LIMIT)?;
        let entry = response.data.translations.into_iter().next().ok_or(Error::Response("missing translation"))?;
        Ok(Translation {
            text: entry.translated_text,
            detected: entry.detected_source_language.filter(|_| passage.from.is_none()),
        })
    }
}

/* === Public Functions === */

/* === Private Functions === */

fn network(error: reqwest::Error) -> Error {
    Error::Network(if error.is_timeout() {
        "request timed out"
    } else if error.is_connect() {
        "connection failed"
    } else {
        "request failed"
    })
}

fn http_error(status: StatusCode, error: &Value, key: &str) -> Error {
    // Google may quote the rejected credential. Never retain the raw response in an error.
    let message =
        error["message"].as_str().unwrap_or_else(|| status.canonical_reason().unwrap_or("request failed")).replace(key, "[redacted]");
    let code = error["status"].as_str().unwrap_or_default();
    // Translation v2 can use the legacy errors array instead of google.rpc.ErrorInfo.
    let reasons = ["details", "errors"]
        .into_iter()
        .filter_map(|field| error[field].as_array())
        .flatten()
        .filter_map(|detail| detail["reason"].as_str());
    for reason in reasons {
        match reason {
            "API_KEY_INVALID" | "API_KEY_EXPIRED" | "keyInvalid" => return Error::InvalidKey(message),
            "SERVICE_DISABLED" | "accessNotConfigured" => return Error::ApiNotEnabled(message),
            "QUOTA_EXCEEDED"
            | "RATE_LIMIT_EXCEEDED"
            | "quotaExceeded"
            | "dailyLimitExceeded"
            | "rateLimitExceeded"
            | "userRateLimitExceeded" => return Error::Quota(message),
            _ => {}
        }
    }
    match code {
        "UNAUTHENTICATED" => Error::InvalidKey(message),
        "RESOURCE_EXHAUSTED" => Error::Quota(message),
        "INVALID_ARGUMENT" | "OUT_OF_RANGE" | "FAILED_PRECONDITION" => Error::InvalidRequest(message),
        "INTERNAL" | "UNAVAILABLE" | "DEADLINE_EXCEEDED" => Error::Server(message),
        _ if status == StatusCode::FORBIDDEN
            && (message.contains("Daily Limit Exceeded") || message.contains("User Rate Limit Exceeded")) =>
        {
            Error::Quota(message)
        }
        "PERMISSION_DENIED" => Error::PermissionDenied(message),
        _ => match status.as_u16() {
            400 => Error::InvalidRequest(message),
            401 => Error::InvalidKey(message),
            403 => Error::PermissionDenied(message),
            429 => Error::Quota(message),
            500..=599 => Error::Server(message),
            code => Error::Http(code, message),
        },
    }
}

/* === Tests === */

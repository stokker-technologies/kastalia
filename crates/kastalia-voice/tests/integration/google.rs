/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Inspect Google requests on a loopback listener with a single scripted response.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::Duration;

// Third Party Imports
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

// Local Imports
use super::mp3;
use kastalia_voice::{
    AudioFormat, Error, GoogleRecognize, GoogleSpeech, GoogleTranslate, Language, Passage, Recognizer, Recording, Speech, Synthesizer,
    Transcript, Translator,
};

/* === Constants === */

const KEY: &str = "fixture-key-856";

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

struct Request {
    line: String,
    body: Value,
}

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

/* === Private Functions === */

fn mock(status: u16, response: Value) -> (String, JoinHandle<Request>) {
    serve(move |mut stream| {
        let data = response.to_string();
        write!(
            stream,
            "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
            data.len()
        )
        .unwrap();
    })
}

fn oversized(status: u16, limit: usize) -> (String, JoinHandle<Request>) {
    serve(move |mut stream| {
        // Leave the last chunk unfinished. Reading to EOF would produce a transport failure.
        write!(stream, "HTTP/1.1 {status} Mock\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n", limit + 2).unwrap();
        let block = [b' '; 16384];
        for _ in 0..limit / block.len() {
            stream.write_all(&block).unwrap();
        }
        stream.write_all(b" ").unwrap();
    })
}

fn serve(reply: impl FnOnce(TcpStream) + Send + 'static) -> (String, JoinHandle<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut reader = BufReader::new(&stream);
        let mut lines = reader.by_ref().lines().map(|line| line.unwrap());
        let line = lines.next().unwrap();
        let mut length = 0;
        let mut keys = Vec::new();
        for header in lines.take_while(|line| !line.is_empty()) {
            let (name, value) = header.split_once(':').unwrap();
            match name.to_ascii_lowercase().as_str() {
                "x-goog-api-key" => keys.push(value.trim().to_owned()),
                "content-length" => length = value.trim().parse().unwrap(),
                "content-type" => assert_eq!(value.trim(), "application/json"),
                _ => {}
            }
        }
        let mut bytes = vec![0; length];
        reader.read_exact(&mut bytes).unwrap();
        assert_eq!(keys, [KEY]);
        assert!(!line.contains(KEY));
        assert!(!String::from_utf8_lossy(&bytes).contains(KEY));
        let body = if length == 0 { Value::Null } else { serde_json::from_slice(&bytes).unwrap() };
        reply(stream);
        Request { line, body }
    });
    (base, worker)
}

fn speech() -> Speech {
    Speech {
        text: "Привет".into(),
        language: "ru-RU".into(),
        voice: "ru-RU-A".into(),
        rate: 1.25,
    }
}

fn recording() -> Recording {
    Recording {
        pcm: vec![i16::MIN, -1, 0, 0x1234],
        sample_rate: 16000,
        language: "en-US".into(),
        alternatives: vec!["de-DE".into(), "fr-FR".into(), "it-IT".into()],
    }
}

fn passage() -> Passage {
    Passage {
        text: "bread & butter".into(),
        from: None,
        to: "fr".into(),
    }
}

/* === Tests === */

#[test]
fn recognize_segments() {
    let (base, request) = mock(
        200,
        json!({"results": [
            {"languageCode": "fr-FR", "alternatives": [{"transcript": " Bonjour.", "confidence": 0.8}, {"transcript": "Ignored"}]},
            {"alternatives": []},
            {"alternatives": [{"transcript": "  Ça va ? ", "confidence": 0.5}]}
        ]}),
    );
    let client = GoogleRecognize::with_base_url(KEY, &base).unwrap();
    assert!(!format!("{client:?}").contains(KEY));
    assert_eq!(client.provider().id, "google-recognize");
    assert_eq!(
        client.recognize(&recording()).unwrap(),
        Transcript {
            text: "Bonjour. Ça va ?".into(),
            language: Some("fr-FR".into()),
            confidence: Some(0.8),
        }
    );
    let request = request.join().unwrap();
    assert_eq!(request.line, "POST /v1/speech:recognize HTTP/1.1");
    assert_eq!(
        request.body,
        json!({
            "config": {
                "encoding": "LINEAR16", "sampleRateHertz": 16000, "languageCode": "en-US",
                "alternativeLanguageCodes": ["de-DE", "fr-FR", "it-IT"],
                "enableAutomaticPunctuation": true, "model": "latest_short"
            },
            "audio": {"content": STANDARD.encode([0, 128, 255, 255, 0, 0, 0x34, 0x12])}
        })
    );
}

#[test]
fn recognition_limits() {
    let (base, request) = mock(200, json!({}));
    let client = GoogleRecognize::with_base_url(KEY, &base).unwrap();
    let mut clip = Recording {
        pcm: vec![0; 60 * 8000 + 1],
        sample_rate: 8000,
        ..recording()
    };
    assert_eq!(client.recognize(&clip), Err(Error::RecordingTooLong));
    clip.pcm.pop();
    clip.alternatives.push("es-ES".into());
    assert!(matches!(client.recognize(&clip), Err(Error::Invalid(_))));
    clip.alternatives.clear();
    clip.language = "\"".repeat(5_000_000);
    assert!(matches!(client.recognize(&clip), Err(Error::Invalid(message)) if message.contains("10 MB")));
    clip.language = "en-US".into();
    assert_eq!(
        client.recognize(&clip).unwrap(),
        Transcript {
            text: String::new(),
            language: None,
            confidence: None
        }
    );
    assert_eq!(request.join().unwrap().body["config"]["model"], "latest_long");
}

#[test]
fn recognition_model() {
    for (samples, model) in [(15 * 16000 - 1, "latest_short"), (15 * 16000, "latest_long")] {
        let (base, request) = mock(403, json!({"error":{"message":KEY,"details":[{"reason":"SERVICE_DISABLED"}]}}));
        let client = GoogleRecognize::with_base_url(KEY, &base).unwrap();
        let clip = Recording { pcm: vec![0; samples], ..recording() };
        assert_eq!(client.recognize(&clip), Err(Error::ApiNotEnabled("[redacted]".into())));
        assert_eq!(request.join().unwrap().body["config"]["model"], model);
    }
}

#[test]
fn synthesize_mp3() {
    let (base, request) = mock(200, json!({"audioContent": STANDARD.encode(mp3())}));
    let client = GoogleSpeech::with_base_url(KEY, &base).unwrap();
    assert!(!format!("{client:?}").contains(KEY));
    let audio = client.synthesize(&speech()).unwrap();
    assert_eq!(audio.bytes, mp3());
    assert_eq!(audio.format, AudioFormat::Mp3);
    assert_eq!(audio.extension(), "mp3");
    assert_eq!(audio.mime(), "audio/mpeg");
    let request = request.join().unwrap();
    assert_eq!(request.line, "POST /v1/text:synthesize HTTP/1.1");
    assert_eq!(
        request.body,
        json!({
            "input": {"text": "Привет"},
            "voice": {"name": "ru-RU-A", "languageCode": "ru-RU"},
            "audioConfig": {"audioEncoding": "MP3", "speakingRate": 1.25}
        })
    );
}

#[test]
fn speech_limits() {
    let (base, request) = mock(200, json!({"audioContent": STANDARD.encode(mp3())}));
    let client = GoogleSpeech::with_base_url(KEY, &base).unwrap();
    for text in [String::new(), "\t \n".into(), "я".repeat(2501)] {
        assert!(matches!(client.synthesize(&Speech { text, ..speech() }), Err(Error::Invalid(_))));
    }
    for rate in [0.24, 2.01, f32::NAN] {
        assert!(matches!(client.synthesize(&Speech { rate, ..speech() }), Err(Error::Invalid(_))));
    }
    let audio = client
        .synthesize(&Speech {
            text: format!("  {}\n", "я".repeat(2500)),
            ..speech()
        })
        .unwrap();
    assert_eq!(audio.bytes, mp3());
    request.join().unwrap();
}

#[test]
fn malformed_audio() {
    for content in ["???", "bm90IGF1ZGlv", "", "SUQzY2xpcA==", "//uQZA=="] {
        let (base, request) = mock(200, json!({"audioContent": content}));
        let client = GoogleSpeech::with_base_url(KEY, &base).unwrap();
        assert_eq!(client.synthesize(&speech()), Err(Error::InvalidAudio));
        request.join().unwrap();
    }
}

#[test]
fn voice_languages() {
    let (base, request) = mock(200, json!({"voices":[{"languageCodes":["en-US","en-GB"],"name":"A","ssmlGender":"FEMALE"}]}));
    let voices = GoogleSpeech::with_base_url(KEY, &base).unwrap().voices(Some("en")).unwrap();
    assert_eq!(voices.len(), 2);
    assert_eq!(voices[0].language, "en-US");
    assert_eq!(voices[1].language, "en-GB");
    assert_eq!(voices[1].gender.as_deref(), Some("FEMALE"));
    assert_eq!(voices[1].id, "A");
    let request = request.join().unwrap();
    assert_eq!(request.line, "GET /v1/voices?languageCode=en HTTP/1.1");
    assert!(request.body.is_null());
}

#[test]
fn localized_languages() {
    let (base, request) = mock(200, json!({"data":{"languages":[{"language":"fr","name":"Französisch"}]}}));
    let client = GoogleTranslate::with_base_url(KEY, &base).unwrap();
    assert!(!format!("{client:?}").contains(KEY));
    assert_eq!(
        client.languages("de").unwrap(),
        [Language {
            code: "fr".into(),
            name: "Französisch".into()
        }]
    );
    let request = request.join().unwrap();
    assert_eq!(request.line, "GET /language/translate/v2/languages?target=de HTTP/1.1");
    assert!(request.body.is_null());
}

#[test]
fn translation_direction() {
    for (source, raw) in [(None, "pain &amp; beurre &#39; &amp;lt; &lt;"), (Some("en"), "pain & beurre <3")] {
        let (base, request) = mock(200, json!({"data":{"translations":[{"translatedText":raw,"detectedSourceLanguage":"en"}]}}));
        let client = GoogleTranslate::with_base_url(KEY, &base).unwrap();
        let translated = client
            .translate(&Passage {
                text: "  bread\n\t&  butter ".into(),
                from: source.map(str::to_owned),
                ..passage()
            })
            .unwrap();
        assert_eq!(translated.text, raw);
        assert_eq!(translated.detected.as_deref(), if source.is_none() { Some("en") } else { None });
        let request = request.join().unwrap();
        assert_eq!(request.line, "POST /language/translate/v2 HTTP/1.1");
        let mut body = json!({"q":"bread & butter","target":"fr","format":"text"});
        if source.is_some() {
            body["source"] = json!("en");
        }
        assert_eq!(request.body, body);
    }
}

#[test]
fn redacted_failures() {
    for (status, reason, expected) in [
        (400, "invalid", Error::InvalidRequest("invalid [redacted]".into())),
        (403, "disabled", Error::PermissionDenied("disabled [redacted]".into())),
        (403, "User Rate Limit Exceeded", Error::Quota("User Rate Limit Exceeded [redacted]".into())),
        (429, "limit", Error::Quota("limit [redacted]".into())),
        (503, "unavailable", Error::Server("unavailable [redacted]".into())),
        (404, "missing", Error::Http(404, "missing [redacted]".into())),
    ] {
        let (base, request) = mock(status, json!({"error":{"message":format!("{reason} {KEY}")}}));
        let failure = GoogleTranslate::with_base_url(KEY, &base).unwrap().translate(&passage()).unwrap_err();
        assert_eq!(failure, expected);
        assert!(!format!("{failure:?} {failure}").contains(KEY));
        request.join().unwrap();
    }
    let failure = GoogleSpeech::new(format!("{KEY}\n")).unwrap_err();
    assert!(!format!("{failure:?} {failure}").contains(KEY));
    let failure = GoogleTranslate::with_base_url(KEY, &format!("https://example.org?key={KEY}")).unwrap_err();
    assert!(!format!("{failure:?} {failure}").contains(KEY));
}

#[test]
fn disconnected_server() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = GoogleSpeech::with_base_url(KEY, &format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let server = thread::spawn(move || drop(listener.accept().unwrap()));
    let error = client.voices(None).unwrap_err();
    server.join().unwrap();
    assert!(matches!(error, Error::Network(_)));
    assert!(!format!("{error:?} {error}").contains(KEY));
}

#[test]
fn bounded_responses() {
    let oversized_error = Error::Response("Google response exceeds size limit");
    let (base, request) = oversized(200, 1024 * 1024);
    assert_eq!(GoogleRecognize::with_base_url(KEY, &base).unwrap().recognize(&recording()).unwrap_err(), oversized_error);
    request.join().unwrap();

    let (base, request) = oversized(200, 16 * 1024 * 1024);
    assert_eq!(GoogleSpeech::with_base_url(KEY, &base).unwrap().synthesize(&speech()).unwrap_err(), oversized_error);
    request.join().unwrap();

    let (base, request) = oversized(200, 1024 * 1024);
    assert_eq!(GoogleSpeech::with_base_url(KEY, &base).unwrap().voices(None).unwrap_err(), oversized_error);
    request.join().unwrap();

    let (base, request) = oversized(200, 1024 * 1024);
    assert_eq!(GoogleTranslate::with_base_url(KEY, &base).unwrap().languages("en").unwrap_err(), oversized_error);
    request.join().unwrap();

    for (status, limit) in [(200, 1024 * 1024), (400, 64 * 1024), (503, 64 * 1024)] {
        let (base, request) = oversized(status, limit);
        assert_eq!(GoogleTranslate::with_base_url(KEY, &base).unwrap().translate(&passage()).unwrap_err(), oversized_error);
        request.join().unwrap();
    }
}

#[test]
fn translation_limit() {
    let (base, request) = mock(200, json!({"data":{"translations":[{"translatedText":"ok"}]}}));
    let client = GoogleTranslate::with_base_url(KEY, &base).unwrap();
    let overhead = json!({"q":"","target":"fr","format":"text"}).to_string().len();
    let exact = "a".repeat(100_000 - overhead);
    for text in [format!("{exact}a"), "\"".repeat(50_000), "я".repeat(50_000)] {
        assert!(matches!(client.translate(&Passage { text, ..passage() }), Err(Error::Invalid(message)) if message.contains("100 KB")));
    }
    client
        .translate(&Passage {
            text: format!("\n{exact}  "),
            ..passage()
        })
        .unwrap();
    assert_eq!(request.join().unwrap().body["q"], exact);
}

#[test]
fn structured_errors() {
    for (status, mut error, expected) in [
        (400, json!({"status":"INVALID_ARGUMENT","details":[{},{"reason":"API_KEY_INVALID"}]}), Error::InvalidKey as fn(String) -> Error),
        (401, json!({"status":"UNAUTHENTICATED"}), Error::InvalidKey),
        (403, json!({"status":"PERMISSION_DENIED","details":[{"reason":"SERVICE_DISABLED"}]}), Error::ApiNotEnabled),
        (403, json!({"errors":[{"reason":"accessNotConfigured"}]}), Error::ApiNotEnabled),
        (403, json!({"status":"PERMISSION_DENIED"}), Error::PermissionDenied),
        (400, json!({"status":"INVALID_ARGUMENT"}), Error::InvalidRequest),
        (403, json!({"status":"RESOURCE_EXHAUSTED"}), Error::Quota),
        (403, json!({"errors":[{"reason":"rateLimitExceeded"}]}), Error::Quota),
        (500, json!({"status":"INTERNAL"}), Error::Server),
    ] {
        error["message"] = json!(format!("Google says {KEY}"));
        let (base, request) = mock(status, json!({"error":error}));
        let client = GoogleSpeech::with_base_url(KEY, &base).unwrap();
        assert_eq!(client.voices(None).unwrap_err(), expected("Google says [redacted]".into()));
        request.join().unwrap();
    }
}

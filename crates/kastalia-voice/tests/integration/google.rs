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
use std::net::TcpListener;
use std::thread::{self, JoinHandle};
use std::time::Duration;

// Third Party Imports
use serde_json::{Value, json};

// Local Imports
use kastalia_voice::{AudioFormat, Error, GoogleSpeech, GoogleTranslate, Language, Passage, Speech, Synthesizer, Translator};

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
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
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
        let data = response.to_string();
        write!(
            stream,
            "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
            data.len()
        )
        .unwrap();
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

fn passage() -> Passage {
    Passage {
        text: "bread & butter".into(),
        from: None,
        to: "fr".into(),
    }
}

/* === Tests === */

#[test]
fn synthesize_mp3() {
    let (base, request) = mock(200, json!({"audioContent": "SUQzY2xpcA=="}));
    let client = GoogleSpeech::with_base_url(KEY, &base).unwrap();
    assert!(!format!("{client:?}").contains(KEY));
    let audio = client.synthesize(&speech()).unwrap();
    assert_eq!(audio.bytes, b"ID3clip");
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
    let (base, request) = mock(200, json!({"audioContent": "//uQZA=="}));
    let client = GoogleSpeech::with_base_url(KEY, &base).unwrap();
    for text in [String::new(), "\t \n".into(), "я".repeat(2501)] {
        assert!(matches!(client.synthesize(&Speech { text, ..speech() }), Err(Error::Invalid(_))));
    }
    for rate in [0.24, 2.01, f32::NAN] {
        assert!(matches!(client.synthesize(&Speech { rate, ..speech() }), Err(Error::Invalid(_))));
    }
    let audio = client.synthesize(&Speech { text: "я".repeat(2500), ..speech() }).unwrap();
    assert_eq!(audio.bytes, [0xff, 0xfb, 0x90, 0x64]);
    request.join().unwrap();
}

#[test]
fn malformed_audio() {
    for content in ["???", "bm90IGF1ZGlv", ""] {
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
    for (source, raw, expected) in
        [(None, "pain &amp; beurre &#39; &amp;lt;", "pain & beurre ' &lt;"), (Some("en"), "pain & beurre <3", "pain & beurre <3")]
    {
        let (base, request) = mock(200, json!({"data":{"translations":[{"translatedText":raw,"detectedSourceLanguage":"en"}]}}));
        let client = GoogleTranslate::with_base_url(KEY, &base).unwrap();
        let translated = client
            .translate(&Passage {
                from: source.map(str::to_owned),
                ..passage()
            })
            .unwrap();
        assert_eq!(translated.text, expected);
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
        (400, "invalid", Error::Access("invalid [redacted]".into())),
        (403, "disabled", Error::Access("disabled [redacted]".into())),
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

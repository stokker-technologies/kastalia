/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! POST a bounded JSON document to a single approved origin.

/* === Imports === */

use std::net::Ipv4Addr;
use std::time::Duration;

use kastalia_protocol::plugin::v1::{HttpPostJsonRequest, HttpPostJsonResponse};
use serde::Deserializer;
use serde::de::{IgnoredAny, MapAccess, Visitor};

use crate::package::MIB;
use crate::runtime::{Error, Result};
use crate::{Method, Network, Scheme};

/* === Constants === */

const REQUEST: usize = 12 * MIB;
const RESPONSE: usize = 4 * MIB;
const TIMEOUT: Duration = Duration::from_secs(10);

/* === Structs === */

struct Fields<'a>(Option<(&'a str, &'a [String])>);

/* === Implementations === */

// Validate the original bytes. A map materialized by serde_json would hide
// duplicate actions and could disagree with the receiving JSON parser.
impl<'de> Visitor<'de> for Fields<'_> {
    type Value = bool;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<bool, A::Error> {
        let mut action = false;
        let mut matched = false;
        while let Some(key) = map.next_key::<String>()? {
            let restricted = self.0.filter(|(field, _)| key == *field);
            if key == "action" || restricted.is_some() {
                let value = map.next_value::<String>()?;
                if key == "action" {
                    if action || value == "multi" {
                        return Ok(false);
                    }
                    action = true;
                }
                if let Some((_, values)) = restricted {
                    if matched || !values.contains(&value) {
                        return Ok(false);
                    }
                    matched = true;
                }
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(self.0.is_none() || matched)
    }
}

/* === Public Functions === */

pub(crate) async fn post(
    grants: &[Network], request: HttpPostJsonRequest, check: impl FnOnce() -> Result<()>,
) -> Result<HttpPostJsonResponse> {
    let grant = grants
        .iter()
        .find(|g| g.host == request.host && u32::from(g.port) == request.port && g.methods == [Method::Post] && scheme(g) == request.scheme)
        .ok_or(Error::Denied("POST endpoint not granted"))?;
    if request.json.len() > REQUEST {
        return Err(Error::Denied("HTTP request exceeds 12 MiB"));
    }
    validate(&request.json, grant)?;
    tokio::time::timeout(TIMEOUT, send(grant, request.json, check)).await.map_err(|_| Error::Timeout)?
}

/* === Private Functions === */

fn validate(json: &[u8], grant: &Network) -> Result<()> {
    let text = std::str::from_utf8(json).map_err(|_| Error::Denied("invalid JSON"))?;
    let mut parser = serde_json::Deserializer::from_str(text);
    let allowed = if grant.restriction().is_some() || text.trim_start().starts_with('{') {
        parser.deserialize_map(Fields(grant.restriction())).unwrap_or(false)
    } else {
        parser.deserialize_ignored_any(IgnoredAny).is_ok()
    };
    if !allowed || parser.end().is_err() {
        return Err(Error::Denied("invalid JSON or action not granted"));
    }
    Ok(())
}

fn scheme(grant: &Network) -> &'static str {
    match grant.scheme {
        Scheme::Http => "http",
        Scheme::Https => "https",
    }
}

fn failure(error: reqwest::Error) -> Error {
    if error.is_timeout() { Error::Timeout } else { Error::Unavailable("HTTP endpoint".into()) }
}

async fn send(grant: &Network, json: Vec<u8>, check: impl FnOnce() -> Result<()>) -> Result<HttpPostJsonResponse> {
    let mut client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(Duration::from_secs(1))
        .timeout(TIMEOUT);
    let url = reqwest::Url::parse(&format!("{}://{}:{}/", scheme(grant), grant.host, grant.port)).map_err(Error::host)?;
    if url.host_str() != Some(&grant.host) || url.port_or_known_default() != Some(grant.port) {
        return Err(Error::Denied("noncanonical HTTP endpoint"));
    }
    if grant.host.parse::<Ipv4Addr>().is_err() {
        // Pin DNS once. A hostname cannot substitute for a literal loopback grant.
        let address = tokio::net::lookup_host((grant.host.as_str(), grant.port))
            .await?
            .find(|addr| match addr.ip() {
                std::net::IpAddr::V4(ip) => !ip.is_loopback() && !ip.is_unspecified(),
                std::net::IpAddr::V6(ip) => !ip.is_loopback() && !ip.is_unspecified() && ip.to_ipv4().is_none(),
            })
            .ok_or(Error::Denied("no non-loopback address"))?;
        client = client.resolve(&grant.host, address);
    }
    let request = client.build().map_err(failure)?.post(url).header("content-type", "application/json").body(json);
    // Validation and DNS may have outlived the workspace that granted the request.
    check()?;
    let mut response = request.send().await.map_err(failure)?;
    if response.status().is_redirection() || response.headers().contains_key("content-encoding") {
        return Err(Error::Denied("HTTP redirect or encoded body"));
    }
    let mut json = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failure)? {
        if chunk.len() > RESPONSE - json.len() {
            return Err(Error::Denied("HTTP response exceeds 4 MiB"));
        }
        json.extend_from_slice(&chunk);
    }
    std::str::from_utf8(&json)
        .ok()
        .and_then(|s| serde_json::from_str::<IgnoredAny>(s).ok())
        .ok_or(Error::Denied("invalid JSON response"))?;
    Ok(HttpPostJsonResponse {
        status: u32::from(response.status().as_u16()),
        json,
    })
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[tokio::test]
    async fn loopback_policy() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let grants = [Network {
            scheme: Scheme::Http,
            host: "127.0.0.1".into(),
            port,
            loopback: true,
            methods: vec![Method::Post],
            actions: None,
            json: Some(crate::JsonAllowlist {
                field: "action".into(),
                values: vec!["version".into(), "multi".into()],
            }),
        }];
        let valid = HttpPostJsonRequest {
            scheme: "http".into(),
            host: "127.0.0.1".into(),
            port: port.into(),
            json: br#"{"action":"version"}"#.to_vec(),
        };
        assert!(matches!(post(&grants, valid.clone(), || Err(Error::Cancelled)).await, Err(Error::Cancelled)));
        let post = |request| post(&grants, request, || Ok(()));
        for json in [
            r#"{"action":"multi"}"#,
            r#"{"action":"sync"}"#,
            r#"{"action":1}"#,
            r#"{"params":{"action":"version"}}"#,
            r#"{"action":"multi","act\u0069on":"version"}"#,
            r#"{"action":"version"}{}"#,
            "[]",
            "{",
        ] {
            let request = HttpPostJsonRequest {
                json: json.as_bytes().to_vec(),
                ..valid.clone()
            };
            assert!(matches!(post(request).await, Err(Error::Denied(_))), "{json}");
        }
        for request in [
            HttpPostJsonRequest { port: valid.port + 1, ..valid.clone() },
            HttpPostJsonRequest {
                host: "localhost".into(),
                ..valid.clone()
            },
            HttpPostJsonRequest { scheme: "https".into(), ..valid.clone() },
            HttpPostJsonRequest {
                json: vec![0; REQUEST + 1],
                ..valid.clone()
            },
        ] {
            assert!(matches!(post(request).await, Err(Error::Denied(_))));
        }
        let server = std::thread::spawn(move || {
            for reply in [
                "200 OK\r\nContent-Length: 2\r\n\r\n{}".to_string(),
                format!("307 Temporary Redirect\r\nLocation: http://127.0.0.1:{port}/elsewhere\r\nContent-Length: 2\r\n\r\n{{}}"),
                "200 OK\r\nContent-Length: 3\r\n\r\nbad".to_string(),
                "200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 2\r\n\r\n{}".to_string(),
                format!("200 OK\r\nTransfer-Encoding: chunked\r\n\r\n400000\r\n{}\r\n1\r\n0\r\n0\r\n\r\n", " ".repeat(RESPONSE)),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line, "POST / HTTP/1.1\r\n");
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    assert!(matches!(
                        line.to_ascii_lowercase().split_once(':').unwrap().0,
                        "content-type" | "content-length" | "host" | "accept"
                    ));
                }
                let mut body = [0; 20];
                reader.read_exact(&mut body).unwrap();
                assert_eq!(&body, br#"{"action":"version"}"#);
                write!(socket, "HTTP/1.1 {reply}").unwrap();
            }
        });
        let response = post(valid.clone()).await.unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.json, b"{}");
        for _ in 0..3 {
            assert!(matches!(post(valid.clone()).await, Err(Error::Denied(_))));
        }
        assert!(matches!(post(valid).await, Err(Error::Denied("HTTP response exceeds 4 MiB"))));
        server.join().unwrap();
    }
}

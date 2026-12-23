/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Logging in with a server's login service, from a device's side. [`begin`] gives an address to open
//! in the browser and listens on this device for the code the browser brings back; where the
//! browser runs elsewhere, the address it ends up at is pasted instead. A login says who someone is,
//! never what is in their graphs: those open with the Recovery Phrase or another device.

/* === Imports === */

// Standard Library Imports
use std::time::Duration;

// Third Party Imports
use kastalia_protocol::server::v2 as pb;
use kastalia_transport::web::ServerAddress;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

// Local Imports
use super::sealed::{account_client, status};
use crate::error::{Error, Result};

/* === Constants === */

/// The longest request the browser may bring the code back with, and how long it may take.
const MAX_REQUEST: usize = 16 * 1024;
const REQUEST_WAIT: Duration = Duration::from_secs(5);

/* === Structs === */

/// A login under way in the browser.
pub struct BrowserLogin {
    server: ServerAddress,
    login: String,
    url: String,
    listener: TcpListener,
    expires_in: Duration,
}

/// A finished login, which makes an account or helps a device to sign in within the hour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoggedIn {
    /// The secret the server knows the login by.
    pub login: String,

    /// Whether the login has an account on the server.
    pub known: bool,
}

/* === Enums === */

/// What a browser brought to this device.
#[derive(Debug, PartialEq, Eq)]
enum Brought {
    Code(String),

    /// The login service said no, or the person did.
    Refused,

    /// Something else, such as a request for an icon.
    Nothing,
}

/* === Implementations === */

impl BrowserLogin {
    /// The address to open in the browser.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Waits until the browser brings the code to this device.
    pub async fn wait(&self) -> Result<LoggedIn> {
        let late = || Error::Sync("Nobody logged in for a while. Start again.".into());
        tokio::time::timeout(self.expires_in, self.listen()).await.map_err(|_| late())?
    }

    /// Finishes the login with `address`, which a browser on another device ended up at.
    pub async fn paste(&self, address: &str) -> Result<LoggedIn> {
        match brought(address.trim()) {
            Brought::Code(code) => self.finish(code).await,
            Brought::Refused => Err(refused()),
            Brought::Nothing => Err(Error::Invalid(
                "Paste the whole address the browser shows after you logged in. It starts with http://127.0.0.1.".into(),
            )),
        }
    }

    async fn listen(&self) -> Result<LoggedIn> {
        loop {
            let (mut stream, _) = self.listener.accept().await?;
            let Ok(Some(target)) = tokio::time::timeout(REQUEST_WAIT, target(&mut stream)).await else { continue };
            match brought(&target) {
                Brought::Code(code) => match self.finish(code).await {
                    Ok(finished) => {
                        answer(&mut stream, "200 OK", "You Are Logged In", "Close this page and go back to Kastalia.").await;
                        return Ok(finished);
                    }
                    // Any Page Can Send the Browser Here With a Made-Up Code.
                    Err(Error::Denied(_)) => answer(&mut stream, "403 Forbidden", "Not This Login", "Go back to Kastalia.").await,
                    Err(error) => {
                        answer(&mut stream, "502 Bad Gateway", "The Login Did Not Finish", "Go back to Kastalia and try again.").await;
                        return Err(error);
                    }
                },
                Brought::Refused => {
                    answer(&mut stream, "200 OK", "You Are Not Logged In", "Close this page and go back to Kastalia.").await;
                    return Err(refused());
                }
                Brought::Nothing => answer(&mut stream, "404 Not Found", "Nothing Here", "Go back to Kastalia.").await,
            }
        }
    }

    async fn finish(&self, code: String) -> Result<LoggedIn> {
        let request = pb::FinishLoginRequest { login: self.login.clone(), code };
        let answer = account_client(&self.server)?.finish_login(request).await.map_err(status)?.into_inner();
        Ok(LoggedIn {
            login: self.login.clone(),
            known: answer.known,
        })
    }
}

/* === Public Functions === */

/// Starts a login at `server`. With a device's token it becomes that device's account's.
pub async fn begin(server: &ServerAddress) -> Result<BrowserLogin> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let begun = account_client(server)?.begin_login(pb::BeginLoginRequest { port: port.into() }).await.map_err(status)?.into_inner();
    if !is_web(&begun.url) {
        return Err(Error::Sync("The server's login service has no safe address.".into()));
    }
    Ok(BrowserLogin {
        server: server.clone(),
        login: begun.login,
        url: begun.url,
        listener,
        expires_in: Duration::from_secs(begun.expires_in.into()),
    })
}

/// Whether `url` is a page on the web, so opening it starts a browser and nothing else. A server
/// names these addresses, so they are checked. Unencrypted ones only count on this device.
pub fn is_web(url: &str) -> bool {
    let local = ["127.0.0.1", "localhost", "[::1]"].iter().any(|host| {
        let rest = url.strip_prefix("http://").and_then(|rest| rest.strip_prefix(host));
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '/', '?']))
    });
    (url.starts_with("https://") || local) && !url.contains(|letter: char| letter.is_whitespace() || letter.is_control())
}

/* === Private Functions === */

fn refused() -> Error {
    Error::Denied("The login service did not log you in. Try again.".into())
}

/// What the path and query, or whole address, `target` brings.
fn brought(target: &str) -> Brought {
    let Some((_, query)) = target.split_once('?') else { return Brought::Nothing };
    let query = query.split('#').next().unwrap_or_default();
    let value = |name: &str| query.split('&').filter_map(|pair| pair.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| value);
    match (value("code"), value("error")) {
        (Some(code), _) if !code.is_empty() => Brought::Code(code.to_owned()),
        (_, Some(_)) => Brought::Refused,
        _ => Brought::Nothing,
    }
}

/// The path and query a browser asks for; `None` when it is no request.
async fn target(stream: &mut TcpStream) -> Option<String> {
    let mut request = Vec::new();
    let mut chunk = [0; 1024];
    while !request.windows(4).any(|end| end == b"\r\n\r\n") {
        let read = stream.read(&mut chunk).await.ok().filter(|read| *read > 0)?;
        request.extend_from_slice(&chunk[..read]);
        if request.len() > MAX_REQUEST {
            return None;
        }
    }
    let text = String::from_utf8(request).ok()?;
    let mut line = text.lines().next()?.split(' ');
    (line.next() == Some("GET")).then(|| line.next().map(str::to_owned)).flatten()
}

/// Shows a small page. The browser may be gone already, which changes nothing.
async fn answer(stream: &mut TcpStream, code: &str, title: &str, text: &str) {
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>Kastalia</title>\
         <body style='font:16px system-ui;margin:20vh auto;max-width:26em;text-align:center'><h1>{title}</h1><p>{text}</p>"
    );
    let head = format!(
        "HTTP/1.1 {code}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Referrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        page.len()
    );
    drop(stream.write_all(format!("{head}{page}").as_bytes()).await);
    drop(stream.shutdown().await);
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_read_from_a_request_and_from_a_pasted_address() {
        let code = || Brought::Code("kst_1".into());
        assert_eq!(brought("/?code=kst_1"), code());
        assert_eq!(brought("http://127.0.0.1:50123/?code=kst_1#top"), code());
        assert_eq!(brought("/?error=no"), Brought::Refused);
        assert_eq!([brought("/favicon.ico"), brought("/?code="), brought("")], [const { Brought::Nothing }; 3]);
    }

    #[test]
    fn only_web_pages_are_opened() {
        let safe = ["https://login.example/a?b=c", "http://127.0.0.1:9000/authorize", "http://localhost"];
        assert!(safe.iter().all(|url| is_web(url)));
        let unsafe_ones = ["http://login.example", "http://127.0.0.1.example", "file:///c:/x.exe", "https://a b", "ms-settings:"];
        assert!(!unsafe_ones.iter().any(|url| is_web(url)));
    }
}

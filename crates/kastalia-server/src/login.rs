/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Logging people in through an OpenID Connect provider. The server is the provider's client, so the
//! app holds nothing of it: the app asks for an address, opens it in the browser, and the browser
//! ends up back at the app on the person's own device with a one-time code. That last step is what
//! keeps a link sent to someone else from logging the sender in: their browser would hand the code
//! to their own device.
//!
//! A login says who someone is and which plan they have. It never holds a key, so it opens no graph.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// Third Party Imports
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Url;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

// Local Imports
use crate::secret;
use crate::server::now;
use kastalia_storage::control::{Login, Who};

/* === Constants === */

/// Where the provider sends the browser back to, under the server's address.
pub(crate) const CALLBACK: &str = "/login/callback";

/// How long a login in the browser may take, and how long its result can be used: keeping a new
/// Recovery Phrase takes a person a while.
pub(crate) const LOGIN_LIFE: Duration = Duration::from_secs(10 * 60);
const RESULT_LIFE: Duration = Duration::from_secs(60 * 60);

/// How many logins may be under way at once, so nobody fills the server's memory with them.
const MOST_WAITING: usize = 10_000;

/// How long the provider's addresses are remembered, and how long it may take to answer.
const DISCOVERY_LIFE: Duration = Duration::from_secs(60 * 60);
const ANSWER_WAIT: Duration = Duration::from_secs(20);

/// The longest answer the server reads from a provider.
const MAX_ANSWER: usize = 256 * 1024;

/* === Type Aliases === */

type Result<T> = std::result::Result<T, Error>;

/* === Structs === */

/// The login service and how the server is known there.
#[derive(Clone, PartialEq, Eq)]
pub struct Provider {
    /// What people see, such as `Stokker Technologies`.
    pub name: String,
    pub issuer: String,
    pub client_id: String,
    pub secret: String,

    /// Where people choose or change their plan, opened in the browser.
    pub plans_url: Option<String>,

    /// What the server asks the provider for.
    pub scopes: Vec<String>,
}

/// The logins under way and the provider they go to.
pub(crate) struct Logins {
    provider: Provider,

    /// The address the provider sends the browser back to.
    redirect: String,
    web: reqwest::Client,
    found: tokio::sync::Mutex<Option<(Instant, Arc<Discovery>)>>,

    /// By the hash of the secret the app names the login with.
    waiting: Mutex<HashMap<String, Waiting>>,

    /// Held while a login is renewed: a refresh token used twice ends the login at many providers.
    renewing: tokio::sync::Mutex<()>,
}

/// A login that was started.
pub(crate) struct Begun {
    pub login: String,
    pub url: String,
}

struct Waiting {
    /// The hash of the value that finds the login when the browser comes back.
    state: String,
    nonce: String,
    verifier: String,

    /// Where the app listens on the person's device.
    port: u16,
    until: Instant,
    stage: Stage,
}

/// Where the provider answers, as it describes itself.
#[derive(Debug, Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    userinfo_endpoint: Option<String>,

    #[serde(default)]
    token_endpoint_auth_methods_supported: Vec<String>,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    id_token: Option<String>,
    refresh_token: Option<String>,
}

/// What an ID token says.
#[derive(Debug, Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: Audience,
    exp: i64,
    nonce: Option<String>,
}

/// What the provider says about a person: only their id and plan are read.
#[derive(Debug, Deserialize)]
struct Person {
    sub: String,
    plan: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Refusal {
    #[serde(default)]
    error: String,
}

/* === Enums === */

enum Stage {
    /// The browser is at the provider.
    Away,

    /// The browser came back; the app shows the code with this hash once.
    Back { code: String, who: Who },

    /// The app took the result.
    Done(Who),
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}

/// Why a login failed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    /// The person has to log in again.
    #[error("the login service ended this login; log in again")]
    Ended,

    #[error("the login expired; start again")]
    Expired,

    #[error("too many logins are under way; try again in a few minutes")]
    Busy,

    #[error("the login service did not answer as expected: {0}")]
    Provider(String),
}

/* === Implementations === */

impl fmt::Debug for Provider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Provider").field("name", &self.name).field("issuer", &self.issuer).finish_non_exhaustive()
    }
}

impl Provider {
    /// The provider, unless one of its addresses could be read by others on the way.
    pub(crate) fn checked(self) -> std::result::Result<Self, String> {
        for address in std::iter::once(&self.issuer).chain(&self.plans_url) {
            if !is_private(address) {
                return Err(format!("the provider's address {address:?} has to start with https://"));
            }
        }
        Ok(self)
    }
}

impl Logins {
    /// Logins at `provider` for the server people reach at `url`.
    pub(crate) fn new(provider: Provider, url: &str) -> Result<Self> {
        let web = reqwest::Client::builder().timeout(ANSWER_WAIT).redirect(reqwest::redirect::Policy::none()).build();
        Ok(Self {
            provider,
            redirect: format!("{}{CALLBACK}", url.trim_end_matches('/')),
            web: web.map_err(failed)?,
            found: tokio::sync::Mutex::default(),
            waiting: Mutex::default(),
            renewing: tokio::sync::Mutex::default(),
        })
    }

    pub(crate) fn provider(&self) -> &Provider {
        &self.provider
    }

    /// Starts a login for an app that listens on `port` of the person's device.
    pub(crate) async fn begin(&self, port: u16) -> Result<Begun> {
        let discovery = self.discover().await?;
        let (login, state, nonce, verifier) = (secret::token(), secret::token(), secret::token(), secret::token());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let url = address(
            &discovery.authorization_endpoint,
            &[
                ("response_type", "code"),
                ("client_id", &self.provider.client_id),
                ("redirect_uri", &self.redirect),
                ("scope", &self.provider.scopes.join(" ")),
                ("state", &state),
                ("nonce", &nonce),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
            ],
        )?;
        let mut waiting = self.waiting.lock().expect("logins lock");
        waiting.retain(|_, login| login.until > Instant::now());
        if waiting.len() >= MOST_WAITING {
            return Err(Error::Busy);
        }
        let begun = Waiting {
            state: secret::hash(&state),
            nonce,
            verifier,
            port,
            until: Instant::now() + LOGIN_LIFE,
            stage: Stage::Away,
        };
        waiting.insert(secret::hash(&login), begun);
        Ok(Begun { login, url })
    }

    /// Takes the browser back from the provider, and returns where on the person's device it goes
    /// next. `query` is what the provider added to the address.
    pub(crate) async fn come_back(&self, query: &str) -> Result<String> {
        let answer: HashMap<String, String> =
            Url::parse(&format!("{}?{query}", self.redirect)).map(|url| url.query_pairs().into_owned().collect()).unwrap_or_default();
        let state = secret::hash(answer.get("state").map(String::as_str).unwrap_or_default());
        let (key, nonce, verifier, port) = {
            let waiting = self.waiting.lock().expect("logins lock");
            let live = |login: &&Waiting| login.state == state && login.until > Instant::now() && matches!(login.stage, Stage::Away);
            let (key, login) = waiting.iter().find(|(_, login)| live(login)).ok_or(Error::Expired)?;
            (key.clone(), login.nonce.clone(), login.verifier.clone(), login.port)
        };
        let back = |name: &str, value: &str| address(&format!("http://127.0.0.1:{port}/"), &[(name, value)]);
        let Some(code) = answer.get("code") else {
            let reason = answer.get("error").map_or("no code", String::as_str);
            tracing::info!(%reason, "someone did not log in");
            self.waiting.lock().expect("logins lock").remove(&key);
            return back("error", "The login service did not log you in.");
        };
        let who = match self.redeem(code, &nonce, &verifier).await {
            Ok(who) => who,
            Err(error) => {
                tracing::warn!(%error, "a login failed");
                self.waiting.lock().expect("logins lock").remove(&key);
                return back("error", &error.to_string());
            }
        };
        let code = secret::token();
        let mut waiting = self.waiting.lock().expect("logins lock");
        waiting.get_mut(&key).ok_or(Error::Expired)?.stage = Stage::Back { code: secret::hash(&code), who };
        back("code", &code)
    }

    /// Who logged in, for the app that started `login` and got `code` from the browser. The result can
    /// be read with [`Logins::who`] for an hour.
    pub(crate) fn finish(&self, login: &str, code: &str) -> Result<Who> {
        let mut waiting = self.waiting.lock().expect("logins lock");
        let login = waiting.get_mut(&secret::hash(login)).filter(|login| login.until > Instant::now()).ok_or(Error::Expired)?;
        let who = match &login.stage {
            Stage::Back { code: expected, who } if *expected == secret::hash(code) => who.clone(),
            _ => return Err(Error::Expired),
        };
        (login.stage, login.until) = (Stage::Done(who.clone()), Instant::now() + RESULT_LIFE);
        Ok(who)
    }

    /// Who finished `login`.
    pub(crate) fn who(&self, login: &str) -> Result<Who> {
        let waiting = self.waiting.lock().expect("logins lock");
        match waiting.get(&secret::hash(login)) {
            Some(Waiting { stage: Stage::Done(who), until, .. }) if *until > Instant::now() => Ok(who.clone()),
            _ => Err(Error::Expired),
        }
    }

    /// Forgets `login`, once an account came of it.
    pub(crate) fn forget(&self, login: &str) {
        self.waiting.lock().expect("logins lock").remove(&secret::hash(login));
    }

    /// Asks the provider about the person behind a login again. `latest` reads the login as it is
    /// stored once it is this call's turn, and `keep` stores the answer before anyone else's.
    pub(crate) async fn renew(&self, latest: impl FnOnce() -> Option<Login>, keep: impl Fn(&Who)) -> Result<()> {
        let _turn = self.renewing.lock().await;
        let Some(login) = latest().filter(|login| !login.lapsed) else { return Err(Error::Ended) };
        if login.who.token.is_empty() || login.who.issuer != self.provider.issuer {
            return Err(Error::Ended);
        }
        let discovery = self.discover().await?;
        let form = [("grant_type", "refresh_token"), ("refresh_token", login.who.token.as_str())];
        let tokens = self.tokens(&discovery, &form).await?;
        let mut who = Who {
            token: tokens.refresh_token.unwrap_or(login.who.token),
            ..login.who
        };
        // The Old Token May Be Used Up, So the New One Is Kept Before Anything Else Can Fail.
        keep(&who);
        who.plan = self.plan(&discovery, &tokens.access_token, &who.subject).await?;
        keep(&who);
        Ok(())
    }

    /// Trades the code the provider gave the browser for who logged in.
    async fn redeem(&self, code: &str, nonce: &str, verifier: &str) -> Result<Who> {
        let discovery = self.discover().await?;
        let form =
            [("grant_type", "authorization_code"), ("code", code), ("redirect_uri", self.redirect.as_str()), ("code_verifier", verifier)];
        let tokens = self.tokens(&discovery, &form).await?;
        let claims = tokens.id_token.as_deref().and_then(claims).ok_or_else(|| Error::Provider("no readable ID token".into()))?;
        self.check(&claims, nonce)?;
        Ok(Who {
            plan: self.plan(&discovery, &tokens.access_token, &claims.sub).await?,
            issuer: self.provider.issuer.clone(),
            subject: claims.sub,
            token: tokens.refresh_token.unwrap_or_default(),
        })
    }

    /// Checks an ID token. It came straight from the provider over a verified connection, which
    /// OpenID Connect accepts in place of checking its signature (Core 1.0, section 3.1.3.7).
    fn check(&self, claims: &Claims, nonce: &str) -> Result<()> {
        let ours = match &claims.aud {
            Audience::One(id) => *id == self.provider.client_id,
            Audience::Many(ids) => ids.as_slice() == std::slice::from_ref(&self.provider.client_id),
        };
        let fits = claims.iss.trim_end_matches('/') == self.provider.issuer
            && ours
            && claims.nonce.as_deref() == Some(nonce)
            && claims.exp.saturating_mul(1000) > now()
            && !claims.sub.is_empty();
        if fits { Ok(()) } else { Err(Error::Provider("the ID token is not for this login".into())) }
    }

    /// The plan the provider's profile names for the person `subject`; empty without one.
    async fn plan(&self, discovery: &Discovery, access: &str, subject: &str) -> Result<String> {
        let Some(profile) = &discovery.userinfo_endpoint else { return Ok(String::new()) };
        let answer = read(self.web.get(profile).bearer_auth(access).send().await.map_err(failed)?).await?;
        let person: Person = parse(answer.ok().ok_or_else(|| Error::Provider("it refused to show the profile".into()))?)?;
        if person.sub != subject {
            return Err(Error::Provider("the profile is someone else's".into()));
        }
        Ok(person.plan.unwrap_or_default())
    }

    async fn tokens(&self, discovery: &Discovery, form: &[(&str, &str)]) -> Result<Tokens> {
        let Provider { client_id, secret, .. } = &self.provider;
        let request = self.web.post(&discovery.token_endpoint);
        let methods = &discovery.token_endpoint_auth_methods_supported;
        let in_form = !methods.is_empty() && !methods.iter().any(|method| method == "client_secret_basic");
        let request = match in_form {
            true => {
                let named = [("client_id", client_id.as_str()), ("client_secret", secret.as_str())];
                request.form(&form.iter().copied().chain(named).collect::<Vec<_>>())
            }
            false => request.basic_auth(encode(client_id), Some(encode(secret))).form(form),
        };
        match read(request.send().await.map_err(failed)?).await? {
            Ok(answer) => parse(answer),
            Err(answer) => match parse::<Refusal>(answer).unwrap_or_default().error.as_str() {
                "invalid_grant" => Err(Error::Ended),
                refusal => Err(Error::Provider(format!("it refused the login ({refusal})"))),
            },
        }
    }

    /// Where the provider answers.
    async fn discover(&self) -> Result<Arc<Discovery>> {
        let mut found = self.found.lock().await;
        if let Some((at, discovery)) = found.as_ref()
            && at.elapsed() < DISCOVERY_LIFE
        {
            return Ok(Arc::clone(discovery));
        }
        let about = format!("{}/.well-known/openid-configuration", self.provider.issuer);
        let answer = read(self.web.get(about).send().await.map_err(failed)?).await?;
        let discovery: Discovery = parse(answer.ok().ok_or_else(|| Error::Provider("it does not describe itself".into()))?)?;
        if discovery.issuer.trim_end_matches('/') != self.provider.issuer {
            return Err(Error::Provider("it describes another issuer".into()));
        }
        let addresses = [&discovery.authorization_endpoint, &discovery.token_endpoint].into_iter().chain(&discovery.userinfo_endpoint);
        if !addresses.into_iter().all(|address| is_private(address)) {
            return Err(Error::Provider("one of its addresses does not start with https://".into()));
        }
        let discovery = Arc::new(discovery);
        *found = Some((Instant::now(), Arc::clone(&discovery)));
        Ok(discovery)
    }
}

/* === Private Functions === */

/// Whether nobody on the way can read what is sent to `address`: it uses HTTPS, or never leaves this
/// machine.
fn is_private(address: &str) -> bool {
    Url::parse(address).is_ok_and(|url| {
        url.scheme() == "https" || (url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")))
    })
}

/// The claims of an ID token, unchecked.
fn claims(token: &str) -> Option<Claims> {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?).ok()
}

/// An answer's body, as `Err` when the provider refused.
async fn read(mut answer: reqwest::Response) -> Result<std::result::Result<Vec<u8>, Vec<u8>>> {
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(failed)? {
        if body.len() + chunk.len() > MAX_ANSWER {
            return Err(Error::Provider("it sent too much".into()));
        }
        body.extend_from_slice(&chunk);
    }
    match answer.status().is_success() {
        true => Ok(Ok(body)),
        false if answer.status().is_client_error() => Ok(Err(body)),
        false => Err(Error::Provider(format!("it answered {}", answer.status()))),
    }
}

fn parse<T: for<'a> Deserialize<'a>>(body: Vec<u8>) -> Result<T> {
    // Only the Kind of Fault: the Full Error Can Quote a Token.
    serde_json::from_slice(&body).map_err(|error| Error::Provider(format!("an answer is not readable ({:?})", error.classify())))
}

/// A client id or secret as HTTP Basic carries it (RFC 6749, section 2.3.1).
fn encode(text: &str) -> String {
    let keeps = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
    text.bytes().map(|byte| if keeps(byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") }).collect()
}

/// A fault on the way to the provider, without the address, which can hold a code.
fn failed(error: reqwest::Error) -> Error {
    Error::Provider(error.without_url().to_string())
}

/// `address` with `query` added to it.
fn address(address: &str, query: &[(&str, &str)]) -> Result<String> {
    let url = Url::parse_with_params(address, query);
    url.map(String::from).map_err(|error| Error::Provider(format!("{address:?} is no address ({error})")))
}

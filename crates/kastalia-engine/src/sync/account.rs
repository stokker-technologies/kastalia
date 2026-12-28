/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Accounts on a server, from a device's side. A device makes an account's keys itself, and gets
//! them later from another device or with the Recovery Phrase; the server only ever holds what it
//! cannot open.
//!
//! There are three ways in. [`create`] makes a new account with a setup code, an invite or a share
//! link, or with a login from [`super::login`]. [`with_phrase`] opens the locked account key with the 12 words. [`show_code`] shows a code
//! that someone types on a device that is signed in, which [`approve`]s this one; both devices prove
//! that they know the code, so the server between them cannot swap a key.
//!
//! [`change_keys`] replaces the Recovery Phrase, the account key or both, and signs out lost devices.

/* === Imports === */

// Standard Library Imports
use std::fmt;
use std::time::Duration;

// Third Party Imports
use kastalia_crypto::identity::{Followed, Identity as Keys, KeyChange, Signer};
use kastalia_crypto::link::LinkSecret;
use kastalia_crypto::pair::{Approver, DeviceCode, Joiner};
use kastalia_crypto::phrase::{PhraseKey, RecoveryPhrase, proof};
use kastalia_crypto::seal::ExchangePublic;
use kastalia_crypto::{
    AccountKey, AccountPublic, DeviceKey, DevicePublic, Fingerprint, GraphKey, HybridSignature, Key, Purpose, enrollment,
};
use kastalia_protocol::Message as _;
use kastalia_protocol::server::v2 as pb;
use kastalia_transport::web::{ServerAddress, TUNNEL};

// Local Imports
use super::sealed::{account_client, crypto, graph_key_context, status};
use super::sharing::{self, Invitation};
use crate::error::{Error, Result};

/* === Constants === */

/// What a device is told whose account got new keys without it.
const NEW_KEYS: &str =
    "Your account's keys were replaced on another device. Connect this device again with your Recovery Phrase or a code.";

/// What a device is told whose own server offers it keys that are not the account's.
const WRONG_KEYS: &str = "The server's keys for this account are not the ones this device knows.";

const PROFILE: &[u8] = b"profile";
const ACCOUNT_KEY: &[u8] = b"kastalia account key for device ";

/// How long a device that was typed a code waits for the other's answer.
const ANSWER_WAIT: Duration = Duration::from_secs(20);

/// How often it asks for the answer.
const ANSWER_EVERY: Duration = Duration::from_millis(500);

/* === Structs === */

/// What a device holds for one account: the account key, which opens graph keys, and a key of its
/// own, which signs what it writes and receives a new account key.
pub struct Identity {
    /// The server's permanent id.
    pub server: String,

    /// The account's id on it.
    pub id: String,
    pub account: AccountKey,

    /// The fingerprints of the account's keys, and how often they changed.
    pub keys: Keys,

    /// The device's id, and its key.
    pub device: String,
    pub device_key: DeviceKey,
}

/// A device that has just signed in.
#[derive(Debug)]
pub struct SignedIn {
    pub identity: Identity,

    /// The token its calls carry.
    pub token: String,
    pub account: pb::Account,
}

/// What an account knows about its person.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub name: String,

    /// The account key before the current one: member lists it signed count until they are signed
    /// again.
    pub previous: Option<Fingerprint>,
}

/// One of an account's devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,

    /// When it signed in and when it last called the server, in Unix milliseconds.
    pub created_at: i64,
    pub last_used_at: i64,
    pub current: bool,
}

/// A sign-in the Recovery Phrase proved, before the device is signed in.
pub struct Proven {
    server: ServerAddress,
    server_id: String,
    request: String,
    phrase: PhraseKey,
    account: AccountKey,
    answer: pb::ProveSignInResponse,
}

/// A code this device shows, for someone to type on a device that is signed in.
pub struct ShownCode {
    server: ServerAddress,
    server_id: String,
    request: String,
    code: DeviceCode,
    expires_in: Duration,
    every: Duration,
}

/// A device whose code was right, waiting for a yes or no.
pub struct Asking {
    server: ServerAddress,
    locator: String,
    joiner: Joiner,

    /// What the device calls itself.
    pub name: String,
}

/// What [`change_keys`] does.
pub struct NewKeys<'a> {
    /// The phrase in use now, when it was typed. Without it the change can be undone with that
    /// phrase for 7 days, and every other device has to be added again.
    pub proof: Option<&'a RecoveryPhrase>,

    /// The phrase from now on; the same one keeps it.
    pub phrase: &'a RecoveryPhrase,

    /// Also replaces the account key, which cuts off whoever has a lost device or saw the old
    /// phrase.
    pub account: bool,

    /// The device that is lost, which is signed out.
    pub lost: Option<&'a str>,
}

/// How a new account is made.
#[derive(Clone, Copy, Default)]
pub struct NewAccount<'a> {
    /// The setup code or invite; empty with a share link, or when the login is enough.
    pub code: &'a str,

    /// A share link, whose graph the account joins.
    pub invitation: Option<&'a Invitation>,

    /// The finished login the account belongs to, on a server with a login service.
    pub login: Option<&'a str>,

    /// Whether the login leaves the account it had. That one is deleted after 30 days, unless one of
    /// its devices or its phrase brings it back.
    pub start_again: bool,

    /// What locks the account's key. Only a server that runs on someone's device needs none.
    pub phrase: Option<&'a RecoveryPhrase>,

    /// What the person and this device are called.
    pub name: &'a str,
    pub device: &'a str,
}

/* === Implementations === */

impl Identity {
    /// A new device of an account.
    fn new(server: String, id: String, account: AccountKey, keys: Keys) -> Result<Self> {
        Ok(Self {
            server,
            id,
            account,
            keys,
            device: random_id()?,
            device_key: DeviceKey::generate().map_err(crypto)?,
        })
    }

    /// The account of the person whose device runs the server at hand, which needs no sign-in and
    /// so has no phrase.
    pub fn of_this_device(server: &str, id: &str, device: &str) -> Result<Self> {
        let account = AccountKey::generate().map_err(crypto)?;
        let keys = Keys::new(&account.public(), None);
        Ok(Self {
            device: device.to_owned(),
            ..Self::new(server.to_owned(), id.to_owned(), account, keys)?
        })
    }

    /// The account without the device, for another device.
    fn to_grant(&self) -> pb::AccountSecrets {
        pb::AccountSecrets {
            server: self.server.clone(),
            account: self.id.clone(),
            account_key: self.account.seed().as_bytes().to_vec(),
            keys: self.keys.to_bytes(),
            ..pb::AccountSecrets::default()
        }
    }

    fn from_grant(grant: pb::AccountSecrets) -> Result<Self> {
        let account = AccountKey::from_seed(Key::from_slice(&grant.account_key).map_err(crypto)?);
        let keys = Keys::from_slice(&grant.keys).map_err(crypto)?;
        if keys.account != account.public().fingerprint() {
            return Err(Error::Invalid("the account key does not match its fingerprint".into()));
        }
        Self::new(grant.server, grant.account, account, keys)
    }

    /// The identity as text, for a keychain.
    pub fn to_text(&self) -> String {
        let secrets = pb::AccountSecrets {
            device: self.device.clone(),
            device_key: self.device_key.seed().as_bytes().to_vec(),
            ..self.to_grant()
        };
        secrets.encode_to_vec().iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The identity [`Self::to_text`] wrote.
    pub fn from_text(text: &str) -> Result<Self> {
        let malformed = || Error::Invalid("not an identity".into());
        let digits = text.as_bytes().chunks(2).map(|pair| std::str::from_utf8(pair).ok().filter(|pair| pair.len() == 2));
        let bytes: Option<Vec<u8>> = digits.map(|pair| u8::from_str_radix(pair?, 16).ok()).collect();
        let secrets = pb::AccountSecrets::decode(bytes.ok_or_else(malformed)?.as_slice()).map_err(|_| malformed())?;
        let device_key = DeviceKey::from_seed(Key::from_slice(&secrets.device_key).map_err(|_| malformed())?);
        Ok(Self {
            device: secrets.device.clone(),
            device_key,
            ..Self::from_grant(secrets)?
        })
    }

    /// This device as it signs in, called `name`.
    fn new_device(&self, name: &str) -> Result<pb::NewDevice> {
        let (signing, exchange) = (self.device_key.public(), self.device_key.exchange().public());
        let signed = self.account.sign(Purpose::Enrollment, &enrollment(&self.device, &signing, &exchange)).map_err(crypto)?;
        Ok(pb::NewDevice {
            id: self.device.clone(),
            signing_key: signing.0.to_vec(),
            exchange_key: exchange.as_bytes().to_vec(),
            enrollment: signed.as_bytes().to_vec(),
            sealed_name: self.account.seal_own(name.as_bytes(), &device_context(&self.device)).map_err(crypto)?,
        })
    }

    fn finish(self, signed_in: Option<pb::SignedIn>) -> Result<SignedIn> {
        let signed_in = signed_in.ok_or_else(|| Error::Sync("the server sent no token".into()))?;
        let account = signed_in.account.ok_or_else(|| Error::Sync("the server sent no account".into()))?;
        Ok(SignedIn {
            identity: self,
            token: signed_in.token,
            account,
        })
    }

    /// A profile that calls the account's person `name`, as only this account can read it.
    pub fn sealed_profile(&self, name: &str) -> Result<Vec<u8>> {
        let profile = Profile { name: name.to_owned(), previous: None };
        profile.seal(&self.account)
    }

    /// What this account's profile says.
    pub fn profile(&self, account: &pb::Account) -> Profile {
        open_profile(&self.account, &account.sealed_profile)
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Identity").field("id", &self.id).field("keys", &self.keys).finish_non_exhaustive()
    }
}

impl Profile {
    fn seal(&self, account: &AccountKey) -> Result<Vec<u8>> {
        let profile = pb::Profile {
            name: self.name.clone(),
            previous_key: self.previous.map(|key| key.as_bytes().to_vec()).unwrap_or_default(),
        };
        account.seal_own(&profile.encode_to_vec(), PROFILE).map_err(crypto)
    }
}

impl Proven {
    /// Whether the account's keys were changed without this phrase. The device is not signed in
    /// then: [`Proven::take_back`] undoes the change.
    pub fn replaced(&self) -> bool {
        self.answer.replaced
    }

    /// What the account's person is called.
    pub fn name(&self) -> String {
        open_profile(&self.account, &self.answer.sealed_profile).name
    }

    /// The account's other devices, so lost ones can be signed out.
    pub fn devices(&self) -> Vec<Device> {
        self.answer.devices.iter().map(|device| device_from_pb(&self.account, device)).collect()
    }

    /// Signs this device in, called `name`.
    pub async fn finish(self, name: &str) -> Result<SignedIn> {
        if self.replaced() {
            return Err(Error::Denied("This account's keys were changed without this Recovery Phrase.".into()));
        }
        let keys = Keys {
            number: last_change(&self.answer.changes)?,
            account: self.account.public().fingerprint(),
            phrase: Some(self.phrase.signing().public().fingerprint()),
            unconfirmed: None,
        };
        let identity = Identity::new(self.server_id, self.answer.account, self.account, keys)?;
        let request = pb::FinishSignInRequest {
            request: self.request,
            device: Some(identity.new_device(name)?),
        };
        let response = account_client(&self.server)?.finish_sign_in(request).await.map_err(status)?.into_inner();
        identity.finish(response.signed_in)
    }

    /// Takes back an account whose keys were changed without this phrase: gives it a new account
    /// key and signs every device out but this one, called `name`. Graphs shared with others get
    /// new keys when [`sharing::settle`] next runs.
    pub async fn take_back(self, name: &str) -> Result<SignedIn> {
        let old = self.account.public().fingerprint();
        let account = AccountKey::generate().map_err(crypto)?;
        let public = account.public();
        let phrase = self.phrase.signing();
        let keys = Keys {
            number: last_change(&self.answer.changes)? + 1,
            account: public.fingerprint(),
            phrase: Some(phrase.public().fingerprint()),
            unconfirmed: None,
        };
        let change = KeyChange {
            id: self.answer.account.clone(),
            number: keys.number,
            account: keys.account,
            phrase: phrase.public().fingerprint(),
        };
        let graph_keys = reseal_graph_keys(&self.account, &account, &self.answer.account, &self.answer.graph_keys)?;
        let pins = sharing::reseal_pins(&self.account, &account, &self.answer.pins)?;
        let profile = Profile {
            previous: Some(old),
            ..open_profile(&self.account, &self.answer.sealed_profile)
        };
        let identity = Identity::new(self.server_id, self.answer.account, account, keys)?;
        let request = pb::ChangeKeysRequest {
            request: self.request,
            change: change.signed_by_phrase(&phrase).map_err(crypto)?,
            keys: Some(public_keys(&public, Some(&self.phrase))),
            locked_key: self.phrase.lock(&identity.account).map_err(crypto)?,
            sealed_profile: profile.seal(&identity.account)?,
            devices: Vec::new(),
            graph_keys,
            device: Some(identity.new_device(name)?),
            pins,
        };
        let response = account_client(&self.server)?.change_keys(request).await.map_err(status)?.into_inner();
        identity.finish(response.signed_in)
    }
}

impl ShownCode {
    /// The code to show, such as `WDJB-MJHT`.
    pub fn text(&self) -> String {
        self.code.show()
    }

    /// Waits until someone typed the code on another device and said yes, then signs this device
    /// in, called `name`. `None` when the code is used up without that, because it expired, was
    /// mistyped or was turned away: the device then shows a new one.
    pub async fn wait(self, name: &str) -> Result<Option<SignedIn>> {
        let mut client = account_client(&self.server)?;
        let deadline = tokio::time::Instant::now() + self.expires_in;
        let mut code = Some(self.code);
        let mut waiting = None;
        let grant = loop {
            if tokio::time::Instant::now() >= deadline {
                return Ok(None);
            }
            tokio::time::sleep(self.every).await;
            let request = pb::PollSignInRequest { request: self.request.clone() };
            let poll = match client.poll_sign_in(request).await {
                Ok(poll) => poll.into_inner(),
                // A Passing Fault Does Not Use the Code Up.
                Err(fault) if matches!(fault.code(), tonic::Code::Unavailable | tonic::Code::DeadlineExceeded) => continue,
                Err(refused) => return Err(status(refused)),
            };
            match poll.state() {
                pb::SignInState::Waiting => {}
                pb::SignInState::Asked => {
                    let Some(code) = code.take() else { continue };
                    let Ok((answer, state)) = code.answer(&poll.share, name.as_bytes()) else { return Ok(None) };
                    let request = pb::AnswerSignInRequest { request: self.request.clone(), answer };
                    client.answer_sign_in(request).await.map_err(status)?;
                    waiting = Some(state);
                }
                pb::SignInState::Granted => break poll.grant,
                pb::SignInState::Denied | pb::SignInState::Expired | pb::SignInState::Unspecified => return Ok(None),
            }
        };
        let refused =
            || Error::Denied("The server answered instead of your other device. Try again, and check the server's address.".into());
        let payload = waiting.ok_or_else(refused)?.open(&grant).map_err(|_| refused())?;
        let grant = pb::AccountSecrets::decode(payload.as_slice()).map_err(|_| refused())?;
        if grant.server != self.server_id {
            return Err(refused());
        }
        let identity = Identity::from_grant(grant)?;
        let request = pb::FinishSignInRequest {
            request: self.request,
            device: Some(identity.new_device(name)?),
        };
        let response = client.finish_sign_in(request).await.map_err(status)?.into_inner();
        identity.finish(response.signed_in).map(Some)
    }
}

impl Asking {
    /// Hands the device the account of `identity`.
    pub async fn add(self, identity: &Identity) -> Result<()> {
        let grant = self.joiner.grant(&identity.to_grant().encode_to_vec()).map_err(crypto)?;
        decide(&self.server, self.locator, grant).await
    }

    /// Turns the device away.
    pub async fn refuse(self) -> Result<()> {
        decide(&self.server, self.locator, Vec::new()).await
    }
}

/* === Public Functions === */

/// A typed server address as a URL: `https://` unless it names this machine, which gets `http://`. An
/// iroh tunnel address stays as it is.
pub fn server_url(typed: &str) -> String {
    let typed = typed.trim().trim_end_matches('/');
    if typed.is_empty() || typed.contains("://") || typed.starts_with(TUNNEL) {
        return typed.to_owned();
    }
    let local = ["localhost", "127.0.0.1", "[::1]", "host.docker.internal"]
        .iter()
        .any(|host| typed == *host || typed.starts_with(&format!("{host}:")));
    format!("{}://{typed}", if local { "http" } else { "https" })
}

/// Why a call to a server failed, in the server's or the other device's words.
pub fn reason(error: Error) -> String {
    match error {
        Error::Denied(reason) | Error::Sync(reason) | Error::Invalid(reason) => reason,
        error => error.to_string(),
    }
}

/// What the server at `server` is; needs no token.
pub async fn server_info(server: &ServerAddress) -> Result<pb::GetServerInfoResponse> {
    let response = account_client(server)?.get_server_info(pb::GetServerInfoRequest {}).await.map_err(|refused| match refused.code() {
        tonic::Code::Unimplemented => Error::Sync("This server runs an older version of Kastalia. Update it first.".into()),
        _ => status(refused),
    })?;
    let info = response.into_inner();
    if info.id.is_empty() {
        return Err(Error::Sync("the server did not say what it is".into()));
    }
    Ok(info)
}

/// What the setup code or invite `code` is for. A share link is read with [`Invitation::read`].
pub async fn check_code(server: &ServerAddress, code: &str) -> Result<pb::CodeKind> {
    let request = pb::CheckCodeRequest { code: code.to_owned() };
    Ok(account_client(server)?.check_code(request).await.map_err(status)?.into_inner().kind())
}

/// Makes an account for `name` on `server` with a setup code or an invite, locked with `phrase`, and
/// signs this device in, called `device`.
pub async fn create(server: &ServerAddress, code: &str, phrase: &RecoveryPhrase, name: &str, device: &str) -> Result<SignedIn> {
    let account = NewAccount {
        code,
        phrase: Some(phrase),
        name,
        device,
        ..NewAccount::default()
    };
    create_with(server, account).await
}

/// Makes an account like [`create`] from the share link `invitation`, and joins its graph. The
/// account has no phrase on a server that runs on someone's device.
pub async fn create_from_link(
    server: &ServerAddress, invitation: &Invitation, phrase: Option<&RecoveryPhrase>, name: &str, device: &str,
) -> Result<SignedIn> {
    let account = NewAccount {
        invitation: Some(invitation),
        phrase,
        name,
        device,
        ..NewAccount::default()
    };
    create_with(server, account).await
}

/// Makes an account on `server` and signs this device in.
pub async fn create_with(server: &ServerAddress, new: NewAccount<'_>) -> Result<SignedIn> {
    let NewAccount { invitation, name, .. } = new;
    let info = server_info(server).await?;
    let account = AccountKey::generate().map_err(crypto)?;
    let phrase = new.phrase.map(|phrase| phrase.on(&info.id));
    let public = account.public();
    let keys = Keys::new(&public, phrase.as_ref().map(|phrase| phrase.signing().public()).as_ref());
    let locked_key = phrase.as_ref().map(|phrase| phrase.lock(&account)).transpose().map_err(crypto)?.unwrap_or_default();
    let identity = Identity::new(info.id, random_id()?, account, keys)?;
    let profile = Profile { name: name.to_owned(), previous: None };
    let request = pb::CreateAccountRequest {
        code: invitation.map_or_else(|| new.code.to_owned(), Invitation::code),
        account: identity.id.clone(),
        keys: Some(public_keys(&public, phrase.as_ref())),
        locked_key,
        sealed_profile: profile.seal(&identity.account)?,
        device: Some(identity.new_device(new.device)?),
        join: invitation.map(|invitation| invitation.join(&identity, name)).transpose()?,
        login: new.login.unwrap_or_default().to_owned(),
        start_again: new.start_again,
    };
    let response = account_client(server)?.create_account(request).await.map_err(status)?.into_inner();
    let signed_in = identity.finish(response.signed_in)?;
    if let Some(invitation) = invitation {
        let server = ServerAddress {
            url: server.url.clone(),
            token: signed_in.token.clone(),
        };
        invitation.keep(&server, &signed_in.identity).await?;
    }
    Ok(signed_in)
}

/// Opens the account `phrase` belongs to on `server`. Fails when no account there has it.
pub async fn with_phrase(server: &ServerAddress, phrase: &RecoveryPhrase) -> Result<Proven> {
    let info = server_info(server).await?;
    let mut client = account_client(server)?;
    let phrase = phrase.on(&info.id);
    let request = client.begin_sign_in(pb::BeginSignInRequest::default()).await.map_err(status)?.into_inner().request;
    let signing = phrase.signing();
    let signature = signing.sign(Purpose::SignIn, &proof(&request, &server.url)).map_err(crypto)?;
    let prove = pb::ProveSignInRequest {
        request: request.clone(),
        key: signing.public().fingerprint().as_bytes().to_vec(),
        address: server.url.clone(),
        signature: signature.as_bytes().to_vec(),
        machine: String::new(),
    };
    let answer = client.prove_sign_in(prove).await.map_err(status)?.into_inner();
    let wrong = || Error::Denied(WRONG_KEYS.into());
    let account = phrase.unlock(&answer.locked_key).map_err(|_| wrong())?;
    let public = answer.keys.as_ref().map(|keys| keys.account.as_slice()).unwrap_or_default();
    if !answer.replaced && account.public().to_bytes() != public {
        return Err(wrong());
    }
    Ok(Proven {
        server: server.clone(),
        server_id: info.id,
        request,
        phrase,
        account,
        answer,
    })
}

/// Signs in the machine whose token is `secret`, for one run called `name`. The token holds all it
/// needs, so nothing has to be kept: every run signs in again.
pub async fn with_token(server: &ServerAddress, secret: &LinkSecret, name: &str) -> Result<SignedIn> {
    let info = server_info(server).await?;
    let mut client = account_client(server)?;
    let request = client.begin_sign_in(pb::BeginSignInRequest::default()).await.map_err(status)?.into_inner().request;
    let account = secret.key();
    let signature = account.sign(Purpose::SignIn, &proof(&request, &server.url)).map_err(crypto)?;
    let prove = pb::ProveSignInRequest {
        request: request.clone(),
        address: server.url.clone(),
        signature: signature.as_bytes().to_vec(),
        machine: secret.account(),
        ..pb::ProveSignInRequest::default()
    };
    client.prove_sign_in(prove).await.map_err(status)?;
    let keys = Keys::new(&account.public(), None);
    let identity = Identity::new(info.id, secret.account(), account, keys)?;
    let request = pb::FinishSignInRequest {
        request,
        device: Some(identity.new_device(name)?),
    };
    let response = client.finish_sign_in(request).await.map_err(status)?.into_inner();
    identity.finish(response.signed_in)
}

/// Starts signing this device in with a code to type on another device.
pub async fn show_code(server: &ServerAddress) -> Result<ShownCode> {
    show_code_for(server, "").await
}

/// Starts signing this device in like [`show_code`], for the account of a finished `login`: its other
/// devices then ask for the code by themselves.
pub async fn show_code_for(server: &ServerAddress, login: &str) -> Result<ShownCode> {
    let info = server_info(server).await?;
    let request = pb::BeginSignInRequest { login: login.to_owned() };
    let begun = account_client(server)?.begin_sign_in(request).await.map_err(status)?.into_inner();
    Ok(ShownCode {
        server: server.clone(),
        server_id: info.id,
        request: begun.request,
        code: DeviceCode::generate(&begun.locator).map_err(crypto)?,
        expires_in: Duration::from_secs(begun.expires_in.into()),
        every: Duration::from_secs(begun.interval.max(1).into()),
    })
}

/// Finds the device that shows the code `typed` and checks that both know it. A wrong code is used
/// up, and the device shows a new one.
pub async fn approve(server: &ServerAddress, typed: &str) -> Result<Asking> {
    let code = DeviceCode::parse(typed).map_err(|_| Error::Invalid("A code has eight letters and digits, such as WDJB-MJHT.".into()))?;
    let locator = code.locator.clone();
    let approver: Approver = code.approve().map_err(crypto)?;
    let mut client = account_client(server)?;
    let request = pb::ApproveSignInRequest {
        locator: locator.clone(),
        share: approver.share().to_vec(),
    };
    client.approve_sign_in(request).await.map_err(|refused| match refused.code() {
        tonic::Code::NotFound => Error::Invalid("No device is waiting with this code. Check it, or use the new one it shows.".into()),
        _ => status(refused),
    })?;
    let deadline = tokio::time::Instant::now() + ANSWER_WAIT;
    let answer = loop {
        let request = pb::GetSignInAnswerRequest { locator: locator.clone() };
        let answer = client.get_sign_in_answer(request).await.map_err(status)?.into_inner().answer;
        if !answer.is_empty() {
            break answer;
        }
        if tokio::time::Instant::now() >= deadline {
            decide(server, locator, Vec::new()).await?;
            return Err(Error::Sync("The other device did not answer. Try the new code it shows.".into()));
        }
        tokio::time::sleep(ANSWER_EVERY).await;
    };
    match approver.check(&answer) {
        Ok(joiner) => Ok(Asking {
            server: server.clone(),
            locator,
            name: String::from_utf8_lossy(&joiner.details).chars().filter(|letter| !letter.is_control()).take(80).collect(),
            joiner,
        }),
        Err(_) => {
            decide(server, locator, Vec::new()).await?;
            Err(Error::Invalid("That code is not right. Type the new one the other device shows.".into()))
        }
    }
}

/// Answers once a device that logged in as the caller starts or stops showing a code, when `waiting`
/// says how it was before, or after a while without a change. Whether one waits now.
pub async fn await_device(server: &ServerAddress, waiting: bool) -> Result<bool> {
    let answer = account_client(server)?.await_sign_in(pb::AwaitSignInRequest { waiting }).await.map_err(status)?;
    Ok(answer.into_inner().waiting)
}

/// What the caller may keep on `server`; `refresh` asks the login service again first.
pub async fn plan(server: &ServerAddress, refresh: bool) -> Result<pb::GetPlanResponse> {
    Ok(account_client(server)?.get_plan(pb::GetPlanRequest { refresh }).await.map_err(status)?.into_inner())
}

/// The caller's account as `server` has it, with `identity` brought up to date when its keys were
/// changed on another device: `Some` when there is a newer one to keep.
pub async fn refresh(server: &ServerAddress, identity: &Identity) -> Result<(pb::Account, Option<Identity>)> {
    let answer = account_client(server)?.who_am_i(pb::WhoAmIRequest {}).await.map_err(status)?.into_inner();
    let account = answer.account.ok_or_else(|| Error::Sync("the server sent no account".into()))?;
    if account.id != identity.id {
        return Err(Error::Denied(WRONG_KEYS.into()));
    }
    let keys = match identity.keys.follow(&identity.id, &answer.changes) {
        Ok(Followed::Trusted(keys)) => keys,
        Ok(Followed::Check(_)) | Err(_) => return Err(Error::Denied(NEW_KEYS.into())),
    };
    if keys == identity.keys {
        return Ok((account, None));
    }
    let key = match keys.account == identity.keys.account {
        true => identity.account.clone(),
        false => {
            let context = account_key_context(&identity.device);
            let seed = identity.device_key.exchange().open(&answer.sealed_key, &context).map_err(|_| Error::Denied(NEW_KEYS.into()))?;
            AccountKey::from_seed(Key::from_slice(&seed).map_err(crypto)?)
        }
    };
    if key.public().fingerprint() != keys.account {
        return Err(Error::Denied(NEW_KEYS.into()));
    }
    let identity = Identity {
        server: identity.server.clone(),
        id: identity.id.clone(),
        account: key,
        keys,
        device: identity.device.clone(),
        device_key: identity.device_key.clone(),
    };
    Ok((account, Some(identity)))
}

/// Replaces the account's keys as `change` says and returns the identity to keep. With a new account
/// key, every graph the account owns also moves to a new key.
pub async fn change_keys(server: &ServerAddress, identity: &Identity, change: NewKeys<'_>) -> Result<Identity> {
    let (account, newer) = refresh(server, identity).await?;
    let identity = newer.as_ref().unwrap_or(identity);
    let mut client = account_client(server)?;
    let key = if change.account { AccountKey::generate().map_err(crypto)? } else { identity.account.clone() };
    let public = key.public();
    let phrase = change.phrase.on(&identity.server);
    let next = KeyChange {
        id: identity.id.clone(),
        number: identity.keys.number + 1,
        account: public.fingerprint(),
        phrase: phrase.signing().public().fingerprint(),
    };
    let proof = change.proof.map(|proof| proof.on(&identity.server).signing());
    if let Some(proof) = &proof
        && identity.keys.current_phrase() != Some(proof.public().fingerprint())
    {
        return Err(Error::Invalid("These words are not this account's Recovery Phrase.".into()));
    }
    let signed = match &proof {
        Some(proof) => next.signed_by_phrase(proof),
        None => next.signed_by_account(&identity.account),
    }
    .map_err(crypto)?;
    let mut profile = identity.profile(&account);
    let (mut devices, mut graph_keys, mut pins) = (Vec::new(), Vec::new(), Vec::new());
    if change.account {
        profile.previous = Some(identity.keys.account);
        for device in client.list_devices(pb::ListDevicesRequest {}).await.map_err(status)?.into_inner().devices {
            // Without the Phrase Any of Them May Be in Someone Else's Hands.
            let stays = device.current || (proof.is_some() && change.lost != Some(device.id.as_str()));
            if stays && let Some(copy) = copy_for(&identity.account, &key, &device)? {
                devices.push(copy);
            }
        }
        for graph in super::all_graphs(&mut client).await.map_err(status)? {
            graph_keys.extend(reseal_graph_keys(&identity.account, &key, &identity.id, &graph.keys)?);
            pins.push(pb::SealedPin {
                graph: graph.id,
                sealed: graph.sealed_pin,
            });
        }
        pins = sharing::reseal_pins(&identity.account, &key, &pins)?;
    }
    let request = pb::ChangeKeysRequest {
        request: String::new(),
        change: signed.clone(),
        keys: Some(public_keys(&public, Some(&phrase))),
        locked_key: phrase.lock(&key).map_err(crypto)?,
        sealed_profile: profile.seal(&key)?,
        devices,
        graph_keys,
        device: None,
        pins,
    };
    client.change_keys(request).await.map_err(status)?;
    if let Some(lost) = change.lost.filter(|_| !change.account) {
        client.revoke_device(pb::RevokeDeviceRequest { id: lost.to_owned() }).await.map_err(status)?;
    }
    // Read Back as the Account's Other Devices Will, So All of Them Trust the Same.
    let (Followed::Trusted(keys) | Followed::Check(keys)) = identity.keys.follow(&identity.id, &[signed]).map_err(crypto)?;
    Ok(Identity {
        server: identity.server.clone(),
        id: identity.id.clone(),
        account: key,
        keys,
        device: identity.device.clone(),
        device_key: identity.device_key.clone(),
    })
}

/// The account's signed-in devices, newest first.
pub async fn devices(server: &ServerAddress, identity: &Identity) -> Result<Vec<Device>> {
    let devices = account_client(server)?.list_devices(pb::ListDevicesRequest {}).await.map_err(status)?.into_inner().devices;
    Ok(devices.iter().map(|device| device_from_pb(&identity.account, device)).collect())
}

/// Changes what the account's person is called. People they share graphs with see it once
/// [`sharing::settle`] next runs.
pub async fn rename(server: &ServerAddress, identity: &Identity, name: &str) -> Result<()> {
    let (account, _) = refresh(server, identity).await?;
    let profile = Profile {
        name: name.to_owned(),
        ..identity.profile(&account)
    };
    let request = pb::SetProfileRequest {
        sealed_profile: profile.seal(&identity.account)?,
    };
    account_client(server)?.set_profile(request).await.map_err(status)?;
    Ok(())
}

/// Deletes the account: at once with its `phrase`, otherwise after 30 days in which any of its
/// devices can bring it back. Returns when it will be gone, in Unix milliseconds, or 0.
pub async fn delete(server: &ServerAddress, phrase: Option<&RecoveryPhrase>) -> Result<i64> {
    let request = match phrase {
        Some(phrase) => with_phrase(server, phrase).await?.request,
        None => String::new(),
    };
    Ok(account_client(server)?.delete_account(pb::DeleteAccountRequest { request }).await.map_err(status)?.into_inner().deleted_at)
}

/// Brings back an account that waits to be deleted.
pub async fn restore(server: &ServerAddress) -> Result<()> {
    account_client(server)?.restore_account(pb::RestoreAccountRequest {}).await.map_err(status)?;
    Ok(())
}

/// Signs the account's device `device` out. It keeps what it already has; [`change_keys`] is what
/// cuts off a lost one.
pub async fn sign_out(server: &ServerAddress, device: &str) -> Result<()> {
    account_client(server)?.revoke_device(pb::RevokeDeviceRequest { id: device.to_owned() }).await.map_err(status)?;
    Ok(())
}

/// Signs out the device whose token `server` carries.
pub async fn sign_out_here(server: &ServerAddress) -> Result<()> {
    let device = account_client(server)?.who_am_i(pb::WhoAmIRequest {}).await.map_err(status)?.into_inner().device;
    sign_out(server, &device).await
}

/// Makes a one-time code that lets someone new in to the server, as an admin when `operator` holds.
/// Returns it with when it expires, in Unix milliseconds.
pub async fn invite(server: &ServerAddress, operator: bool) -> Result<(String, i64)> {
    let invite = account_client(server)?.create_invite(pb::CreateInviteRequest { operator }).await.map_err(status)?.into_inner();
    Ok((invite.code, invite.expires_at))
}

/// Makes `account` an admin of the server, or a member again.
pub async fn set_operator(server: &ServerAddress, account: &str, operator: bool) -> Result<()> {
    let request = pb::SetOperatorRequest { account: account.to_owned(), operator };
    account_client(server)?.set_operator(request).await.map_err(status)?;
    Ok(())
}

/// What takes up space in the server's data folder, for its admins; `None` from a server too old to say.
pub async fn storage(server: &ServerAddress) -> Result<Option<pb::GetStorageResponse>> {
    match account_client(server)?.get_storage(pb::GetStorageRequest {}).await {
        Ok(answer) => Ok(Some(answer.into_inner())),
        Err(refused) if refused.code() == tonic::Code::Unimplemented => Ok(None),
        Err(refused) => Err(status(refused)),
    }
}

/* === Private Functions === */

/// The keys an account is known by, to send to a server.
fn public_keys(account: &AccountPublic, phrase: Option<&PhraseKey>) -> pb::AccountKeys {
    pb::AccountKeys {
        account: account.to_bytes(),
        phrase: phrase.map(|phrase| phrase.signing().public().as_bytes().to_vec()).unwrap_or_default(),
    }
}

async fn decide(server: &ServerAddress, locator: String, grant: Vec<u8>) -> Result<()> {
    account_client(server)?.decide_sign_in(pb::DecideSignInRequest { locator, grant }).await.map_err(status)?;
    Ok(())
}

/// 32 random hexadecimal digits.
fn random_id() -> Result<String> {
    let random = Key::random().map_err(crypto)?;
    Ok(random.as_bytes()[..16].iter().map(|byte| format!("{byte:02x}")).collect())
}

/// How many changes `changes`, oldest first, lead to.
fn last_change(changes: &[Vec<u8>]) -> Result<u64> {
    let Some(last) = changes.last() else { return Ok(0) };
    let (change, _): (KeyChange, Signer) = KeyChange::verify(last).map_err(crypto)?;
    Ok(change.number)
}

/// The new account key `next` for `device`, or `None` when the account did not enroll it.
fn copy_for(old: &AccountKey, next: &AccountKey, device: &pb::Device) -> Result<Option<pb::DeviceCopy>> {
    let Ok(signing) = <[u8; 32]>::try_from(device.signing_key.as_slice()) else { return Ok(None) };
    let Ok(exchange) = ExchangePublic::from_slice(&device.exchange_key) else { return Ok(None) };
    let enrolled = enrollment(&device.id, &DevicePublic(signing), &exchange);
    let vouched = HybridSignature::from_slice(&device.enrollment)
        .is_ok_and(|signature| old.public().verify(Purpose::Enrollment, &enrolled, &signature).is_ok());
    if !vouched {
        return Ok(None);
    }
    Ok(Some(pb::DeviceCopy {
        id: device.id.clone(),
        sealed_key: exchange.seal(next.seed().as_bytes(), &account_key_context(&device.id)).map_err(crypto)?,
        enrollment: next.sign(Purpose::Enrollment, &enrolled).map_err(crypto)?.as_bytes().to_vec(),
        sealed_name: next.seal_own(device_name(old, device).as_bytes(), &device_context(&device.id)).map_err(crypto)?,
    }))
}

/// Copies of graph keys sealed to `old`, sealed to `next` instead. One that does not open is left
/// out.
fn reseal_graph_keys(old: &AccountKey, next: &AccountKey, account: &str, copies: &[pb::GraphKey]) -> Result<Vec<pb::GraphKey>> {
    let public = next.public();
    let mut resealed = Vec::new();
    for copy in copies {
        let context = graph_key_context(&copy.graph);
        let Some(key) = old.open(&copy.sealed_key, &context).ok().and_then(|bytes| GraphKey::from_bytes(&bytes).ok()) else { continue };
        resealed.push(sharing::sealed_to(account, &public.exchange, &copy.graph, &key)?);
    }
    Ok(resealed)
}

fn open_profile(account: &AccountKey, sealed: &[u8]) -> Profile {
    let profile = account.open_own(sealed, PROFILE).ok().and_then(|bytes| pb::Profile::decode(bytes.as_slice()).ok()).unwrap_or_default();
    Profile {
        name: profile.name,
        previous: Fingerprint::from_slice(&profile.previous_key).ok(),
    }
}

fn device_from_pb(account: &AccountKey, device: &pb::Device) -> Device {
    Device {
        id: device.id.clone(),
        name: device_name(account, device),
        created_at: device.created_at,
        last_used_at: device.last_used_at,
        current: device.current,
    }
}

fn device_name(account: &AccountKey, device: &pb::Device) -> String {
    let name = account.open_own(&device.sealed_name, &device_context(&device.id)).unwrap_or_default();
    String::from_utf8(name).ok().filter(|name| !name.is_empty()).unwrap_or_else(|| "Unnamed Device".into())
}

fn device_context(device: &str) -> Vec<u8> {
    [b"device ", device.as_bytes()].concat()
}

fn account_key_context(device: &str) -> Vec<u8> {
    [ACCOUNT_KEY, device.as_bytes()].concat()
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_identity_survives_its_text_and_a_grant_carries_no_device() {
        let account = AccountKey::generate().unwrap();
        let keys = Keys::new(&account.public(), None);
        let identity = Identity::new("s1".into(), "a1".into(), account, keys).unwrap();
        let read = Identity::from_text(&identity.to_text()).unwrap();
        assert_eq!((&read.server, &read.id, &read.device, &read.keys), (&identity.server, &identity.id, &identity.device, &identity.keys));
        assert_eq!(read.account.public(), identity.account.public());
        assert_eq!(read.device_key.public(), identity.device_key.public());
        assert!(identity.to_text().len() < 2_000, "it fits every keychain");

        let grant = identity.to_grant();
        assert!(grant.device.is_empty() && grant.device_key.is_empty());
        let other = Identity::from_grant(grant).unwrap();
        assert_ne!(other.device, identity.device);
        assert!(Identity::from_text("00").is_err());
    }

    #[test]
    fn a_new_account_key_goes_only_to_devices_the_old_one_signed() {
        let (old, next) = (AccountKey::generate().unwrap(), AccountKey::generate().unwrap());
        let keys = Keys::new(&old.public(), None);
        let identity = Identity::new("s1".into(), "a1".into(), old.clone(), keys).unwrap();
        let new = identity.new_device("Laptop").unwrap();
        let device = pb::Device {
            id: new.id,
            sealed_name: new.sealed_name,
            signing_key: new.signing_key,
            exchange_key: new.exchange_key,
            enrollment: new.enrollment,
            ..pb::Device::default()
        };
        let copy = copy_for(&old, &next, &device).unwrap().unwrap();
        let seed = identity.device_key.exchange().open(&copy.sealed_key, &account_key_context(&identity.device)).unwrap();
        assert_eq!(seed, next.seed().as_bytes());
        let renamed = pb::Device {
            sealed_name: copy.sealed_name,
            ..device.clone()
        };
        assert_eq!(device_name(&next, &renamed), "Laptop");
        let planted = pb::Device { id: "another".into(), ..device };
        assert!(copy_for(&old, &next, &planted).unwrap().is_none());
    }
}

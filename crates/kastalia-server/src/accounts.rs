/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The account service: accounts made from keys the devices hold, signing devices in with a code or
// the Recovery Phrase, and the member lists that say who may open which graph. Everything the
// server is told is checked against the keys it knows, so a stolen token alone changes no key and
// no member list.

/* === Imports === */

// Standard Library Imports
use std::collections::HashMap;
use std::time::Duration;

// Third Party Imports
use kastalia_protocol::server::v2::{self as pb, account_service_server::AccountService};
use tonic::{Request, Response, Status};

// Local Imports
use crate::http::Host;
use crate::login::{self, LOGIN_LIFE, Logins};
use crate::secret;
use crate::server::{CODE_PATIENCE, Error, Server, Session, now};
use kastalia_crypto::identity::{Identity, KeyChange, Signer};
use kastalia_crypto::link::{self, verify_join};
use kastalia_crypto::members::{self, MemberList};
use kastalia_crypto::pair::random_half;
use kastalia_crypto::phrase::proof;
use kastalia_crypto::seal::ExchangePublic;
use kastalia_crypto::{AccountPublic, DevicePublic, Fingerprint, HybridPublic, HybridSignature, Purpose, enrollment};
use kastalia_domain::NodeId;
use kastalia_storage::Role;
use kastalia_storage::control::{self, CodeKind, Control, DELETE_AFTER, SignIn, Who};

/* === Constants === */

/// How long an invite works.
const INVITE_LIFE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How long a device may wait to be signed in, and how often it asks.
const SIGN_IN_LIFE: Duration = Duration::from_secs(5 * 60);
const SIGN_IN_INTERVAL: Duration = Duration::from_secs(2);

/// How long an app waits to hear that a device of its account shows a code, before it asks again.
const AWAIT_SIGN_IN: Duration = Duration::from_secs(50);

/// The longest sealed name, sealed or locked key, and message between two devices the server keeps.
const MAX_NAME: usize = 4 * 1024;
const MAX_SEALED: usize = 4 * 1024;
const MAX_MESSAGE: usize = 16 * 1024;

/// How many graphs a list call returns when it names no page size, and at most.
const DEFAULT_PAGE: usize = 100;
const MAX_PAGE: usize = 500;

/* === Structs === */

pub(crate) struct Accounts {
    server: Server,
}

/* === Implementations === */

impl Accounts {
    pub(crate) fn new(server: Server) -> Self {
        Self { server }
    }

    fn signed_in(&self, account: &str, token: String) -> Result<pb::SignedIn, Status> {
        let account = self.server.control().account(account).map_err(internal)?.ok_or_else(gone)?;
        Ok(pb::SignedIn {
            token,
            account: Some(self.account_to_pb(&account)?),
        })
    }

    fn account_to_pb(&self, account: &control::Account) -> Result<pb::Account, Status> {
        Ok(pb::Account {
            id: account.id.clone(),
            keys: Some(keys_to_pb(&account.keys)),
            sealed_profile: account.keys.profile.clone(),
            operator: account.operator,
            owner: self.server.is_owner(&account.id).map_err(internal)?,
            deleted_at: account.delete_at.unwrap_or(0),
        })
    }

    fn logins(&self) -> Result<&Logins, Status> {
        self.server.logins().ok_or_else(|| Status::failed_precondition("this server has no login service"))
    }

    /// The finished login a new account belongs to, on a server that has them. A setup code or an
    /// invite stands in for one: its login service may not know the server's owner or a guest.
    fn new_login(&self, request: &pb::CreateAccountRequest) -> Result<Option<Who>, Status> {
        let Some(logins) = self.server.logins() else { return Ok(None) };
        let control = self.server.control();
        let grant = control.code(&secret::hash_code(&request.code)).map_err(internal)?;
        if request.login.is_empty() && request.join.is_none() && grant.is_some() {
            return Ok(None);
        }
        if request.login.is_empty() {
            return Err(Status::permission_denied(format!("log in with {} to get an account here", logins.provider().name)));
        }
        let who = logins.who(&request.login).map_err(login_failed)?;
        if control.login(&who.issuer, &who.subject).map_err(internal)?.is_some() && !request.start_again {
            return Err(Status::already_exists("this login has an account here already"));
        }
        Ok(Some(who))
    }

    /// Refuses to change or delete graphs for an account that its owner may still take back: whoever
    /// signs their lists now could lock the owner out of them.
    fn uncontested(&self, account: &str) -> Result<(), Status> {
        match self.server.control().is_contested(account).map_err(internal)? {
            true => Err(Status::failed_precondition(
                "This account got new keys without its Recovery Phrase. For 7 days after that, its graphs can't be shared, changed or deleted.",
            )),
            false => Ok(()),
        }
    }

    /// Whether `address` is where this server is: its configured one, or else the host the request
    /// was sent to. A server that passes on a proof it was given names itself here.
    fn is_here(&self, address: &str, host: Option<&Host>) -> bool {
        let bare = |address: &str| {
            let address = address.trim().trim_end_matches('/').to_lowercase();
            let (scheme, rest) = address.split_once("://").map_or(("", address.as_str()), |(scheme, rest)| (scheme, rest));
            let default = if scheme == "http" { ":80" } else { ":443" };
            rest.strip_suffix(default).unwrap_or(rest).to_owned()
        };
        match (&self.server.config().url, host) {
            (Some(url), _) => bare(url) == bare(address),
            (None, Some(Host(host))) => bare(address) == bare(host) || bare(address) == host.to_lowercase(),
            (None, None) => false,
        }
    }

    /// The live sign-in `request` that proved a Recovery Phrase, with its account and how often that
    /// account's keys had changed when the phrase was the one in use.
    fn proven(&self, request: &str) -> Result<(control::Account, i64), Status> {
        let control = self.server.control();
        match control.sign_in(&secret::hash(request)).map_err(internal)? {
            SignIn::Proven { account, number } => Ok((control.account(&account).map_err(internal)?.ok_or_else(gone)?, number)),
            _ => Err(Status::permission_denied("sign in with the Recovery Phrase again")),
        }
    }

    fn graph_to_pb(
        &self, control: &Control, account: &control::Account, graph: &control::GraphRecord, role: Role,
    ) -> Result<pb::Graph, Status> {
        let joined = match role {
            Role::Owner => control.members(&graph.id).map_err(internal)?.iter().filter(|member| member.joined.is_some()).count(),
            _ => 0,
        };
        Ok(pb::Graph {
            id: graph.id.clone(),
            sealed_name: graph.name.clone(),
            created_at: graph.created_at,
            role: role_to_pb(role) as i32,
            owner: graph.owner.clone(),
            version: u64::try_from(graph.version).unwrap_or(0),
            joined: u32::try_from(joined).unwrap_or(u32::MAX),
            keys: graph_keys_to_pb(control.graph_keys(&graph.id, &account.id, account.number).map_err(internal)?),
            sealed_pin: control.pin(&graph.id, &account.id, account.number).map_err(internal)?.unwrap_or_default(),
            size: self.server.size(&graph.id),
        })
    }

    /// Checks that the open link `join` names vouches for the account `id` with `keys`.
    fn check_join(&self, code: &str, join: &pb::Join, id: &str, keys: &Identity) -> Result<control::Joined, Status> {
        let invalid = || Status::permission_denied("the share link is not valid; it may have expired or been used");
        let link = link::id(code);
        let (open, owner) = {
            let control = self.server.control();
            let open = control.link(&link).map_err(internal)?.ok_or_else(invalid)?;
            let owner = control.graph(&open.graph).map_err(internal)?.ok_or_else(invalid)?.owner;
            (open, owner)
        };
        let public = AccountPublic::from_slice(&open.public).map_err(internal)?;
        let signature = signature(&join.signature)?;
        verify_join(&public, &open.graph, id, keys, &signature).map_err(|_| invalid())?;
        self.server.quota().people_room(&owner, id)?;
        Ok(control::Joined {
            link,
            public: open.public,
            signature: join.signature.clone(),
            name: sealed(&join.sealed_name, MAX_NAME, "name")?,
        })
    }

    fn join(&self, account: &str, device: Option<&str>, joined: &control::Joined) -> Result<(), Status> {
        let mut control = self.server.control();
        let (graph, role) = control
            .join(account, joined)
            .map_err(internal)?
            .ok_or_else(|| Status::permission_denied("the share link is not valid; it may have expired or been used"))?;
        control.audit(Some(account), device, "graph.join", &format!("{graph} as {role}")).map_err(internal)
    }
}

#[tonic::async_trait]
impl AccountService for Accounts {
    async fn get_server_info(&self, request: Request<pb::GetServerInfoRequest>) -> Result<Response<pb::GetServerInfoResponse>, Status> {
        let config = self.server.config();
        let known = session(&request).is_ok();
        Ok(Response::new(pb::GetServerInfoResponse {
            id: self.server.control().server_id().map_err(internal)?,
            identifier: config.identifier.clone(),
            label: config.name.clone(),
            description: config.description.clone(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            device: self.server.is_in_an_app(),
            provider: config.provider.as_ref().map(|provider| provider.name.clone()).unwrap_or_default(),
            tags: if known { config.tags.clone() } else { Vec::new() },
            attributes: if known { config.attributes.clone().into_iter().collect() } else { HashMap::new() },
        }))
    }

    async fn check_code(&self, request: Request<pb::CheckCodeRequest>) -> Result<Response<pb::CheckCodeResponse>, Status> {
        let code = request.into_inner().code;
        let control = self.server.control();
        if let Some(grant) = control.code(&secret::hash_code(&code)).map_err(internal)? {
            let kind = match grant.kind {
                CodeKind::Setup => pb::CodeKind::Setup,
                CodeKind::Invite => pb::CodeKind::Invite,
            };
            return Ok(Response::new(pb::CheckCodeResponse { kind: kind as i32, invitation: None }));
        }
        let invalid = || Status::permission_denied("the code is not valid; it may have expired or been used");
        let link = control.link(&link::id(code.trim())).map_err(internal)?.ok_or_else(invalid)?;
        let graph = control.graph(&link.graph).map_err(internal)?.ok_or_else(invalid)?;
        let owner = control.account(&graph.owner).map_err(internal)?.ok_or_else(invalid)?;
        Ok(Response::new(pb::CheckCodeResponse {
            kind: pb::CodeKind::Share as i32,
            invitation: Some(pb::Invitation {
                keys: graph_keys_to_pb(control.graph_keys(&graph.id, &link.id, 0).map_err(internal)?),
                graph: Some(pb::Graph {
                    id: graph.id,
                    sealed_name: graph.name,
                    created_at: graph.created_at,
                    role: role_to_pb(link.role) as i32,
                    owner: graph.owner,
                    version: u64::try_from(graph.version).unwrap_or(0),
                    ..pb::Graph::default()
                }),
                signed_list: graph.list,
                owner: Some(keys_to_pb(&owner.keys)),
            }),
        }))
    }

    async fn create_account(&self, request: Request<pb::CreateAccountRequest>) -> Result<Response<pb::CreateAccountResponse>, Status> {
        let mut request = request.into_inner();
        check_id(&request.account)?;
        let sealed_profile = std::mem::take(&mut request.sealed_profile);
        let (public, keys) = keys_from_pb(request.keys.take(), std::mem::take(&mut request.locked_key), sealed_profile)?;
        if keys.phrase.is_none() && !self.server.is_in_an_app() {
            return Err(Status::invalid_argument("an account on this server needs a Recovery Phrase"));
        }
        let login = self.new_login(&request)?;
        let device = device_from_pb(request.device, &public)?;
        let token = secret::token();
        let first = Some((&device, secret::hash(&token)));
        let first = first.as_ref().map(|(device, token)| (*device, token.as_str()));
        match &request.join {
            Some(join) => {
                let joined = self.check_join(&request.code, join, &request.account, &identity(&public, &keys, 0)?)?;
                self.server.control().create_account(&request.account, &keys, None, first).map_err(taken)?;
                self.join(&request.account, Some(&device.id), &joined)
                    .inspect_err(|_| drop(self.server.control().delete_account(&request.account)))?;
            }
            None => {
                let code = (login.is_none() || !request.code.is_empty()).then(|| secret::hash_code(&request.code));
                let made = self.server.control().create_account(&request.account, &keys, code.as_deref(), first).map_err(taken)?;
                made.ok_or_else(|| Status::permission_denied("the code is not valid; it may have expired or been used"))?;
                self.server.access_changed();
            }
        }
        if let Some(who) = login {
            // Bound First, So the Lock Is Free When a Refused Account Is Deleted Again.
            let opened = self.server.control().set_login(&who, &request.account);
            opened.inspect_err(|_| drop(self.server.delete_account(&request.account))).map_err(internal)?;
            self.logins()?.forget(&request.login);
        }
        self.server.control().audit(Some(&request.account), Some(&device.id), "account.create", "").map_err(internal)?;
        tracing::info!(id = %request.account, "new account");
        Ok(Response::new(pb::CreateAccountResponse {
            signed_in: Some(self.signed_in(&request.account, token)?),
        }))
    }

    async fn begin_login(&self, request: Request<pb::BeginLoginRequest>) -> Result<Response<pb::BeginLoginResponse>, Status> {
        let port = u16::try_from(request.into_inner().port).ok().filter(|port| *port > 0);
        let port = port.ok_or_else(|| Status::invalid_argument("the port is not valid"))?;
        let begun = self.logins()?.begin(port).await.map_err(login_failed)?;
        Ok(Response::new(pb::BeginLoginResponse {
            login: begun.login,
            url: begun.url,
            expires_in: u32::try_from(LOGIN_LIFE.as_secs()).unwrap_or(u32::MAX),
        }))
    }

    async fn finish_login(&self, request: Request<pb::FinishLoginRequest>) -> Result<Response<pb::FinishLoginResponse>, Status> {
        let session = request.extensions().get::<Session>().cloned();
        let request = request.into_inner();
        let logins = self.logins()?;
        let who = logins.finish(&request.login, &request.code).map_err(login_failed)?;
        let mut control = self.server.control();
        let known = control.login(&who.issuer, &who.subject).map_err(internal)?;
        let Some(session) = session else {
            if let Some(known) = &known {
                control.renew_login(&known.account, &who.token, &who.plan).map_err(internal)?;
            }
            return Ok(Response::new(pb::FinishLoginResponse { known: known.is_some() }));
        };
        for_people(&session.account)?;
        logins.forget(&request.login);
        let account = &session.account.id;
        let mine = control.login_of(account).map_err(internal)?;
        match (&known, &mine) {
            (Some(known), _) if known.account != *account => {
                return Err(Status::already_exists("this login belongs to another account here"));
            }
            (None, Some(_)) => return Err(Status::failed_precondition("log in as the person this account belongs to")),
            (Some(_), _) => control.renew_login(account, &who.token, &who.plan).map_err(internal)?,
            (None, None) => control.set_login(&who, account).map_err(internal)?,
        }
        control.audit(Some(account), Some(&session.device.id), "account.login", "").map_err(internal)?;
        Ok(Response::new(pb::FinishLoginResponse { known: true }))
    }

    async fn begin_sign_in(&self, request: Request<pb::BeginSignInRequest>) -> Result<Response<pb::BeginSignInResponse>, Status> {
        let login = request.into_inner().login;
        let wanted = match login.is_empty() {
            true => None,
            false => {
                let who = self.logins()?.who(&login).map_err(login_failed)?;
                let found = self.server.control().login(&who.issuer, &who.subject).map_err(internal)?;
                Some(found.ok_or_else(|| Status::not_found("this login has no account here yet"))?.account)
            }
        };
        let request = secret::token();
        let expires_at = now() + millis(SIGN_IN_LIFE);
        let mut control = self.server.control();
        loop {
            let locator = random_half().map_err(internal)?;
            if control.begin_sign_in(&secret::hash(&request), &locator, expires_at).map_err(internal)? {
                if let Some(account) = &wanted {
                    control.want_sign_in(&secret::hash(&request), account).map_err(internal)?;
                    self.server.asks(&secret::hash(&request));
                }
                return Ok(Response::new(pb::BeginSignInResponse {
                    request,
                    locator,
                    expires_in: u32::try_from(SIGN_IN_LIFE.as_secs()).unwrap_or(u32::MAX),
                    interval: u32::try_from(SIGN_IN_INTERVAL.as_secs()).unwrap_or(u32::MAX),
                }));
            }
        }
    }

    async fn poll_sign_in(&self, request: Request<pb::PollSignInRequest>) -> Result<Response<pb::PollSignInResponse>, Status> {
        let hash = secret::hash(&request.into_inner().request);
        let found = self.server.control().sign_in(&hash).map_err(internal)?;
        if matches!(found, SignIn::Waiting) {
            self.server.asks(&hash);
        }
        let (state, share, grant) = match found {
            SignIn::Waiting | SignIn::Proven { .. } => (pb::SignInState::Waiting, Vec::new(), Vec::new()),
            SignIn::Asked { share } => (pb::SignInState::Asked, share, Vec::new()),
            SignIn::Granted { grant, .. } => (pb::SignInState::Granted, Vec::new(), grant),
            SignIn::Denied => (pb::SignInState::Denied, Vec::new(), Vec::new()),
            SignIn::Expired => (pb::SignInState::Expired, Vec::new(), Vec::new()),
        };
        Ok(Response::new(pb::PollSignInResponse { state: state as i32, share, grant }))
    }

    async fn answer_sign_in(&self, request: Request<pb::AnswerSignInRequest>) -> Result<Response<pb::AnswerSignInResponse>, Status> {
        let request = request.into_inner();
        let answer = sealed(&request.answer, MAX_MESSAGE, "answer")?;
        match self.server.control().answer_sign_in(&secret::hash(&request.request), &answer).map_err(internal)? {
            true => Ok(Response::new(pb::AnswerSignInResponse {})),
            false => Err(waits_no_more()),
        }
    }

    async fn prove_sign_in(&self, request: Request<pb::ProveSignInRequest>) -> Result<Response<pb::ProveSignInResponse>, Status> {
        let host = request.extensions().get::<Host>().cloned();
        let request = request.into_inner();
        let unknown = || Status::permission_denied("no account here has this Recovery Phrase");
        if !self.is_here(&request.address, host.as_ref()) {
            return Err(Status::permission_denied("the sign-in was meant for another server's address"));
        }
        let hash = secret::hash(&request.request);
        let mut control = self.server.control();
        if !request.machine.is_empty() {
            return prove_machine(&mut control, &hash, &request).map(Response::new);
        }
        let (account, keys, number) = control.account_by_phrase(&request.key).map_err(internal)?.ok_or_else(unknown)?;
        let phrase = keys.phrase.as_ref().filter(|_| !account.disabled).ok_or_else(unknown)?;
        let public = HybridPublic::from_slice(&phrase.public).map_err(internal)?;
        public
            .verify(Purpose::SignIn, &proof(&request.request, &request.address), &signature(&request.signature)?)
            .map_err(|_| unknown())?;
        if !control.prove_sign_in(&hash, &account.id, number).map_err(internal)? {
            return Err(waits_no_more());
        }
        control.audit(Some(&account.id), None, "account.phrase", "").map_err(internal)?;
        Ok(Response::new(pb::ProveSignInResponse {
            keys: Some(keys_to_pb(&account.keys)),
            locked_key: phrase.locked.clone(),
            sealed_profile: keys.profile.clone(),
            replaced: number != account.number,
            changes: control.key_changes(&account.id).map_err(internal)?,
            devices: control.devices(&account.id).map_err(internal)?.into_iter().map(|device| device_to_pb(device, "")).collect(),
            graph_keys: graph_keys_to_pb(control.account_graph_keys(&account.id, number).map_err(internal)?),
            pins: control
                .account_pins(&account.id, number)
                .map_err(internal)?
                .into_iter()
                .map(|(graph, sealed)| pb::SealedPin { graph, sealed })
                .collect(),
            account: account.id,
        }))
    }

    async fn finish_sign_in(&self, request: Request<pb::FinishSignInRequest>) -> Result<Response<pb::FinishSignInResponse>, Status> {
        let request = request.into_inner();
        let hash = secret::hash(&request.request);
        let mut control = self.server.control();
        let account = match control.sign_in(&hash).map_err(internal)? {
            SignIn::Granted { account, .. } | SignIn::Proven { account, .. } => account,
            _ => return Err(waits_no_more()),
        };
        let account = control.account(&account).map_err(internal)?.filter(|account| !account.disabled).ok_or_else(gone)?;
        // Only a Device That Really Has the Account Key Can Sign This.
        let device = device_from_pb(request.device, &AccountPublic::from_slice(&account.keys.account).map_err(internal)?)?;
        let token = secret::token();
        control.finish_sign_in(&hash, &account.id, &device, &secret::hash(&token)).map_err(taken)?;
        control.audit(Some(&account.id), Some(&device.id), "device.sign_in", "").map_err(internal)?;
        drop(control);
        Ok(Response::new(pb::FinishSignInResponse {
            signed_in: Some(self.signed_in(&account.id, token)?),
        }))
    }

    async fn approve_sign_in(&self, request: Request<pb::ApproveSignInRequest>) -> Result<Response<pb::ApproveSignInResponse>, Status> {
        let session = person(&request)?;
        let request = request.into_inner();
        let share = sealed(&request.share, MAX_MESSAGE, "share")?;
        let asked = self.server.control().ask_sign_in(&request.locator, &session.account.id, &session.device.id, &share);
        self.server.waiting_changed();
        match asked.map_err(internal)? {
            true => Ok(Response::new(pb::ApproveSignInResponse {})),
            false => Err(Status::not_found("no device is waiting with this code")),
        }
    }

    async fn get_sign_in_answer(
        &self, request: Request<pb::GetSignInAnswerRequest>,
    ) -> Result<Response<pb::GetSignInAnswerResponse>, Status> {
        let session = session(&request)?;
        let found = self.server.control().sign_in_answer(&request.into_inner().locator, &session.device.id).map_err(internal)?;
        Ok(Response::new(pb::GetSignInAnswerResponse { answer: found.ok_or_else(waits_no_more)? }))
    }

    async fn decide_sign_in(&self, request: Request<pb::DecideSignInRequest>) -> Result<Response<pb::DecideSignInResponse>, Status> {
        let session = person(&request)?;
        let request = request.into_inner();
        if request.grant.len() > MAX_MESSAGE {
            return Err(Status::invalid_argument("the sealed account key is too long"));
        }
        let grant = Some(request.grant.as_slice()).filter(|grant| !grant.is_empty());
        let mut control = self.server.control();
        if !control.decide_sign_in(&request.locator, &session.device.id, grant).map_err(internal)? {
            return Err(waits_no_more());
        }
        let action = if grant.is_some() { "device.approve" } else { "device.deny" };
        control.audit(Some(&session.account.id), Some(&session.device.id), action, "").map_err(internal)?;
        Ok(Response::new(pb::DecideSignInResponse {}))
    }

    async fn await_sign_in(&self, request: Request<pb::AwaitSignInRequest>) -> Result<Response<pb::AwaitSignInResponse>, Status> {
        let session = person(&request)?;
        let before = request.into_inner().waiting;
        let mut changed = self.server.waiting();
        let until = tokio::time::Instant::now() + AWAIT_SIGN_IN;
        loop {
            let waiting = self.server.is_wanted(&session.account.id).map_err(internal)?;
            if waiting != before {
                return Ok(Response::new(pb::AwaitSignInResponse { waiting }));
            }
            tokio::select! {
                _ = changed.changed() => {}
                // Nothing Tells When a Device Stops Asking.
                () = tokio::time::sleep(CODE_PATIENCE / 2), if waiting => {}
                () = tokio::time::sleep_until(until) => return Ok(Response::new(pb::AwaitSignInResponse { waiting })),
                () = self.server.stopping().cancelled() => return Err(Status::unavailable("the server is stopping")),
            }
        }
    }

    async fn who_am_i(&self, request: Request<pb::WhoAmIRequest>) -> Result<Response<pb::WhoAmIResponse>, Status> {
        let session = session(&request)?;
        Ok(Response::new(pb::WhoAmIResponse {
            account: Some(self.account_to_pb(&session.account)?),
            changes: self.server.control().key_changes(&session.account.id).map_err(internal)?,
            device: session.device.id,
            sealed_key: session.device.sealed_key.unwrap_or_default(),
        }))
    }

    async fn change_keys(&self, request: Request<pb::ChangeKeysRequest>) -> Result<Response<pb::ChangeKeysResponse>, Status> {
        let caller = request.extensions().get::<Session>().cloned();
        let request = request.into_inner();
        let account = match (request.request.as_str(), &caller) {
            ("", Some(session)) => session.account.clone(),
            ("", None) => return Err(sign_in_first()),
            (proven, _) => self.proven(proven)?.0,
        };
        for_people(&account)?;
        let refused = || Status::permission_denied("the change is not signed by the account");
        let (public, keys) = keys_from_pb(request.keys, request.locked_key, request.sealed_profile)?;
        let (change, signer) = KeyChange::verify(&request.change).map_err(|_| refused())?;
        let next = identity(&public, &keys, account.number + 1)?;
        if change.id != account.id || change.account != next.account || Some(change.phrase) != next.phrase {
            return Err(refused());
        }
        if change.number != next.number {
            return Err(Status::aborted("the account's keys changed meanwhile; try again"));
        }
        let old = AccountPublic::from_slice(&account.keys.account).map_err(internal)?;
        let mut control = self.server.control();
        let phrases = control.phrases(&account.id).map_err(internal)?;
        let by_phrase = match signer {
            Signer::Phrase(print) => {
                let known = phrases.iter().position(|phrase| phrase == print.as_bytes()).ok_or_else(refused)?;
                known == 0
            }
            // Whoever Holds a Lost Device Has This Key Too, So It Counts Only From a Signed-In Device
            // and Can Be Undone.
            Signer::Account(print) if request.request.is_empty() && print == old.fingerprint() => false,
            Signer::Account(_) => return Err(refused()),
        };
        let reseal = match public == old {
            true => None,
            false => {
                let known = control.devices(&account.id).map_err(internal)?;
                let devices = request
                    .devices
                    .into_iter()
                    .map(|copy| {
                        let device = known.iter().find(|device| device.id == copy.id);
                        let device = device.ok_or_else(|| Status::aborted("one of the devices was signed out meanwhile; try again"))?;
                        check_enrollment(&public, &device.id, &device.signing, &device.exchange, &copy.enrollment)?;
                        Ok(control::DeviceCopy {
                            id: copy.id,
                            name: sealed(&copy.sealed_name, MAX_NAME, "device name")?,
                            sealed_key: sealed(&copy.sealed_key, MAX_SEALED, "account key")?,
                            enrollment: copy.enrollment,
                        })
                    })
                    .collect::<Result<_, Status>>()?;
                let graph_keys = own_graph_keys(&account.id, request.graph_keys)?;
                let pins = request.pins.into_iter().map(|pin| Ok((pin.graph, sealed(&pin.sealed, MAX_SEALED, "pin")?)));
                let pins = pins.collect::<Result<_, Status>>()?;
                Some(control::Reseal { devices, graph_keys, pins })
            }
        };
        let token = secret::token();
        let hash = secret::hash(&token);
        let device = match request.request.is_empty() {
            true => None,
            false => Some(device_from_pb(request.device, &public)?),
        };
        let applied = control::KeyChange {
            number: account.number + 1,
            signed: request.change,
            keys,
            reseal,
            by_phrase,
        };
        if !control.change_keys(&account.id, &applied, device.as_ref().map(|device| (device, hash.as_str()))).map_err(taken)? {
            return Err(Status::aborted("the account's keys changed meanwhile; try again"));
        }
        if !request.request.is_empty() {
            control.end_sign_in(&secret::hash(&request.request)).map_err(internal)?;
        }
        let who = caller.map(|session| session.device.id).or_else(|| device.as_ref().map(|device| device.id.clone()));
        let how = if by_phrase { "with the Recovery Phrase" } else { "without the Recovery Phrase" };
        control.audit(Some(&account.id), who.as_deref(), "account.keys", how).map_err(internal)?;
        drop(control);
        self.server.access_changed();
        Ok(Response::new(pb::ChangeKeysResponse {
            signed_in: device.map(|_| self.signed_in(&account.id, token)).transpose()?,
        }))
    }

    async fn get_plan(&self, request: Request<pb::GetPlanRequest>) -> Result<Response<pb::GetPlanResponse>, Status> {
        let session = person(&request)?;
        let account = &session.account.id;
        if let Some(logins) = self.server.logins().filter(|_| request.get_ref().refresh) {
            match self.server.renew_login(logins, account).await {
                Ok(()) | Err(login::Error::Ended) => {}
                Err(error) => return Err(login_failed(error)),
            }
        }
        let quota = self.server.quota();
        let allowance = quota.allowance(account).map_err(internal)?;
        let (login, graphs) = {
            let control = self.server.control();
            (control.login_of(account).map_err(internal)?, control.owned_graphs(account).map_err(internal)?)
        };
        let over = allowance.limits.writable(&graphs).len() < graphs.len();
        Ok(Response::new(pb::GetPlanResponse {
            label: allowance.plan,
            used: self.server.used(account).map_err(internal)?,
            storage: allowance.limits.storage,
            graphs: allowance.limits.graphs,
            people: allowance.limits.people,
            deleted_at: allowance.kept_until.filter(|_| over).unwrap_or(0),
            url: self.server.config().provider.as_ref().and_then(|provider| provider.plans_url.clone()).unwrap_or_default(),
            login_again: login.is_some_and(|login| login.lapsed),
        }))
    }

    async fn set_profile(&self, request: Request<pb::SetProfileRequest>) -> Result<Response<pb::SetProfileResponse>, Status> {
        let session = person(&request)?;
        let profile = sealed(&request.into_inner().sealed_profile, MAX_NAME, "profile")?;
        self.server.control().set_profile(&session.account.id, &profile).map_err(internal)?;
        Ok(Response::new(pb::SetProfileResponse {}))
    }

    async fn delete_account(&self, request: Request<pb::DeleteAccountRequest>) -> Result<Response<pb::DeleteAccountResponse>, Status> {
        let caller = request.extensions().get::<Session>().cloned();
        let request = request.into_inner().request;
        let account = match (request.as_str(), caller) {
            ("", Some(session)) => session.account,
            ("", None) => return Err(sign_in_first()),
            (proven, _) => self.proven(proven)?.0,
        };
        for_people(&account)?;
        if self.server.is_owner(&account.id).map_err(internal)? {
            return Err(Status::failed_precondition("this account owns the server, so it cannot be deleted"));
        }
        if !request.is_empty() {
            let server = self.server.clone();
            tokio::task::spawn_blocking(move || server.delete_account(&account.id)).await.map_err(internal)?.map_err(internal)?;
            return Ok(Response::new(pb::DeleteAccountResponse { deleted_at: 0 }));
        }
        let deleted_at = now() + DELETE_AFTER;
        let mut control = self.server.control();
        control.set_delete_at(&account.id, Some(deleted_at)).map_err(internal)?;
        control.audit(Some(&account.id), None, "account.delete", "in 30 days").map_err(internal)?;
        Ok(Response::new(pb::DeleteAccountResponse { deleted_at }))
    }

    async fn restore_account(&self, request: Request<pb::RestoreAccountRequest>) -> Result<Response<pb::RestoreAccountResponse>, Status> {
        let session = person(&request)?;
        let mut control = self.server.control();
        control.set_delete_at(&session.account.id, None).map_err(internal)?;
        control.take_back_login(&session.account.id).map_err(internal)?;
        control.audit(Some(&session.account.id), Some(&session.device.id), "account.restore", "").map_err(internal)?;
        Ok(Response::new(pb::RestoreAccountResponse {}))
    }

    async fn create_invite(&self, request: Request<pb::CreateInviteRequest>) -> Result<Response<pb::CreateInviteResponse>, Status> {
        let session = person(&request)?;
        if !session.account.operator || self.server.is_in_an_app() {
            return Err(Status::permission_denied("only an operator can invite people"));
        }
        let (code, expires_at) = self.server.mint_code(CodeKind::Invite, request.into_inner().operator, INVITE_LIFE).map_err(internal)?;
        self.server.control().audit(Some(&session.account.id), Some(&session.device.id), "code.invite", "").map_err(internal)?;
        Ok(Response::new(pb::CreateInviteResponse { code, expires_at }))
    }

    async fn set_operator(&self, request: Request<pb::SetOperatorRequest>) -> Result<Response<pb::SetOperatorResponse>, Status> {
        let session = person(&request)?;
        let request = request.into_inner();
        self.server.set_operator(&session.account.id, &request.account, request.operator).map_err(|error| match error {
            Error::Invalid(reason) => Status::permission_denied(reason),
            Error::NotFound => Status::not_found("no such account"),
            error => internal(error),
        })?;
        Ok(Response::new(pb::SetOperatorResponse {}))
    }

    async fn get_storage(&self, request: Request<pb::GetStorageRequest>) -> Result<Response<pb::GetStorageResponse>, Status> {
        if !person(&request)?.account.operator {
            return Err(Status::permission_denied("only an operator can see what takes up space on the server"));
        }
        let server = self.server.clone();
        let usage = tokio::task::spawn_blocking(move || server.usage()).await.map_err(internal)?;
        Ok(Response::new(pb::GetStorageResponse {
            graphs: usage.graphs,
            removed: usage.removed,
            old: usage.old,
            backups: usage.backups,
            other: usage.other,
        }))
    }

    async fn list_devices(&self, request: Request<pb::ListDevicesRequest>) -> Result<Response<pb::ListDevicesResponse>, Status> {
        let session = session(&request)?;
        let devices = self.server.control().devices(&session.account.id).map_err(internal)?;
        Ok(Response::new(pb::ListDevicesResponse {
            devices: devices.into_iter().map(|device| device_to_pb(device, &session.device.id)).collect(),
        }))
    }

    async fn revoke_device(&self, request: Request<pb::RevokeDeviceRequest>) -> Result<Response<pb::RevokeDeviceResponse>, Status> {
        let session = session(&request)?;
        let id = request.into_inner().id;
        let mut control = self.server.control();
        if !control.revoke_device(&session.account.id, &id).map_err(internal)? {
            return Err(Status::not_found("no such device on your account"));
        }
        control.audit(Some(&session.account.id), Some(&session.device.id), "device.revoke", &id).map_err(internal)?;
        drop(control);
        self.server.access_changed();
        Ok(Response::new(pb::RevokeDeviceResponse {}))
    }

    async fn list_graphs(&self, request: Request<pb::ListGraphsRequest>) -> Result<Response<pb::ListGraphsResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let after = cursor(&request.page_token)?;
        let limit = match request.page_size {
            0 => DEFAULT_PAGE,
            asked => usize::try_from(asked).unwrap_or(MAX_PAGE).min(MAX_PAGE),
        };
        let control = self.server.control();
        let after = after.as_ref().map(|(created_at, id)| (*created_at, id.as_str()));
        let mut graphs = control.graphs(&session.account.id, after, limit + 1).map_err(internal)?;
        let more = graphs.len() > limit;
        graphs.truncate(limit);
        let next_page_token = match graphs.last() {
            Some((last, _)) if more => format!("{}.{}", last.created_at, last.id),
            _ => String::new(),
        };
        let graphs =
            graphs.iter().map(|(graph, role)| self.graph_to_pb(&control, &session.account, graph, *role)).collect::<Result<_, _>>()?;
        Ok(Response::new(pb::ListGraphsResponse { graphs, next_page_token }))
    }

    async fn get_graph(&self, request: Request<pb::GetGraphRequest>) -> Result<Response<pb::GetGraphResponse>, Status> {
        let session = session(&request)?;
        let id = request.into_inner().graph;
        let control = self.server.control();
        let role = member_role(&control, &id, &session.account.id)?;
        let graph = control.graph(&id).map_err(internal)?.ok_or_else(not_yours)?;
        let holder = |member: Option<&control::Member>, account: &str| -> Result<pb::Holder, Status> {
            let found = control.account(account).map_err(internal)?.ok_or_else(gone)?;
            Ok(pb::Holder {
                keys: Some(keys_to_pb(&found.keys)),
                changes: control.key_changes(account).map_err(internal)?,
                join: member.and_then(|member| {
                    member.joined.as_ref().map(|joined| pb::Join {
                        graph: id.clone(),
                        link: joined.link.clone(),
                        signature: joined.signature.clone(),
                        sealed_name: joined.name.clone(),
                        joined_at: member.added_at,
                        link_key: joined.public.clone(),
                    })
                }),
                operator: found.operator,
                operator_locked: control.is_admin(account),
                link: member.and_then(|member| member.link.clone()).unwrap_or_default(),
                last_used_at: member.filter(|_| found.machine).and_then(|member| member.last_used_at).unwrap_or(0),
                account: found.id,
            })
        };
        let owner = holder(None, &graph.owner)?;
        let (mut members, mut links) = (Vec::new(), Vec::new());
        if role == Role::Owner {
            for member in control.members(&id).map_err(internal)? {
                members.push(holder(Some(&member), &member.account)?);
            }
            links = control
                .links(&id)
                .map_err(internal)?
                .into_iter()
                .map(|link| pb::Link {
                    id: link.id,
                    public_key: link.public,
                    uses_left: link.uses_left,
                    created_at: link.created_at,
                })
                .collect();
        }
        Ok(Response::new(pb::GetGraphResponse {
            graph: Some(self.graph_to_pb(&control, &session.account, &graph, role)?),
            signed_list: graph.list,
            owner: Some(owner),
            members,
            links,
        }))
    }

    async fn create_graph(&self, request: Request<pb::CreateGraphRequest>) -> Result<Response<pb::CreateGraphResponse>, Status> {
        let session = person(&request)?;
        let update = request.into_inner().graph.ok_or_else(|| Status::invalid_argument("the graph is missing"))?;
        let id = NodeId::parse(&update.graph).ok_or_else(|| Status::invalid_argument("the graph id is not valid"))?;
        let change = change_from_pb(&session.account, update)?;
        if change.list.is_none() || change.name.is_none() {
            return Err(Status::invalid_argument("a new graph needs a name and a member list"));
        }
        self.server.quota().graph_room(&session.account.id)?;
        let server = self.server.clone();
        tokio::task::spawn_blocking(move || server.create_graph(&session.account, id, change)).await.map_err(internal)?.map_err(
            |error| match error {
                Error::Invalid(message) => Status::already_exists(message),
                error => owned(error),
            },
        )?;
        Ok(Response::new(pb::CreateGraphResponse {}))
    }

    async fn update_graphs(&self, request: Request<pb::UpdateGraphsRequest>) -> Result<Response<pb::UpdateGraphsResponse>, Status> {
        let session = person(&request)?;
        let changes = request
            .into_inner()
            .graphs
            .into_iter()
            .map(|update| change_from_pb(&session.account, update))
            .collect::<Result<Vec<_>, _>>()?;
        self.uncontested(&session.account.id)?;
        self.server.change_graphs(&session.account.id, &changes).map_err(owned)?;
        Ok(Response::new(pb::UpdateGraphsResponse {}))
    }

    async fn delete_graph(&self, request: Request<pb::DeleteGraphRequest>) -> Result<Response<pb::DeleteGraphResponse>, Status> {
        let session = person(&request)?;
        let id = request.into_inner().id;
        self.uncontested(&session.account.id)?;
        let server = self.server.clone();
        let deleted = tokio::task::spawn_blocking(move || server.delete_graph(&session.account.id, &id))
            .await
            .map_err(internal)?
            .map_err(internal)?;
        match deleted {
            true => Ok(Response::new(pb::DeleteGraphResponse {})),
            false => Err(owned(Error::NotFound)),
        }
    }

    async fn join_graph(&self, request: Request<pb::JoinGraphRequest>) -> Result<Response<pb::JoinGraphResponse>, Status> {
        let session = person(&request)?;
        let request = request.into_inner();
        let join = request.join.ok_or_else(|| Status::invalid_argument("the link's signature is missing"))?;
        let account = &session.account;
        let public = AccountPublic::from_slice(&account.keys.account).map_err(internal)?;
        let joined = self.check_join(&request.code, &join, &account.id, &identity(&public, &account.keys, account.number)?)?;
        self.join(&account.id, Some(&session.device.id), &joined)?;
        Ok(Response::new(pb::JoinGraphResponse {}))
    }

    async fn get_graph_keys(&self, request: Request<pb::GetGraphKeysRequest>) -> Result<Response<pb::GetGraphKeysResponse>, Status> {
        let session = session(&request)?;
        let graph = request.into_inner().graph;
        let control = self.server.control();
        member_role(&control, &graph, &session.account.id)?;
        let keys = control.graph_keys(&graph, &session.account.id, session.account.number).map_err(internal)?;
        Ok(Response::new(pb::GetGraphKeysResponse { keys: graph_keys_to_pb(keys) }))
    }

    async fn put_graph_keys(&self, request: Request<pb::PutGraphKeysRequest>) -> Result<Response<pb::PutGraphKeysResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let keys = own_graph_keys(&session.account.id, request.keys)?;
        if keys.iter().any(|key| key.graph != request.graph) {
            return Err(Status::invalid_argument("a key is of another graph"));
        }
        let mut control = self.server.control();
        member_role(&control, &request.graph, &session.account.id)?;
        control.put_graph_keys(session.account.number, &keys).map_err(internal)?;
        if !request.sealed_pin.is_empty() {
            let pin = sealed(&request.sealed_pin, MAX_SEALED, "pin")?;
            control.put_pin(&request.graph, &session.account.id, session.account.number, &pin).map_err(internal)?;
        }
        Ok(Response::new(pb::PutGraphKeysResponse {}))
    }
}

/* === Private Functions === */

/// Signs in the machine whose account key signed `request`; there is no phrase to open anything with.
fn prove_machine(control: &mut Control, hash: &str, request: &pb::ProveSignInRequest) -> Result<pb::ProveSignInResponse, Status> {
    let unknown = || Status::permission_denied("this token was removed, or its time is over");
    let found = control.account(&request.machine).map_err(internal)?;
    let account = found.filter(|account| account.machine && !account.disabled).ok_or_else(unknown)?;
    AccountPublic::from_slice(&account.keys.account)
        .map_err(internal)?
        .verify(Purpose::SignIn, &proof(&request.request, &request.address), &signature(&request.signature)?)
        .map_err(|_| unknown())?;
    // Its Time May Be Over Before the Account Is Tidied Away.
    if control.graphs(&account.id, None, 1).map_err(internal)?.is_empty() {
        return Err(unknown());
    }
    if !control.prove_sign_in(hash, &account.id, account.number).map_err(internal)? {
        return Err(waits_no_more());
    }
    Ok(pb::ProveSignInResponse {
        keys: Some(keys_to_pb(&account.keys)),
        account: account.id,
        ..pb::ProveSignInResponse::default()
    })
}

/// Reads a change of a graph's member list, checking that `owner` signed it and that it is about the
/// links whose keys it brings.
fn change_from_pb(owner: &control::Account, update: pb::GraphUpdate) -> Result<control::Change, Status> {
    let list = match update.signed_list.is_empty() {
        true => None,
        false => {
            let public = AccountPublic::from_slice(&owner.keys.account).map_err(internal)?;
            let refused = || Status::permission_denied("the member list is not signed by the graph's owner");
            let list = MemberList::open(&update.signed_list, &update.graph, &public.fingerprint()).map_err(|_| refused())?;
            if list.owner != owner.id || list.members.iter().any(|member| member.account == owner.id) {
                return Err(refused());
            }
            for link in &update.links {
                let public = AccountPublic::from_slice(&link.public_key).map_err(|_| Status::invalid_argument("malformed link key"))?;
                if list.link(&link.id).is_none_or(|listed| listed.key != public.fingerprint()) {
                    return Err(Status::invalid_argument("the member list does not name this link"));
                }
            }
            for machine in &update.machines {
                check_id(&machine.account)?;
                let public =
                    AccountPublic::from_slice(&machine.public_key).map_err(|_| Status::invalid_argument("malformed machine key"))?;
                let listed = list.member(&machine.account).filter(|member| member.keys == Identity::new(&public, None));
                if listed.is_none_or(|member| member.kind != members::Kind::Machine || member.expires_at.is_none()) {
                    return Err(Status::invalid_argument("the member list does not name this machine, or gives it no end"));
                }
            }
            Some(listed(list, update.signed_list))
        }
    };
    let name = match update.sealed_name.is_empty() {
        true => None,
        false => Some(sealed(&update.sealed_name, MAX_NAME, "name")?),
    };
    Ok(control::Change {
        graph: update.graph,
        list,
        name,
        keys: update.keys.into_iter().map(graph_key_from_pb).collect::<Result<_, _>>()?,
        links: update.links.into_iter().map(|link| control::NewLink { id: link.id, public: link.public_key }).collect(),
        machines: update
            .machines
            .into_iter()
            .map(|machine| {
                Ok(control::NewMachine {
                    account: machine.account,
                    public: machine.public_key,
                    pin: sealed(&machine.sealed_pin, MAX_SEALED, "pin")?,
                })
            })
            .collect::<Result<_, Status>>()?,
        removed: update.removed,
    })
}

fn listed(list: MemberList, signed: Vec<u8>) -> control::ListedGraph {
    let role = |role: members::Role| match role {
        members::Role::Viewer => Role::Viewer,
        members::Role::Editor => Role::Editor,
    };
    let time = |at: u64| i64::try_from(at).unwrap_or(i64::MAX);
    control::ListedGraph {
        signed,
        version: time(list.version),
        epoch: list.epoch(),
        members: list
            .members
            .into_iter()
            .map(|member| control::ListedMember {
                account: member.account,
                role: role(member.role),
                expires_at: member.expires_at.map(time),
            })
            .collect(),
        links: list
            .links
            .into_iter()
            .map(|link| control::ListedLink {
                id: link.id,
                role: role(link.role),
                expires_at: time(link.expires_at),
                uses: link.uses,
            })
            .collect(),
    }
}

/// An account's public keys, checked for their form, with what is stored beside them.
fn keys_from_pb(keys: Option<pb::AccountKeys>, locked: Vec<u8>, profile: Vec<u8>) -> Result<(AccountPublic, control::Keys), Status> {
    let malformed = |_| Status::invalid_argument("malformed account keys");
    let keys = keys.ok_or_else(|| Status::invalid_argument("the account's keys are missing"))?;
    let public = AccountPublic::from_slice(&keys.account).map_err(malformed)?;
    let phrase = match keys.phrase.is_empty() {
        true => None,
        false => Some(control::Phrase {
            print: HybridPublic::from_slice(&keys.phrase).map_err(malformed)?.fingerprint().as_bytes().to_vec(),
            public: keys.phrase,
            locked: sealed(&locked, MAX_SEALED, "account key")?,
        }),
    };
    Ok((
        public,
        control::Keys {
            account: keys.account,
            phrase,
            profile: sealed(&profile, MAX_NAME, "profile")?,
        },
    ))
}

fn keys_to_pb(keys: &control::Keys) -> pb::AccountKeys {
    pb::AccountKeys {
        account: keys.account.clone(),
        phrase: keys.phrase.as_ref().map(|phrase| phrase.public.clone()).unwrap_or_default(),
    }
}

/// An account's keys as links and member lists name them.
fn identity(public: &AccountPublic, keys: &control::Keys, number: i64) -> Result<Identity, Status> {
    Ok(Identity {
        number: u64::try_from(number).unwrap_or(0),
        account: public.fingerprint(),
        phrase: keys.phrase.as_ref().map(|phrase| Fingerprint::from_slice(&phrase.print)).transpose().map_err(internal)?,
        unconfirmed: None,
    })
}

/// The device a request signs in, once the account key vouches for it.
fn device_from_pb(device: Option<pb::NewDevice>, account: &AccountPublic) -> Result<control::NewDevice, Status> {
    let device = device.ok_or_else(|| Status::invalid_argument("the device is missing"))?;
    check_id(&device.id)?;
    check_enrollment(account, &device.id, &device.signing_key, &device.exchange_key, &device.enrollment)?;
    Ok(control::NewDevice {
        id: device.id,
        name: sealed(&device.sealed_name, MAX_NAME, "device name")?,
        signing: device.signing_key,
        exchange: device.exchange_key,
        enrollment: device.enrollment,
    })
}

fn device_to_pb(device: control::Device, current: &str) -> pb::Device {
    pb::Device {
        current: device.id == current,
        id: device.id,
        sealed_name: device.name,
        created_at: device.created_at,
        last_used_at: device.last_used_at,
        signing_key: device.signing,
        exchange_key: device.exchange,
        enrollment: device.enrollment,
    }
}

fn check_enrollment(account: &AccountPublic, id: &str, signing: &[u8], exchange: &[u8], signed: &[u8]) -> Result<(), Status> {
    let malformed = || Status::invalid_argument("malformed device keys");
    let signing = DevicePublic(signing.try_into().map_err(|_| malformed())?);
    let exchange = ExchangePublic::from_slice(exchange).map_err(|_| malformed())?;
    account
        .verify(Purpose::Enrollment, &enrollment(id, &signing, &exchange), &signature(signed)?)
        .map_err(|_| Status::permission_denied("the account key did not sign this device"))
}

/// Copies of graph keys an account sealed to itself.
fn own_graph_keys(account: &str, keys: Vec<pb::GraphKey>) -> Result<Vec<control::GraphKey>, Status> {
    let keys = keys.into_iter().map(graph_key_from_pb).collect::<Result<Vec<_>, _>>()?;
    match keys.iter().all(|key| key.holder == account) {
        true => Ok(keys),
        false => Err(Status::permission_denied("only a graph's owner seals its keys to others")),
    }
}

fn graph_key_from_pb(key: pb::GraphKey) -> Result<control::GraphKey, Status> {
    Ok(control::GraphKey {
        graph: key.graph,
        holder: key.holder,
        epoch: key.epoch,
        sealed: sealed(&key.sealed_key, MAX_SEALED, "graph key")?,
    })
}

fn graph_keys_to_pb(keys: Vec<control::GraphKey>) -> Vec<pb::GraphKey> {
    keys.into_iter()
        .map(|key| pb::GraphKey {
            graph: key.graph,
            holder: key.holder,
            epoch: key.epoch,
            sealed_key: key.sealed,
        })
        .collect()
}

fn role_to_pb(role: Role) -> pb::Role {
    match role {
        Role::Viewer => pb::Role::Viewer,
        Role::Editor => pb::Role::Editor,
        Role::Owner => pb::Role::Owner,
    }
}

/// Bytes a device sealed: present, and no longer than `most`.
fn sealed(bytes: &[u8], most: usize, what: &str) -> Result<Vec<u8>, Status> {
    match bytes.len() {
        0 => Err(Status::invalid_argument(format!("the {what} is missing"))),
        length if length > most => Err(Status::invalid_argument(format!("the {what} is too long"))),
        _ => Ok(bytes.to_vec()),
    }
}

fn signature(bytes: &[u8]) -> Result<HybridSignature, Status> {
    HybridSignature::from_slice(bytes).map_err(|_| Status::invalid_argument("malformed signature"))
}

/// Accounts and devices pick their own random ids, so that they can sign them in the first call.
fn check_id(id: &str) -> Result<(), Status> {
    match id.len() == 32 && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) {
        true => Ok(()),
        false => Err(Status::invalid_argument("an id is 32 hexadecimal digits")),
    }
}

/// The caller's role on a live graph; not found when they have none, so outsiders cannot tell
/// which graphs exist.
fn member_role(control: &Control, graph: &str, account: &str) -> Result<Role, Status> {
    control.role(graph, account).map_err(internal)?.ok_or_else(not_yours)
}

/// The creation time and id a page token carries; `None` for the first page.
fn cursor(token: &str) -> Result<Option<(i64, String)>, Status> {
    if token.is_empty() {
        return Ok(None);
    }
    let parsed = token.split_once('.').and_then(|(created_at, id)| Some((created_at.parse().ok()?, id.to_owned())));
    parsed.map(Some).ok_or_else(|| Status::invalid_argument("the page token is not valid"))
}

fn session<T>(request: &Request<T>) -> Result<Session, Status> {
    request.extensions().get::<Session>().cloned().ok_or_else(sign_in_first)
}

/// The session of a person's device: a machine only opens its one graph.
fn person<T>(request: &Request<T>) -> Result<Session, Status> {
    let session = session(request)?;
    for_people(&session.account)?;
    Ok(session)
}

fn for_people(account: &control::Account) -> Result<(), Status> {
    match account.machine {
        true => Err(Status::permission_denied("a machine's token opens its graph and nothing else")),
        false => Ok(()),
    }
}

fn login_failed(error: login::Error) -> Status {
    match error {
        login::Error::Ended | login::Error::Expired => Status::permission_denied(error.to_string()),
        login::Error::Busy => Status::resource_exhausted(error.to_string()),
        login::Error::Provider(_) => {
            tracing::warn!(%error, "a login failed");
            Status::unavailable("The login service does not answer. Try again in a few minutes, or ask whoever runs this server.")
        }
    }
}

fn sign_in_first() -> Status {
    Status::unauthenticated("sign in first")
}

fn waits_no_more() -> Status {
    Status::not_found("this sign-in expired or was used; start again")
}

fn gone() -> Status {
    Status::permission_denied("the account is disabled or deleted")
}

fn not_yours() -> Status {
    Status::not_found("no such graph of yours")
}

/// A sharing call's error: not found when the caller owns no such graph.
fn owned(error: Error) -> Status {
    match error {
        Error::NotFound => Status::not_found("you own no such graph"),
        Error::Invalid(message) => Status::invalid_argument(message),
        error @ Error::Stale => Status::aborted(error.to_string()),
        error => internal(error),
    }
}

/// An id, key or phrase that another account or device has already.
fn taken(error: kastalia_storage::Error) -> Status {
    match error {
        kastalia_storage::Error::Sqlite(rusqlite::Error::SqliteFailure(failure, _))
            if failure.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            Status::already_exists("the account, device or Recovery Phrase is known here already")
        }
        error => internal(error),
    }
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

fn internal(error: impl std::fmt::Display) -> Status {
    tracing::error!(%error, "account service error");
    Status::internal(error.to_string())
}

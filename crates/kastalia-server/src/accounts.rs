/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The account service: signing devices in with one-time codes or with a code a signed-in device
// approves, and an account's devices, codes and graphs.

/* === Imports === */

// Standard Library Imports
use std::time::Duration;

// Third Party Imports
use kastalia_protocol::server::v1::{self as pb, account_service_server::AccountService};
use tonic::{Request, Response, Status};

// Local Imports
use crate::secret;
use crate::server::{Error, Server, Session, clean_name, now};
use kastalia_domain::NodeId;
use kastalia_storage::Role;
use kastalia_storage::control::{self, CodeKind, SignIn};

/* === Constants === */

/// The version of the account and sync services this server speaks.
const PROTOCOL: u32 = 1;

/// How long a pairing code works.
const PAIRING_LIFE: Duration = Duration::from_secs(10 * 60);

/// How long an invite works, and a share code unless its maker asks otherwise.
const INVITE_LIFE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The longest a share code can work, in days.
const MAX_SHARE_DAYS: u32 = 365;

/// How long a device may wait for its sign-in to be approved, and how often it asks.
const SIGN_IN_LIFE: Duration = Duration::from_secs(10 * 60);
const SIGN_IN_INTERVAL: Duration = Duration::from_secs(3);

/// How many rows a list call returns when it names no page size, and at most.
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

    fn signed_in(&self, account: &str, device_name: &str) -> Result<pb::SignedIn, Status> {
        let found = self.server.control().account(account).map_err(internal)?;
        let account = found.filter(|account| !account.disabled).ok_or_else(|| Status::permission_denied("the account is disabled"))?;
        let (device, token) = self.server.sign_in_device(&account.id, device_name).map_err(internal)?;
        Ok(pb::SignedIn {
            token,
            account: Some(account_to_pb(&account)),
            device: device.id,
        })
    }

    /// Creates the account a code grants, named `name`.
    fn create_account(&self, name: &str, operator: bool, kind: &str, device_name: &str) -> Result<String, Status> {
        let id = uuid::Uuid::now_v7().simple().to_string();
        let name = clean_name(name, if operator { "Owner" } else { "Member" });
        let mut control = self.server.control();
        control.create_account(&id, &name, "", operator).map_err(internal)?;
        control.audit(Some(&id), None, "account.create", &format!("{name} via {kind} code from {device_name}")).map_err(internal)?;
        Ok(id)
    }

    /// Puts the caller, or a new account when nobody is signed in, on the graph a share code
    /// names. Signs a new account's device in; a signed-in caller keeps its token.
    fn redeem_share(
        &self, session: Option<Session>, graph: &str, role: Role, request: &pb::RedeemCodeRequest,
    ) -> Result<Option<pb::SignedIn>, Status> {
        let account = match &session {
            Some(session) => session.account.id.clone(),
            None => self.create_account(&request.name, false, "share", &request.device_name)?,
        };
        let mut control = self.server.control();
        let role = control.add_member(graph, &account, role).map_err(internal)?;
        control
            .audit(Some(&account), session.as_ref().map(|session| session.device.id.as_str()), "graph.join", &format!("{graph} as {role}"))
            .map_err(internal)?;
        drop(control);
        match session {
            Some(_) => Ok(None),
            None => self.signed_in(&account, &request.device_name).map(Some),
        }
    }

    /// The caller's graph `id`, when the caller owns it.
    fn owned(&self, session: &Session, id: &str) -> Result<control::GraphRecord, Status> {
        let record = self.server.control().graph(id).map_err(internal)?;
        record.filter(|record| record.owner == session.account.id).ok_or_else(|| Status::not_found("you own no such graph"))
    }
}

#[tonic::async_trait]
impl AccountService for Accounts {
    async fn get_server_info(&self, _: Request<pb::GetServerInfoRequest>) -> Result<Response<pb::GetServerInfoResponse>, Status> {
        Ok(Response::new(pb::GetServerInfoResponse {
            name: self.server.config().name.clone(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            protocol: PROTOCOL,
            sign_in: vec!["code".into(), "device".into()],
        }))
    }

    async fn redeem_code(&self, request: Request<pb::RedeemCodeRequest>) -> Result<Response<pb::RedeemCodeResponse>, Status> {
        let caller = request.extensions().get::<Session>().cloned();
        let request = request.into_inner();
        let hash = secret::hash_code(&request.code);
        let grant = self.server.control().take_code(&hash).map_err(internal)?;
        let Some(grant) = grant else {
            let share = self.server.control().take_share(&hash).map_err(internal)?;
            let (graph, role) =
                share.ok_or_else(|| Status::permission_denied("the code is not valid; it may have expired or been used"))?;
            let signed_in = self.redeem_share(caller, &graph, role, &request)?;
            return Ok(Response::new(pb::RedeemCodeResponse { signed_in }));
        };
        let account = match (&grant.kind, &grant.account) {
            (CodeKind::Pairing, Some(account)) => account.clone(),
            (CodeKind::Pairing, None) => return Err(Status::permission_denied("the code names no account")),
            (CodeKind::Setup | CodeKind::Invite, _) => {
                let name = if request.name.trim().is_empty() { &grant.name } else { &request.name };
                self.create_account(name, grant.operator, grant.kind.as_str(), &request.device_name)?
            }
        };
        let signed_in = self.signed_in(&account, &request.device_name)?;
        Ok(Response::new(pb::RedeemCodeResponse { signed_in: Some(signed_in) }))
    }

    async fn begin_sign_in(&self, request: Request<pb::BeginSignInRequest>) -> Result<Response<pb::BeginSignInResponse>, Status> {
        let device_name = clean_name(&request.into_inner().device_name, "Device");
        let (request, user_code) = (secret::token(), secret::code(2));
        let expires_at = now() + i64::try_from(SIGN_IN_LIFE.as_millis()).unwrap_or(i64::MAX);
        self.server
            .control()
            .begin_sign_in(&secret::hash(&request), &secret::normalize_code(&user_code), &device_name, expires_at)
            .map_err(internal)?;
        Ok(Response::new(pb::BeginSignInResponse {
            request,
            user_code,
            expires_in: u32::try_from(SIGN_IN_LIFE.as_secs()).unwrap_or(u32::MAX),
            interval: u32::try_from(SIGN_IN_INTERVAL.as_secs()).unwrap_or(u32::MAX),
        }))
    }

    async fn complete_sign_in(&self, request: Request<pb::CompleteSignInRequest>) -> Result<Response<pb::CompleteSignInResponse>, Status> {
        let found = self.server.control().complete_sign_in(&secret::hash(&request.into_inner().request)).map_err(internal)?;
        let (state, signed_in) = match found {
            SignIn::Pending => (pb::SignInState::Pending, None),
            SignIn::Denied => (pb::SignInState::Denied, None),
            SignIn::Expired => (pb::SignInState::Expired, None),
            SignIn::Approved { account, device_name } => (pb::SignInState::Approved, Some(self.signed_in(&account, &device_name)?)),
        };
        Ok(Response::new(pb::CompleteSignInResponse { state: state as i32, signed_in }))
    }

    async fn approve_sign_in(&self, request: Request<pb::ApproveSignInRequest>) -> Result<Response<pb::ApproveSignInResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let mut control = self.server.control();
        let decided =
            control.decide_sign_in(&secret::normalize_code(&request.user_code), &session.account.id, request.approve).map_err(internal)?;
        let device_name = decided.ok_or_else(|| Status::not_found("no device is waiting with this code"))?;
        let action = if request.approve { "device.approve" } else { "device.deny" };
        control.audit(Some(&session.account.id), Some(&session.device.id), action, &device_name).map_err(internal)?;
        Ok(Response::new(pb::ApproveSignInResponse { device_name }))
    }

    async fn who_am_i(&self, request: Request<pb::WhoAmIRequest>) -> Result<Response<pb::WhoAmIResponse>, Status> {
        let session = session(&request)?;
        Ok(Response::new(pb::WhoAmIResponse {
            account: Some(account_to_pb(&session.account)),
            device: session.device.id,
        }))
    }

    async fn create_pairing_code(
        &self, request: Request<pb::CreatePairingCodeRequest>,
    ) -> Result<Response<pb::CreatePairingCodeResponse>, Status> {
        let session = session(&request)?;
        let (code, expires_at) =
            self.server.mint_code(CodeKind::Pairing, Some(&session.account.id), "", false, PAIRING_LIFE).map_err(internal)?;
        self.server.control().audit(Some(&session.account.id), Some(&session.device.id), "code.pairing", "").map_err(internal)?;
        Ok(Response::new(pb::CreatePairingCodeResponse {
            code: Some(pb::Code { code, expires_at }),
        }))
    }

    async fn create_invite(&self, request: Request<pb::CreateInviteRequest>) -> Result<Response<pb::CreateInviteResponse>, Status> {
        let session = session(&request)?;
        if !session.account.operator {
            return Err(Status::permission_denied("only an operator can invite people"));
        }
        let request = request.into_inner();
        let (code, expires_at) =
            self.server.mint_code(CodeKind::Invite, None, &request.name, request.operator, INVITE_LIFE).map_err(internal)?;
        self.server.control().audit(Some(&session.account.id), Some(&session.device.id), "code.invite", &request.name).map_err(internal)?;
        Ok(Response::new(pb::CreateInviteResponse {
            code: Some(pb::Code { code, expires_at }),
        }))
    }

    async fn list_devices(&self, request: Request<pb::ListDevicesRequest>) -> Result<Response<pb::ListDevicesResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let after = cursor(&request.page_token)?;
        let after = match &after {
            Some((created_at, id)) => Some((created_at.parse().map_err(|_| bad_token())?, id.as_str())),
            None => None,
        };
        let limit = page_size(request.page_size);
        let mut devices = self.server.control().devices(&session.account.id, after, limit + 1).map_err(internal)?;
        let next_page_token = next_page(&mut devices, limit, |device| (device.created_at.to_string(), device.id.clone()));
        let devices = devices
            .into_iter()
            .map(|device| pb::Device {
                current: device.id == session.device.id,
                id: device.id,
                name: device.name,
                created_at: device.created_at,
                last_used_at: device.last_used_at,
            })
            .collect();
        Ok(Response::new(pb::ListDevicesResponse { devices, next_page_token }))
    }

    async fn revoke_device(&self, request: Request<pb::RevokeDeviceRequest>) -> Result<Response<pb::RevokeDeviceResponse>, Status> {
        let session = session(&request)?;
        let id = request.into_inner().id;
        let mut control = self.server.control();
        if !control.revoke_device(&session.account.id, &id).map_err(internal)? {
            return Err(Status::not_found("no such device on your account"));
        }
        control.audit(Some(&session.account.id), Some(&session.device.id), "device.revoke", &id).map_err(internal)?;
        Ok(Response::new(pb::RevokeDeviceResponse {}))
    }

    async fn list_graphs(&self, request: Request<pb::ListGraphsRequest>) -> Result<Response<pb::ListGraphsResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let after = cursor(&request.page_token)?;
        let after = after.as_ref().map(|(name, id)| (name.as_str(), id.as_str()));
        let limit = page_size(request.page_size);
        let mut graphs = self.server.control().graphs(Some(&session.account.id), after, limit + 1).map_err(internal)?;
        let next_page_token = next_page(&mut graphs, limit, |(graph, _)| (graph.name.clone(), graph.id.clone()));
        Ok(Response::new(pb::ListGraphsResponse {
            graphs: graphs.iter().map(|(graph, role)| graph_to_pb(graph, *role)).collect(),
            next_page_token,
        }))
    }

    async fn create_graph(&self, request: Request<pb::CreateGraphRequest>) -> Result<Response<pb::CreateGraphResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let id = match request.id.trim() {
            "" => None,
            text => Some(NodeId::parse(text).ok_or_else(|| Status::invalid_argument("the graph id is not valid"))?),
        };
        let server = self.server.clone();
        let record = tokio::task::spawn_blocking(move || server.create_graph(&session.account, &request.name, id))
            .await
            .map_err(internal)?
            .map_err(|error| match error {
                Error::Invalid(message) => Status::already_exists(message),
                error => internal(error),
            })?;
        Ok(Response::new(pb::CreateGraphResponse {
            graph: Some(graph_to_pb(&record, Role::Owner)),
        }))
    }

    async fn delete_graph(&self, request: Request<pb::DeleteGraphRequest>) -> Result<Response<pb::DeleteGraphResponse>, Status> {
        let session = session(&request)?;
        let id = request.into_inner().id;
        let server = self.server.clone();
        let deleted = tokio::task::spawn_blocking(move || server.delete_graph(&session.account.id, &id))
            .await
            .map_err(internal)?
            .map_err(internal)?;
        if !deleted {
            return Err(Status::not_found("you own no such graph"));
        }
        Ok(Response::new(pb::DeleteGraphResponse {}))
    }

    async fn create_share_code(
        &self, request: Request<pb::CreateShareCodeRequest>,
    ) -> Result<Response<pb::CreateShareCodeResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let graph = self.owned(&session, &request.graph)?;
        let role = Role::parse(&request.role)
            .filter(|role| *role != Role::Owner)
            .ok_or_else(|| Status::invalid_argument("a share code grants \"editor\" or \"viewer\""))?;
        let life = match request.days {
            0 => INVITE_LIFE,
            days => Duration::from_secs(u64::from(days.min(MAX_SHARE_DAYS)) * 24 * 60 * 60),
        };
        let uses = (request.uses > 0).then_some(i64::from(request.uses));
        let code = secret::code(3);
        let expires_at = now() + i64::try_from(life.as_millis()).unwrap_or(i64::MAX);
        let mut control = self.server.control();
        control.add_share(&secret::hash_code(&code), &graph.id, role, &session.account.id, expires_at, uses).map_err(internal)?;
        control
            .audit(Some(&session.account.id), Some(&session.device.id), "code.share", &format!("{} as {role}", graph.id))
            .map_err(internal)?;
        Ok(Response::new(pb::CreateShareCodeResponse {
            code: Some(pb::Code { code, expires_at }),
        }))
    }

    async fn list_members(&self, request: Request<pb::ListMembersRequest>) -> Result<Response<pb::ListMembersResponse>, Status> {
        let session = session(&request)?;
        let graph = self.owned(&session, &request.into_inner().graph)?;
        let members = self.server.control().members(&graph.id).map_err(internal)?;
        Ok(Response::new(pb::ListMembersResponse {
            members: members
                .into_iter()
                .map(|member| pb::Member {
                    account: member.account,
                    name: member.name,
                    role: member.role.as_str().to_owned(),
                })
                .collect(),
        }))
    }

    async fn remove_member(&self, request: Request<pb::RemoveMemberRequest>) -> Result<Response<pb::RemoveMemberResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let graph = self.owned(&session, &request.graph)?;
        let mut control = self.server.control();
        if !control.remove_member(&graph.id, &request.account).map_err(internal)? {
            return Err(Status::not_found("the graph is not shared with them"));
        }
        control
            .audit(Some(&session.account.id), Some(&session.device.id), "graph.unshare", &format!("{} from {}", graph.id, request.account))
            .map_err(internal)?;
        Ok(Response::new(pb::RemoveMemberResponse {}))
    }
}

/* === Private Functions === */

/// The page size a list call asked for, with 0 meaning the default and capped at [`MAX_PAGE`].
fn page_size(asked: u32) -> usize {
    match asked {
        0 => DEFAULT_PAGE,
        asked => usize::try_from(asked).unwrap_or(MAX_PAGE).min(MAX_PAGE),
    }
}

/// Cuts `rows`, read one past `limit`, to the page and returns the token of the next page, or
/// nothing on the last page. The token is the last row's sort key, hex-encoded.
fn next_page<T>(rows: &mut Vec<T>, limit: usize, key: impl Fn(&T) -> (String, String)) -> String {
    if rows.len() <= limit {
        return String::new();
    }
    rows.truncate(limit);
    rows.last()
        .map(key)
        .map_or_else(String::new, |(first, second)| format!("{first}\0{second}").bytes().map(|byte| format!("{byte:02x}")).collect())
}

/// The sort key a page token carries; `None` for the first page.
fn cursor(token: &str) -> Result<Option<(String, String)>, Status> {
    if token.is_empty() {
        return Ok(None);
    }
    let bytes = (0..token.len())
        .step_by(2)
        .map(|at| token.get(at..at + 2).and_then(|pair| u8::from_str_radix(pair, 16).ok()))
        .collect::<Option<Vec<u8>>>()
        .ok_or_else(bad_token)?;
    let text = String::from_utf8(bytes).map_err(|_| bad_token())?;
    let (first, second) = text.split_once('\0').ok_or_else(bad_token)?;
    Ok(Some((first.to_owned(), second.to_owned())))
}

fn bad_token() -> Status {
    Status::invalid_argument("the page token is not valid")
}

fn session<T>(request: &Request<T>) -> Result<Session, Status> {
    request.extensions().get::<Session>().cloned().ok_or_else(|| Status::unauthenticated("sign in first"))
}

fn account_to_pb(account: &control::Account) -> pb::Account {
    pb::Account {
        id: account.id.clone(),
        name: account.name.clone(),
        email: account.email.clone(),
        operator: account.operator,
    }
}

fn graph_to_pb(graph: &control::GraphRecord, role: Role) -> pb::Graph {
    pb::Graph {
        id: graph.id.clone(),
        name: graph.name.clone(),
        created_at: graph.created_at,
        role: role.as_str().to_owned(),
    }
}

fn internal(error: impl std::fmt::Display) -> Status {
    tracing::error!(%error, "account service error");
    Status::internal(error.to_string())
}

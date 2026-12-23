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
use kastalia_crypto::{AccountPublic, DevicePublic, Signature, enrollment};
use kastalia_domain::NodeId;
use kastalia_storage::Role;
use kastalia_storage::control::{self, CodeKind, SignIn};

/* === Constants === */

/// The version of the account and sync services this server speaks.
const PROTOCOL: u32 = 1;

/// How long a pairing code works.
const PAIRING_LIFE: Duration = Duration::from_secs(10 * 60);

/// How long an invite works.
const INVITE_LIFE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How long a device may wait for its sign-in to be approved, and how often it asks.
const SIGN_IN_LIFE: Duration = Duration::from_secs(10 * 60);
const SIGN_IN_INTERVAL: Duration = Duration::from_secs(3);

/// The length of a public key.
const KEY_LEN: usize = 32;

/// The longest wrapped or sealed key the server stores.
const MAX_WRAPPED: usize = 1024;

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
            account: Some(account_to_pb(&account, self.server.is_owner(&account.id).map_err(internal)?)),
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
        tracing::info!(%id, operator, "new account");
        Ok(id)
    }

    /// Puts the caller, or a new account when nobody is signed in, on the graph a share code
    /// names. Signs a new account's device in; a signed-in caller keeps its token.
    fn redeem_share(
        &self, session: Option<Session>, share: &control::ShareGrant, hash: &str, request: &pb::RedeemCodeRequest,
    ) -> Result<Option<pb::SignedIn>, Status> {
        let graph = &share.graph;
        let account = match &session {
            Some(session) => session.account.id.clone(),
            None => self.create_account(&request.name, false, "share", &request.device_name)?,
        };
        let mut control = self.server.control();
        control.record_share_use(hash, &account).map_err(internal)?;
        let role = control.add_member(graph, &account, share.role).map_err(internal)?;
        control
            .audit(Some(&account), session.as_ref().map(|session| session.device.id.as_str()), "graph.join", &format!("{graph} as {role}"))
            .map_err(internal)?;
        drop(control);
        match session {
            Some(_) => Ok(None),
            None => self.signed_in(&account, &request.device_name).map(Some),
        }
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
            let share = share.ok_or_else(|| Status::permission_denied("the code is not valid; it may have expired or been used"))?;
            let signed_in = self.redeem_share(caller, &share, &hash, &request)?;
            return Ok(Response::new(pb::RedeemCodeResponse {
                signed_in,
                graph: share.graph,
                sealed_keys: share.sealed_keys.unwrap_or_default(),
            }));
        };
        let account = match (&grant.kind, &grant.account) {
            (CodeKind::Pairing, Some(account)) => account.clone(),
            (CodeKind::Pairing, None) => return Err(Status::permission_denied("the code names no account")),
            (CodeKind::Setup, Some(account)) => {
                let mut control = self.server.control();
                control.recover_account(account).map_err(internal)?;
                control.audit(Some(account), None, "account.recover", &request.device_name).map_err(internal)?;
                account.clone()
            }
            (CodeKind::Setup | CodeKind::Invite, _) => {
                let name = if request.name.trim().is_empty() { &grant.name } else { &request.name };
                self.create_account(name, grant.operator, grant.kind.as_str(), &request.device_name)?
            }
        };
        let signed_in = self.signed_in(&account, &request.device_name)?;
        Ok(Response::new(pb::RedeemCodeResponse {
            signed_in: Some(signed_in),
            ..Default::default()
        }))
    }

    async fn begin_sign_in(&self, request: Request<pb::BeginSignInRequest>) -> Result<Response<pb::BeginSignInResponse>, Status> {
        let request = request.into_inner();
        let device_name = clean_name(&request.device_name, "Device");
        let request_key = match request.request_key.len() {
            0 => None,
            KEY_LEN => Some(request.request_key),
            _ => return Err(Status::invalid_argument("the request key must be 32 bytes")),
        };
        let (request, user_code) = (secret::token(), secret::code(2));
        let expires_at = now() + i64::try_from(SIGN_IN_LIFE.as_millis()).unwrap_or(i64::MAX);
        self.server
            .control()
            .begin_sign_in(&secret::hash(&request), &secret::normalize_code(&user_code), &device_name, request_key.as_deref(), expires_at)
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
        let (state, signed_in, sealed_account_key) = match found {
            SignIn::Pending => (pb::SignInState::Pending, None, None),
            SignIn::Denied => (pb::SignInState::Denied, None, None),
            SignIn::Expired => (pb::SignInState::Expired, None, None),
            SignIn::Approved { account, device_name, sealed_key } => {
                (pb::SignInState::Approved, Some(self.signed_in(&account, &device_name)?), sealed_key)
            }
        };
        Ok(Response::new(pb::CompleteSignInResponse {
            state: state as i32,
            signed_in,
            sealed_account_key: sealed_account_key.unwrap_or_default(),
        }))
    }

    async fn approve_sign_in(&self, request: Request<pb::ApproveSignInRequest>) -> Result<Response<pb::ApproveSignInResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let sealed = Some(request.sealed_account_key.as_slice()).filter(|sealed| !sealed.is_empty());
        if sealed.is_some_and(|sealed| sealed.len() > MAX_WRAPPED) {
            return Err(Status::invalid_argument("the sealed account key is too long"));
        }
        let mut control = self.server.control();
        let decided = control
            .decide_sign_in(&secret::normalize_code(&request.user_code), &session.account.id, request.approve, sealed)
            .map_err(internal)?;
        let device_name = decided.ok_or_else(|| Status::not_found("no device is waiting with this code"))?;
        let action = if request.approve { "device.approve" } else { "device.deny" };
        control.audit(Some(&session.account.id), Some(&session.device.id), action, &device_name).map_err(internal)?;
        Ok(Response::new(pb::ApproveSignInResponse { device_name }))
    }

    async fn who_am_i(&self, request: Request<pb::WhoAmIRequest>) -> Result<Response<pb::WhoAmIResponse>, Status> {
        let session = session(&request)?;
        Ok(Response::new(pb::WhoAmIResponse {
            account: Some(account_to_pb(&session.account, self.server.is_owner(&session.account.id).map_err(internal)?)),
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
        let limit = page_size(request.page_size);
        let server = self.server.clone();
        let mut graphs = tokio::task::spawn_blocking(move || {
            let after = after.as_ref().map(|(name, id)| (name.as_str(), id.as_str()));
            server.graphs(&session.account.id, after, limit + 1)
        })
        .await
        .map_err(internal)?
        .map_err(internal)?;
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
        let role = Role::parse(&request.role)
            .filter(|role| *role != Role::Owner)
            .ok_or_else(|| Status::invalid_argument("a share code grants \"editor\" or \"viewer\""))?;
        let uses = (request.uses > 0).then_some(request.uses);
        let days = (request.days > 0).then_some(request.days);
        let sealed_keys = (!request.sealed_keys.is_empty()).then_some(request.sealed_keys.as_slice());
        let (code, expires_at) =
            self.server.share_code(&session.account.id, &request.graph, role, uses, days, sealed_keys).map_err(owned)?;
        Ok(Response::new(pb::CreateShareCodeResponse {
            code: Some(pb::Code { code, expires_at }),
        }))
    }

    async fn list_members(&self, request: Request<pb::ListMembersRequest>) -> Result<Response<pb::ListMembersResponse>, Status> {
        let session = session(&request)?;
        let members = self.server.members(&session.account.id, &request.into_inner().graph).map_err(owned)?;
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
        let rekeyed = !request.keys.is_empty();
        let rekeys = match rekeyed {
            true => vec![rekey_from_pb(request.graph.clone(), request.keys)?],
            false => Vec::new(),
        };
        let links_ended = self.server.remove_member(&session.account.id, Some(&request.graph), &request.account, &rekeys).map_err(owned)?;
        Ok(Response::new(pb::RemoveMemberResponse {
            rekeyed,
            links_ended: u32::try_from(links_ended).unwrap_or(u32::MAX),
        }))
    }

    async fn list_people(&self, request: Request<pb::ListPeopleRequest>) -> Result<Response<pb::ListPeopleResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let after = cursor(&request.page_token)?;
        let after = after.as_ref().map(|(name, account)| (name.as_str(), account.as_str()));
        let limit = page_size(request.page_size);
        let mut people = self.server.control().people(&session.account.id, &request.query, after, limit + 1).map_err(internal)?;
        let next_page_token = next_page(&mut people, limit, |person| (person.name.clone(), person.account.clone()));
        let people = people
            .into_iter()
            .map(|person| pb::Person {
                operator_locked: self.server.operator_locked(&person.account),
                account: person.account,
                name: person.name,
                email: person.email,
                role: person.role.as_str().to_owned(),
                graphs: person.graphs,
                since: person.since,
                operator: person.operator,
            })
            .collect();
        Ok(Response::new(pb::ListPeopleResponse { people, next_page_token }))
    }

    async fn remove_person(&self, request: Request<pb::RemovePersonRequest>) -> Result<Response<pb::RemovePersonResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let rekeyed = !request.rekeys.is_empty();
        let rekeys = request.rekeys.into_iter().map(|rekey| rekey_from_pb(rekey.graph, rekey.keys)).collect::<Result<Vec<_>, _>>()?;
        let links_ended = self.server.remove_member(&session.account.id, None, &request.account, &rekeys).map_err(|error| match error {
            Error::NotFound => Status::not_found("none of your graphs is shared with them"),
            error => owned(error),
        })?;
        Ok(Response::new(pb::RemovePersonResponse {
            rekeyed,
            links_ended: u32::try_from(links_ended).unwrap_or(u32::MAX),
        }))
    }

    async fn set_operator(&self, request: Request<pb::SetOperatorRequest>) -> Result<Response<pb::SetOperatorResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        self.server.set_operator(&session.account.id, &request.account, request.operator).map_err(|error| match error {
            Error::Invalid(reason) => Status::permission_denied(reason),
            Error::NotFound => Status::not_found("no such account"),
            error => internal(error),
        })?;
        Ok(Response::new(pb::SetOperatorResponse {}))
    }

    async fn list_share_codes(&self, request: Request<pb::ListShareCodesRequest>) -> Result<Response<pb::ListShareCodesResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let after = cursor(&request.page_token)?;
        let after = match &after {
            Some((created_at, hash)) => Some((created_at.parse().map_err(|_| bad_token())?, hash.as_str())),
            None => None,
        };
        let limit = page_size(request.page_size);
        let mut shares = self.server.control().shares(&session.account.id, &request.query, after, limit + 1).map_err(internal)?;
        let next_page_token = next_page(&mut shares, limit, |share| (share.created_at.to_string(), share.hash.clone()));
        let share_codes = shares
            .into_iter()
            .map(|share| pb::ShareCode {
                id: share.hash,
                graph: share.graph,
                graph_name: share.graph_name,
                role: share.role.as_str().to_owned(),
                created_at: share.created_at,
                expires_at: share.expires_at,
                uses_left: share.uses_left.map(|left| u32::try_from(left).unwrap_or(u32::MAX)),
            })
            .collect();
        Ok(Response::new(pb::ListShareCodesResponse { share_codes, next_page_token }))
    }

    async fn revoke_share_code(
        &self, request: Request<pb::RevokeShareCodeRequest>,
    ) -> Result<Response<pb::RevokeShareCodeResponse>, Status> {
        let session = session(&request)?;
        self.server.revoke_share(&session.account.id, &request.into_inner().id).map_err(|error| match error {
            Error::NotFound => Status::not_found("you have no such share code"),
            error => internal(error),
        })?;
        Ok(Response::new(pb::RevokeShareCodeResponse {}))
    }
    async fn get_sign_in(&self, request: Request<pb::GetSignInRequest>) -> Result<Response<pb::GetSignInResponse>, Status> {
        session(&request)?;
        let code = secret::normalize_code(&request.into_inner().user_code);
        let found = self.server.control().waiting_sign_in(&code).map_err(internal)?;
        let (device_name, request_key) = found.ok_or_else(|| Status::not_found("no device is waiting with this code"))?;
        Ok(Response::new(pb::GetSignInResponse {
            device_name,
            request_key: request_key.unwrap_or_default(),
        }))
    }

    async fn set_account_keys(&self, request: Request<pb::SetAccountKeysRequest>) -> Result<Response<pb::SetAccountKeysResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        for wrapped in &request.wrapped {
            check_method(&wrapped.method)?;
            check_wrapped(&wrapped.wrapped)?;
        }
        let account = &session.account.id;
        let mut control = self.server.control();
        if let Some(keys) = request.public_keys {
            let keys = public_keys_from_pb(keys)?;
            if !control.set_account_public_keys(account, &keys).map_err(internal)? {
                return Err(Status::failed_precondition("the account already has different keys"));
            }
        } else if control.account_public_keys(account).map_err(internal)?.is_none() {
            return Err(Status::failed_precondition("set the account's public keys first"));
        }
        for wrapped in &request.wrapped {
            control.put_account_key(account, &wrapped.method, &wrapped.wrapped).map_err(internal)?;
            control.audit(Some(account), Some(&session.device.id), "account.key", &wrapped.method).map_err(internal)?;
        }
        Ok(Response::new(pb::SetAccountKeysResponse {}))
    }

    async fn get_account_keys(&self, request: Request<pb::GetAccountKeysRequest>) -> Result<Response<pb::GetAccountKeysResponse>, Status> {
        let session = session(&request)?;
        let control = self.server.control();
        let public_keys = control.account_public_keys(&session.account.id).map_err(internal)?.map(public_keys_to_pb);
        let wrapped = control.account_keys(&session.account.id).map_err(internal)?;
        Ok(Response::new(pb::GetAccountKeysResponse {
            public_keys,
            wrapped: wrapped.into_iter().map(|(method, wrapped)| pb::WrappedAccountKey { method, wrapped }).collect(),
        }))
    }

    async fn delete_account_key(
        &self, request: Request<pb::DeleteAccountKeyRequest>,
    ) -> Result<Response<pb::DeleteAccountKeyResponse>, Status> {
        let session = session(&request)?;
        let method = request.into_inner().method;
        let mut control = self.server.control();
        if !control.delete_account_key(&session.account.id, &method).map_err(internal)? {
            return Err(Status::not_found("the account has no key for this method"));
        }
        control.audit(Some(&session.account.id), Some(&session.device.id), "account.key.delete", &method).map_err(internal)?;
        Ok(Response::new(pb::DeleteAccountKeyResponse {}))
    }

    async fn get_member_keys(&self, request: Request<pb::GetMemberKeysRequest>) -> Result<Response<pb::GetMemberKeysResponse>, Status> {
        let session = session(&request)?;
        let graph = request.into_inner().graph;
        let control = self.server.control();
        member_role(&control, &graph, &session.account.id)?;
        let members = control.member_keys(&graph).map_err(internal)?;
        let epoch = control.graph_epoch(&graph).map_err(internal)?.unwrap_or(0);
        Ok(Response::new(pb::GetMemberKeysResponse {
            members: members
                .into_iter()
                .map(|(account, keys)| pb::MemberKeys {
                    account,
                    public_keys: Some(public_keys_to_pb(keys)),
                })
                .collect(),
            epoch,
        }))
    }

    async fn put_graph_keys(&self, request: Request<pb::PutGraphKeysRequest>) -> Result<Response<pb::PutGraphKeysResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let mut control = self.server.control();
        // A viewer may keep copies for its own account, such as keys a share link carried.
        let editor = member_role(&control, &request.graph, &session.account.id)? >= Role::Editor;
        if !editor && request.keys.iter().any(|key| key.account != session.account.id) {
            return Err(Status::permission_denied("viewers cannot share a graph's keys"));
        }
        let mut keys = Vec::with_capacity(request.keys.len());
        for key in request.keys {
            check_wrapped(&key.wrapped)?;
            if control.role(&request.graph, &key.account).map_err(internal)?.is_none() {
                return Err(Status::invalid_argument("a key is sealed to someone who is not a member"));
            }
            keys.push(control::WrappedGraphKey {
                account: key.account,
                epoch: key.epoch,
                wrapped: key.wrapped,
            });
        }
        control.put_graph_keys(&request.graph, &keys).map_err(internal)?;
        Ok(Response::new(pb::PutGraphKeysResponse {}))
    }

    async fn get_graph_keys(&self, request: Request<pb::GetGraphKeysRequest>) -> Result<Response<pb::GetGraphKeysResponse>, Status> {
        let session = session(&request)?;
        let graph = request.into_inner().graph;
        let control = self.server.control();
        member_role(&control, &graph, &session.account.id)?;
        let keys = control.graph_keys(&graph, &session.account.id).map_err(internal)?;
        Ok(Response::new(pb::GetGraphKeysResponse {
            keys: keys
                .into_iter()
                .map(|key| pb::WrappedGraphKey {
                    account: key.account,
                    epoch: key.epoch,
                    wrapped: key.wrapped,
                })
                .collect(),
        }))
    }

    async fn enroll_device(&self, request: Request<pb::EnrollDeviceRequest>) -> Result<Response<pb::EnrollDeviceResponse>, Status> {
        let session = session(&request)?;
        let request = request.into_inner();
        let signing = DevicePublic(
            request.signing_key.as_slice().try_into().map_err(|_| Status::invalid_argument("the signing key must be 32 bytes"))?,
        );
        let signature =
            Signature::from_slice(&request.enrollment).map_err(|_| Status::invalid_argument("the enrollment must be a signature"))?;
        let mut control = self.server.control();
        let keys = control
            .account_public_keys(&session.account.id)
            .map_err(internal)?
            .ok_or_else(|| Status::failed_precondition("set the account's public keys first"))?;
        let account = AccountPublic {
            exchange: keys.exchange.as_slice().try_into().map_err(internal)?,
            signing: keys.signing.as_slice().try_into().map_err(internal)?,
        };
        account
            .verify(&enrollment(&session.device.id, &signing), &signature)
            .map_err(|_| Status::permission_denied("the account key did not sign this enrollment"))?;
        control.enroll_device(&session.device.id, &signing.0, &signature.0).map_err(|error| match error {
            kastalia_storage::Error::Sqlite(rusqlite::Error::SqliteFailure(failure, _))
                if failure.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Status::already_exists("another device enrolled this signing key")
            }
            error => internal(error),
        })?;
        control.audit(Some(&session.account.id), Some(&session.device.id), "device.enroll", "").map_err(internal)?;
        Ok(Response::new(pb::EnrollDeviceResponse {}))
    }
}

/* === Private Functions === */

/// The recovery methods an account key may be wrapped by.
const METHODS: [&str; 3] = ["password", "passkey", "recovery_kit"];

fn check_method(method: &str) -> Result<(), Status> {
    match METHODS.contains(&method) {
        true => Ok(()),
        false => Err(Status::invalid_argument("unknown recovery method")),
    }
}

fn check_wrapped(wrapped: &[u8]) -> Result<(), Status> {
    match wrapped.len() {
        0 => Err(Status::invalid_argument("a wrapped key is empty")),
        length if length > MAX_WRAPPED => Err(Status::invalid_argument("a wrapped key is too long")),
        _ => Ok(()),
    }
}

/// The caller's role on a live graph; not found when they have none, so outsiders cannot tell
/// which graphs exist.
fn member_role(control: &control::Control, graph: &str, account: &str) -> Result<Role, Status> {
    control.role(graph, account).map_err(internal)?.ok_or_else(|| Status::not_found("no such graph of yours"))
}

fn public_keys_from_pb(keys: pb::AccountPublicKeys) -> Result<control::AccountPublicKeys, Status> {
    if keys.exchange.len() != KEY_LEN || keys.signing.len() != KEY_LEN {
        return Err(Status::invalid_argument("account public keys must be 32 bytes each"));
    }
    Ok(control::AccountPublicKeys {
        exchange: keys.exchange,
        signing: keys.signing,
    })
}

fn public_keys_to_pb(keys: control::AccountPublicKeys) -> pb::AccountPublicKeys {
    pb::AccountPublicKeys {
        exchange: keys.exchange,
        signing: keys.signing,
    }
}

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

fn account_to_pb(account: &control::Account, owner: bool) -> pb::Account {
    pb::Account {
        id: account.id.clone(),
        name: account.name.clone(),
        email: account.email.clone(),
        operator: account.operator,
        owner,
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

/// A sharing call's error: not found when the caller owns no such graph.
fn owned(error: Error) -> Status {
    match error {
        Error::NotFound => Status::not_found("you own no such graph"),
        Error::Invalid(message) => Status::invalid_argument(message),
        error @ Error::Stale => Status::aborted(error.to_string()),
        error => internal(error),
    }
}

/// A graph's next key as a removal carries it; whether it reaches the right people is checked when
/// it is stored.
fn rekey_from_pb(graph: String, keys: Vec<pb::WrappedGraphKey>) -> Result<control::Rekey, Status> {
    let keys = keys
        .into_iter()
        .map(|key| {
            check_wrapped(&key.wrapped)?;
            Ok(control::WrappedGraphKey {
                account: key.account,
                epoch: key.epoch,
                wrapped: key.wrapped,
            })
        })
        .collect::<Result<_, Status>>()?;
    Ok(control::Rekey { graph, keys })
}

fn internal(error: impl std::fmt::Display) -> Status {
    tracing::error!(%error, "account service error");
    Status::internal(error.to_string())
}

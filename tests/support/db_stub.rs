//! `DbStub`: an in-process `AdrDbService` on loopback that records every call
//! (plan S6). `adr-db`'s own suite tests the SQL, the counter and the rules of
//! supersession. What `adr` is held to is what it SENDS and what it does with
//! the ANSWER, so the stub records every request, with the `grpc-timeout` it
//! arrived with, and answers as scripted.
//!
//! `GetAdr` answers from `library`: a record whose number or id matches the key,
//! else `NOT_FOUND` with `adr-db`'s text. Every other RPC answers its scripted
//! outcome, or its default response when the script holds none.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tonic::{Code, Request, Response, Status};
use yadgar_adr::pb::yadgar::adr::v1 as db;
use yadgar_adr::pb::yadgar::adr::v1::adr_db_service_server::{AdrDbService, AdrDbServiceServer};
use yadgar_adr::pb::yadgar::adrapi::v1 as api;
use yadgar_adr::pb::yadgar::adrapi::v1::adr_service_client::AdrServiceClient;
use yadgar_adr::pb::yadgar::adrapi::v1::adr_service_server::AdrServiceServer;
use yadgar_adr::pb::yadgar::common::v1 as common;
use yadgar_adr::service::Adr;

/// A scripted outcome: an answer, or a status with its code and message.
pub type Canned<T> = Result<T, (Code, String)>;

/// Every request the stub received, per RPC, in arrival order.
#[derive(Default)]
pub struct Seen {
    pub create: Vec<db::CreateAdrRequest>,
    pub get: Vec<db::GetAdrRequest>,
    pub list: Vec<db::ListAdrsRequest>,
    pub update: Vec<db::UpdateAdrRequest>,
    pub transition: Vec<db::TransitionAdrRequest>,
    /// The RPC name of every call, in arrival order.
    pub order: Vec<&'static str>,
    /// The `grpc-timeout` each call arrived with, in arrival order.
    pub timeouts: Vec<Option<Duration>>,
}

impl Seen {
    /// How many calls reached the stub, over every RPC.
    pub fn calls(&self) -> usize {
        self.order.len()
    }
}

#[derive(Default, Clone)]
pub struct Script {
    /// The records `GetAdr` finds, by number or by id.
    pub library: Vec<db::Adr>,
    pub create: Option<Canned<db::CreateAdrResponse>>,
    pub list: Option<Canned<db::ListAdrsResponse>>,
    pub update: Option<Canned<db::UpdateAdrResponse>>,
    pub transition: Option<Canned<db::TransitionAdrResponse>>,
    /// Every `GetAdr` fails with this instead of searching the library.
    pub get_fails: Option<(Code, String)>,
    /// Wait this long before answering any call.
    pub delay: Option<Duration>,
}

pub struct DbStub {
    script: Script,
    seen: Arc<Mutex<Seen>>,
}

/// `adr-db`'s text for a read that finds nothing.
pub const NOT_FOUND: &str = "no such adr in this scope";

/// A `grpc-timeout` header value, as tonic writes it: digits and one unit.
fn parse_timeout(value: &str) -> Option<Duration> {
    let unit = value.chars().last()?;
    let n: u64 = value[..value.len() - 1].parse().ok()?;
    Some(match unit {
        'H' => Duration::from_secs(n * 3600),
        'M' => Duration::from_secs(n * 60),
        'S' => Duration::from_secs(n),
        'm' => Duration::from_millis(n),
        'u' => Duration::from_micros(n),
        'n' => Duration::from_nanos(n),
        _ => return None,
    })
}

impl DbStub {
    async fn arrive<T>(&self, rpc: &'static str, request: &Request<T>) {
        let timeout = request
            .metadata()
            .get("grpc-timeout")
            .and_then(|v| v.to_str().ok())
            .and_then(parse_timeout);
        {
            let mut seen = self.seen.lock().unwrap();
            seen.order.push(rpc);
            seen.timeouts.push(timeout);
        }
        if let Some(delay) = self.script.delay {
            tokio::time::sleep(delay).await;
        }
    }
}

fn answer<T: Clone + Default>(canned: &Option<Canned<T>>) -> Result<Response<T>, Status> {
    match canned {
        Some(Ok(value)) => Ok(Response::new(value.clone())),
        Some(Err((code, message))) => Err(Status::new(*code, message.clone())),
        None => Ok(Response::new(T::default())),
    }
}

#[tonic::async_trait]
impl AdrDbService for DbStub {
    async fn create_adr(
        &self,
        request: Request<db::CreateAdrRequest>,
    ) -> Result<Response<db::CreateAdrResponse>, Status> {
        self.arrive("CreateAdr", &request).await;
        self.seen.lock().unwrap().create.push(request.into_inner());
        answer(&self.script.create)
    }

    async fn get_adr(
        &self,
        request: Request<db::GetAdrRequest>,
    ) -> Result<Response<db::GetAdrResponse>, Status> {
        self.arrive("GetAdr", &request).await;
        let req = request.into_inner();
        self.seen.lock().unwrap().get.push(req.clone());
        if let Some((code, message)) = &self.script.get_fails {
            return Err(Status::new(*code, message.clone()));
        }
        let found = self.script.library.iter().find(|a| match &req.key {
            Some(db::get_adr_request::Key::Number(n)) => a.number == *n,
            Some(db::get_adr_request::Key::Id(id)) => a.meta.as_ref().is_some_and(|m| &m.id == id),
            None => false,
        });
        match found {
            Some(adr) => Ok(Response::new(db::GetAdrResponse {
                adr: Some(adr.clone()),
            })),
            None => Err(Status::not_found(NOT_FOUND)),
        }
    }

    async fn list_adrs(
        &self,
        request: Request<db::ListAdrsRequest>,
    ) -> Result<Response<db::ListAdrsResponse>, Status> {
        self.arrive("ListAdrs", &request).await;
        self.seen.lock().unwrap().list.push(request.into_inner());
        answer(&self.script.list)
    }

    async fn update_adr(
        &self,
        request: Request<db::UpdateAdrRequest>,
    ) -> Result<Response<db::UpdateAdrResponse>, Status> {
        self.arrive("UpdateAdr", &request).await;
        self.seen.lock().unwrap().update.push(request.into_inner());
        answer(&self.script.update)
    }

    async fn delete_adr(
        &self,
        _request: Request<db::DeleteAdrRequest>,
    ) -> Result<Response<db::DeleteAdrResponse>, Status> {
        Err(Status::unimplemented("adr never calls DeleteAdr"))
    }

    async fn transition_adr(
        &self,
        request: Request<db::TransitionAdrRequest>,
    ) -> Result<Response<db::TransitionAdrResponse>, Status> {
        self.arrive("TransitionAdr", &request).await;
        self.seen
            .lock()
            .unwrap()
            .transition
            .push(request.into_inner());
        answer(&self.script.transition)
    }
}

/// Serve a `DbStub` on loopback and return its port and its record.
///
/// Bind FIRST, then serve the bound listener: picking a port and reopening it
/// leaves a window in which something else takes it.
pub async fn serve(script: Script) -> (u16, Arc<Mutex<Seen>>) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let stub = DbStub {
        script,
        seen: seen.clone(),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback port");
    let port = listener.local_addr().expect("the bound address").port();
    tokio::spawn(async move {
        let _ = tonic::transport::Server::builder()
            .add_service(AdrDbServiceServer::new(stub))
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener))
            .await;
    });
    (port, seen)
}

/// The chart's ceiling for the `-db` hop.
pub const CEILING: Duration = Duration::from_secs(10);

/// An `Adr` wired to a `DbStub` through the same `upstream::connect` the binary
/// dials with, cleartext, under `ceiling`.
pub async fn wire(script: Script, ceiling: Duration) -> (Adr, Arc<Mutex<Seen>>) {
    let (port, seen) = serve(script).await;
    let channel = yadgar_adr::upstream::connect("127.0.0.1", port, None, ceiling)
        .await
        .expect("a cleartext loopback dial is a valid configuration");
    (Adr::new(channel, ceiling), seen)
}

type Client = AdrServiceClient<tonic::transport::Channel>;

/// Serve `adr` itself on loopback, wired to a `DbStub`, and dial it, so a
/// caller's `grpc-timeout` reaches the handler as a real header.
pub async fn client_with(script: Script, ceiling: Duration) -> (Client, Arc<Mutex<Seen>>) {
    let (service, seen) = wire(script, ceiling).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback port");
    let addr = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        let _ = tonic::transport::Server::builder()
            .add_service(AdrServiceServer::new(service))
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener))
            .await;
    });
    let client = AdrServiceClient::connect(format!("http://{addr}"))
        .await
        .expect("adr accepted the connection");
    (client, seen)
}

/// [`client_with`] under the chart's 10 s [`CEILING`].
pub async fn client(script: Script) -> (Client, Arc<Mutex<Seen>>) {
    client_with(script, CEILING).await
}

/// The scope every test call carries: every field set, so a relay that drops
/// one is seen.
pub fn scope() -> Option<common::Scope> {
    Some(common::Scope {
        user_id: "yadgar:user:u1".into(),
        project_id: "yadgar:project:p1".into(),
        team_ids: vec!["yadgar:team:t1".into()],
        instance_id: "inst-1".into(),
        request_id: "req-1".into(),
        project_ids: vec!["yadgar:project:p1".into(), "yadgar:project:p2".into()],
        project_class: common::ScopeProjectClass::Org as i32,
        ..Default::default()
    })
}

/// An idempotency key.
pub fn key(k: &str) -> Option<common::Idempotency> {
    Some(common::Idempotency { key: k.into() })
}

/// A record as `adr-db` returns it from `GetAdr`.
pub fn row(number: u32, version: u64) -> db::Adr {
    db::Adr {
        meta: Some(common::Meta {
            id: format!("yadgar:adr:{number:08}"),
            version,
            ..Default::default()
        }),
        number,
        title: format!("ADR {number}"),
        status: db::AdrStatus::Accepted as i32,
        ..Default::default()
    }
}

/// The URN [`row`] gives record `number`.
pub fn urn(number: u32) -> String {
    format!("yadgar:adr:{number:08}")
}

/// A valid record's fields: every required field set, PROPOSED, no supersedes.
pub fn fields() -> api::AdrFields {
    api::AdrFields {
        title: "Use one counter".into(),
        status: db::AdrStatus::Proposed as i32,
        decided_on: "2026-12-30".into(),
        context: "context text".into(),
        decision: "decision text".into(),
        rationale: "rationale text".into(),
        alternatives_rejected: vec!["a per-project counter".into()],
        consequences: "consequences text".into(),
        revisit_trigger: "when it hurts".into(),
        subsystem: "adr".into(),
        supersedes: vec![],
        legacy_supersedes: vec!["urn:yadgar:ledger:yadgarhq/docs:803".into()],
        visibility: 0,
    }
}

/// A create request around `fields`.
pub fn create(fields: api::AdrFields) -> api::CreateAdrRequest {
    api::CreateAdrRequest {
        idempotency: key("k1"),
        scope: scope(),
        fields: Some(fields),
    }
}

/// A reference by number.
pub fn by_number(n: u32) -> Option<api::AdrRef> {
    Some(api::AdrRef {
        key: Some(api::adr_ref::Key::Number(n)),
    })
}

/// A reference by id.
pub fn by_id(id: &str) -> Option<api::AdrRef> {
    Some(api::AdrRef {
        key: Some(api::adr_ref::Key::Id(id.into())),
    })
}

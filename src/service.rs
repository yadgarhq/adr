//! `AdrService`. Business rules here; storage over the `-db` API, never directly.
//!
//! `adr` validates (`rules`), resolves a `number` to an `id` with `GetAdr` in
//! the caller's project, and calls `adr-db`. It holds no store (D4) and no
//! idempotency state: the caller's key travels to `adr-db`, which claims it.
//!
//! **FAIL CLOSED, NO RETRY.** `adr` has one upstream. An error from it ends the
//! call, mapped by [`relay`]. `adr` never sends a write twice: the caller's key
//! makes the caller's retry safe, and `adr-db` retries its own deadlocks inside
//! its transaction ("Failure semantics").
//!
//! The handlers are in `handlers`; everything they call is here.

use std::time::Duration;

use tonic::Status;
use yadgar_dial::Deadline;

use crate::pb::yadgar::adr::v1 as db;
use crate::pb::yadgar::adr::v1::adr_db_service_client::AdrDbServiceClient;
use crate::pb::yadgar::adrapi::v1::{adr_ref, AdrRef};
use crate::pb::yadgar::common::v1::Scope;

mod handlers;

/// A supersede target that `adr` cannot find. The text is `adr-db`'s: one text
/// for a missing, foreign, not-owned or not-ACCEPTED target.
const TARGET_REFUSED: &str = "a supersedes target is not a live ACCEPTED record of yours in this \
                              project";

/// A write to a record `adr` cannot find. The text is `adr-db`'s: one text for
/// a record that is missing, out of reach, at another version or not the
/// caller's, so a refusal does not reveal that the record exists (ADR-1650).
const WRITE_REFUSED: &str = "no such adr in this scope at that version, or it is not yours to \
                             change";

/// Copy the scope fields a record needs, before the request is consumed.
///
/// An absent scope yields empty strings: the call is refused on its own merits
/// with INVALID_ARGUMENT, and telemetry must never be the thing that fails a
/// request (D67).
fn tel_scope(scope: Option<&Scope>) -> yadgar_telemetry::observe::Scope {
    yadgar_telemetry::observe::Scope {
        request_id: scope.map(|s| s.request_id.clone()).unwrap_or_default(),
        instance_id: scope.map(|s| s.instance_id.clone()).unwrap_or_default(),
        user_id: scope.map(|s| s.user_id.clone()).unwrap_or_default(),
        project_id: scope.map(|s| s.project_id.clone()).unwrap_or_default(),
    }
}

/// A `-db` failure, as the caller sees it.
///
/// The six codes `adr-db` documents as its refusals (THE REFUSALS in
/// `yadgar/adr/v1/adr.proto`) pass through with CODE and MESSAGE unchanged: the
/// messages are fixed texts written for a caller, and `adr-db` already makes one
/// text cover each set of causes that must not be told apart (ADR-1650). Details
/// and metadata are dropped. UNAVAILABLE and DEADLINE_EXCEEDED are returned as
/// they came, and nothing is retried.
///
/// Any other code is a fault in the store or in the hop, not a refusal, and its
/// text may name a table or a peer. It is logged and answered as INTERNAL.
fn relay(status: Status, op: &str) -> Status {
    use tonic::Code::{
        Aborted, DeadlineExceeded, FailedPrecondition, InvalidArgument, NotFound, Unavailable,
    };
    tracing::warn!(
        op,
        code = ?status.code(),
        db_message = status.message(),
        "adr-db returned an error"
    );
    match status.code() {
        code @ (InvalidArgument | NotFound | FailedPrecondition | Aborted | Unavailable
        | DeadlineExceeded) => Status::new(code, status.message()),
        _ => Status::internal("the adr store is unavailable"),
    }
}

/// A record `adr` has resolved: its URN, and its number when the lookup that
/// resolved it returned one.
pub(super) struct Resolved {
    pub id: String,
    pub number: Option<u32>,
}

#[derive(Clone)]
pub struct Adr {
    db: AdrDbServiceClient<tonic::transport::Channel>,
    /// The `-db` request timeout the channel was dialled with (ADR-1019): the
    /// CEILING on every `-db` call. The effective bound is the smaller of this
    /// and what the caller's own deadline has left.
    ceiling: Duration,
}

impl Adr {
    pub fn new(channel: tonic::transport::Channel, ceiling: Duration) -> Self {
        Self {
            db: AdrDbServiceClient::new(channel),
            ceiling,
        }
    }

    /// `GetAdr`, with the upstream status untouched.
    async fn get_raw(
        &self,
        deadline: Deadline,
        scope: &Option<Scope>,
        key: db::get_adr_request::Key,
    ) -> Result<db::Adr, Status> {
        let got = deadline
            .call(
                self.ceiling,
                tonic::Request::new(db::GetAdrRequest {
                    scope: scope.clone(),
                    key: Some(key),
                }),
                |r| {
                    let mut db = self.db.clone();
                    async move { db.get_adr(r).await }
                },
            )
            .await?
            .into_inner();
        got.adr
            .ok_or_else(|| Status::internal("adr-db answered GetAdr with no record"))
    }

    /// The read for `ReadAdr`: the record, or the upstream refusal as relayed.
    pub(super) async fn read(
        &self,
        deadline: Deadline,
        scope: &Option<Scope>,
        key: &adr_ref::Key,
    ) -> Result<db::Adr, Status> {
        self.get_raw(deadline, scope, get_key(key))
            .await
            .map_err(|e| relay(e, "read"))
    }

    /// The id of the record a WRITE names. An id passes as it came. A number is
    /// resolved with `GetAdr` in the caller's project; a number that is not
    /// found is a write miss, `FAILED_PRECONDITION` with the one text.
    ///
    /// NOT ATOMIC WITH THE WRITE THAT FOLLOWS: a record that changed in between
    /// fails the compare on the caller's `expect_version`, which is why the write
    /// carries the caller's version and never the one read here.
    pub(super) async fn write_target(
        &self,
        deadline: Deadline,
        scope: &Option<Scope>,
        key: &adr_ref::Key,
    ) -> Result<String, Status> {
        match key {
            adr_ref::Key::Id(id) => Ok(id.clone()),
            adr_ref::Key::Number(_) => self
                .resolve(deadline, scope, key, WRITE_REFUSED, "resolve-write")
                .await
                .map(|r| r.id),
        }
    }

    /// Every `supersedes` reference as a URN: an id passes as it came, a number
    /// is resolved in the caller's project. A number that is not found is the
    /// target refusal, `FAILED_PRECONDITION`, as `adr-db` refuses a missing id.
    pub(super) async fn targets(
        &self,
        deadline: Deadline,
        scope: &Option<Scope>,
        refs: &[AdrRef],
    ) -> Result<Vec<Resolved>, Status> {
        let mut out = Vec::with_capacity(refs.len());
        for r in refs {
            let key = r.key.as_ref().ok_or_else(|| {
                Status::invalid_argument("a supersedes reference names neither id nor number")
            })?;
            out.push(match key {
                adr_ref::Key::Id(id) => Resolved {
                    id: id.clone(),
                    number: None,
                },
                adr_ref::Key::Number(_) => {
                    self.resolve(deadline, scope, key, TARGET_REFUSED, "resolve-target")
                        .await?
                }
            });
        }
        Ok(out)
    }

    /// The numbers of the records a write superseded, for its response. A
    /// number the resolution already read is reused; any other is read now.
    ///
    /// This runs AFTER the write committed. A failure here fails the call with
    /// the upstream status, and the caller's retry with the same key replays the
    /// first outcome and reads again.
    pub(super) async fn numbers_of(
        &self,
        deadline: Deadline,
        scope: &Option<Scope>,
        known: Vec<Resolved>,
    ) -> Result<Vec<u32>, Status> {
        let mut numbers = Vec::with_capacity(known.len());
        for r in known {
            numbers.push(match r.number {
                Some(n) => n,
                None => {
                    self.get_raw(deadline, scope, db::get_adr_request::Key::Id(r.id))
                        .await
                        .map_err(|e| relay(e, "superseded-number"))?
                        .number
                }
            });
        }
        Ok(numbers)
    }

    /// One `GetAdr`, mapped for a resolution: `NOT_FOUND` becomes
    /// `FAILED_PRECONDITION` with `miss`, every other failure is relayed.
    async fn resolve(
        &self,
        deadline: Deadline,
        scope: &Option<Scope>,
        key: &adr_ref::Key,
        miss: &str,
        op: &str,
    ) -> Result<Resolved, Status> {
        let found = self
            .get_raw(deadline, scope, get_key(key))
            .await
            .map_err(|e| match e.code() {
                tonic::Code::NotFound => Status::failed_precondition(miss),
                _ => relay(e, op),
            })?;
        let id = found
            .meta
            .map(|m| m.id)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| Status::internal("adr-db answered GetAdr with no id"))?;
        Ok(Resolved {
            id,
            number: Some(found.number),
        })
    }
}

/// The `GetAdr` key for a reference.
fn get_key(key: &adr_ref::Key) -> db::get_adr_request::Key {
    match key {
        adr_ref::Key::Id(id) => db::get_adr_request::Key::Id(id.clone()),
        adr_ref::Key::Number(n) => db::get_adr_request::Key::Number(*n),
    }
}

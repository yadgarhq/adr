//! The five `AdrService` handlers.
//!
//! Each one runs in this order: the checks that need only the request (so a
//! malformed call costs no `-db` call), then the resolutions, then one `-db`
//! call. `scope` is relayed to every upstream request unchanged, with every
//! field it carries; `adr` never sets or changes `project_class` or
//! `project_ids`.

use tonic::{Request, Response, Status};
use yadgar_dial::Deadline;
use yadgar_telemetry::estimator::Class;
use yadgar_telemetry::grpc::status_name;
use yadgar_telemetry::observe::{Call, Outcome};
use yadgar_telemetry::pb::yadgar::telemetry::v1::Kind;

use super::{relay, tel_scope, Adr};
use crate::pb::yadgar::adr::v1 as db;
use crate::pb::yadgar::adrapi::v1 as api;
use crate::pb::yadgar::adrapi::v1::adr_service_server::AdrService;
use crate::pb::yadgar::common::v1::Meta;
use crate::rules;

/// What a handler records about an answer: its size, and how many rows it holds.
fn envelope<T: prost::Message + std::fmt::Debug>(r: &T, rows: u32) -> Outcome {
    Outcome {
        status: "OK",
        payload: format!("{r:?}"),
        encoded_bytes: Some(prost::Message::encoded_len(r) as u64),
        class: Class::Envelope,
        rows,
        ..Default::default()
    }
}

/// The `Adr` an edit or a create sends: every field for a create (`paths` is
/// `None`), only the fields the mask names for an edit, so nothing the caller
/// left out of the mask reaches `adr-db`.
fn record(
    f: api::AdrFields,
    checked: rules::Checked,
    urns: Vec<String>,
    paths: Option<&[&str]>,
) -> db::Adr {
    let keep = |name: &str| paths.is_none_or(|p| p.contains(&name));
    let text = |name: &str, value: String| if keep(name) { value } else { String::new() };
    let list = |name: &str, value: Vec<String>| if keep(name) { value } else { Vec::new() };
    db::Adr {
        title: text("title", checked.title),
        decision: text("decision", f.decision),
        context: text("context", f.context),
        consequences: text("consequences", f.consequences),
        alternatives_rejected: list("alternatives_rejected", f.alternatives_rejected),
        supersedes: list("supersedes", urns),
        rationale: text("rationale", f.rationale),
        revisit_trigger: text("revisit_trigger", f.revisit_trigger),
        decided_on: text("decided_on", f.decided_on),
        subsystem: text("subsystem", checked.subsystem),
        legacy_supersedes: list("legacy_supersedes", f.legacy_supersedes),
        ..Default::default()
    }
}

#[tonic::async_trait]
impl AdrService for Adr {
    async fn create_adr(
        &self,
        request: Request<api::CreateAdrRequest>,
    ) -> Result<Response<api::CreateAdrResponse>, Status> {
        let deadline = Deadline::of(&request);
        let req = request.into_inner();
        let call = Call::start(
            "adr",
            "CreateAdr",
            Kind::Write,
            tel_scope(req.scope.as_ref()),
        );

        call.run(
            async move {
                rules::scope(&req.scope)?;
                rules::idempotency(&req.idempotency)?;
                let fields = req
                    .fields
                    .ok_or_else(|| Status::invalid_argument("fields is required"))?;
                let status = rules::create_status(fields.status)?;
                let visibility = rules::create_visibility(fields.visibility)?;
                let checked = rules::check_fields(&fields, None)?;
                let targets = self
                    .targets(deadline, &req.scope, &fields.supersedes)
                    .await?;

                let urns = targets.iter().map(|t| t.id.clone()).collect();
                let mut adr = record(fields, checked, urns, None);
                adr.status = status as i32;
                // Unset stays unset: `adr-db` then takes the project class's default.
                adr.meta = (visibility != 0).then(|| Meta {
                    visibility,
                    ..Default::default()
                });

                let created = deadline
                    .call(
                        self.ceiling,
                        tonic::Request::new(db::CreateAdrRequest {
                            idempotency: req.idempotency,
                            scope: req.scope.clone(),
                            adr: Some(adr),
                        }),
                        |r| {
                            let mut db = self.db.clone();
                            async move { db.create_adr(r).await }
                        },
                    )
                    .await
                    .map_err(|e| relay(e, "create"))?
                    .into_inner();

                // An ACCEPTED record flips its targets; a PROPOSED one waits.
                let flipped = if status == db::AdrStatus::Accepted {
                    targets
                } else {
                    Vec::new()
                };
                Ok(api::CreateAdrResponse {
                    meta: created.meta,
                    number: created.number,
                    superseded_numbers: self.numbers_of(deadline, &req.scope, flipped).await?,
                })
            },
            |r| envelope(r, 1),
            status_name,
        )
        .await
        .map(Response::new)
    }

    async fn read_adr(
        &self,
        request: Request<api::ReadAdrRequest>,
    ) -> Result<Response<api::ReadAdrResponse>, Status> {
        let deadline = Deadline::of(&request);
        let req = request.into_inner();
        let call = Call::start("adr", "ReadAdr", Kind::Read, tel_scope(req.scope.as_ref()));

        call.run(
            async move {
                rules::scope(&req.scope)?;
                let key = rules::adr_ref(&req.adr)?;
                let adr = self.read(deadline, &req.scope, key).await?;
                Ok(api::ReadAdrResponse { adr: Some(adr) })
            },
            |r| envelope(r, 1),
            status_name,
        )
        .await
        .map(Response::new)
    }

    async fn find_adrs(
        &self,
        request: Request<api::FindAdrsRequest>,
    ) -> Result<Response<api::FindAdrsResponse>, Status> {
        let deadline = Deadline::of(&request);
        let req = request.into_inner();
        let call = Call::start("adr", "FindAdrs", Kind::Read, tel_scope(req.scope.as_ref()));

        call.run(
            async move {
                rules::scope(&req.scope)?;
                let found = deadline
                    .call(
                        self.ceiling,
                        tonic::Request::new(db::ListAdrsRequest {
                            scope: req.scope,
                            statuses: req.statuses,
                            page_size: req.page_size,
                            page_token: req.page_token,
                            view: db::AdrListView::Summary as i32,
                            ..Default::default()
                        }),
                        |r| {
                            let mut db = self.db.clone();
                            async move { db.list_adrs(r).await }
                        },
                    )
                    .await
                    .map_err(|e| relay(e, "find"))?
                    .into_inner();
                Ok(api::FindAdrsResponse {
                    adrs: found.summaries,
                    next_page_token: found.next_page_token,
                })
            },
            |r| envelope(r, r.adrs.len() as u32),
            status_name,
        )
        .await
        .map(Response::new)
    }

    async fn edit_adr(
        &self,
        request: Request<api::EditAdrRequest>,
    ) -> Result<Response<api::EditAdrResponse>, Status> {
        let deadline = Deadline::of(&request);
        let req = request.into_inner();
        let call = Call::start("adr", "EditAdr", Kind::Write, tel_scope(req.scope.as_ref()));

        call.run(
            async move {
                rules::scope(&req.scope)?;
                rules::idempotency(&req.idempotency)?;
                let key = rules::adr_ref(&req.adr)?;
                let mask = req.update_mask.unwrap_or_default();
                let paths = rules::mask_paths(&mask.paths)?;
                let fields = req
                    .fields
                    .ok_or_else(|| Status::invalid_argument("fields is required"))?;
                let checked = rules::check_fields(&fields, Some(&paths))?;

                let id = self.write_target(deadline, &req.scope, key).await?;
                let urns = if paths.contains(&"supersedes") {
                    let targets = self
                        .targets(deadline, &req.scope, &fields.supersedes)
                        .await?;
                    targets.into_iter().map(|t| t.id).collect()
                } else {
                    Vec::new()
                };

                // THE WRITE CARRIES THE CALLER'S `expect_version`, NEVER A VERSION
                // READ HERE. The number lookup above reads the record only to name
                // it; sending the version it returned would turn a stale caller's
                // write into a fresh one, and the compare-and-set in `adr-db` would
                // never refuse it.
                let updated = deadline
                    .call(
                        self.ceiling,
                        tonic::Request::new(db::UpdateAdrRequest {
                            idempotency: req.idempotency,
                            scope: req.scope,
                            id,
                            expect_version: req.expect_version,
                            adr: Some(record(fields, checked, urns, Some(&paths))),
                            update_mask: Some(prost_types::FieldMask {
                                paths: paths.iter().map(|p| (*p).to_string()).collect(),
                            }),
                        }),
                        |r| {
                            let mut db = self.db.clone();
                            async move { db.update_adr(r).await }
                        },
                    )
                    .await
                    .map_err(|e| relay(e, "edit"))?
                    .into_inner();
                Ok(api::EditAdrResponse { meta: updated.meta })
            },
            |r| envelope(r, 1),
            status_name,
        )
        .await
        .map(Response::new)
    }

    async fn transition_adr(
        &self,
        request: Request<api::TransitionAdrRequest>,
    ) -> Result<Response<api::TransitionAdrResponse>, Status> {
        let deadline = Deadline::of(&request);
        let req = request.into_inner();
        let call = Call::start(
            "adr",
            "TransitionAdr",
            Kind::Write,
            tel_scope(req.scope.as_ref()),
        );

        call.run(
            async move {
                rules::scope(&req.scope)?;
                rules::idempotency(&req.idempotency)?;
                let key = rules::adr_ref(&req.adr)?;
                let id = self.write_target(deadline, &req.scope, key).await?;

                // The legal moves are `adr-db`'s to decide, in the same
                // transaction that moves the record: a rule checked here would
                // read a status that may already have changed.
                let moved = deadline
                    .call(
                        self.ceiling,
                        tonic::Request::new(db::TransitionAdrRequest {
                            idempotency: req.idempotency,
                            scope: req.scope.clone(),
                            id,
                            expect_version: req.expect_version,
                            to: req.to,
                        }),
                        |r| {
                            let mut db = self.db.clone();
                            async move { db.transition_adr(r).await }
                        },
                    )
                    .await
                    .map_err(|e| relay(e, "transition"))?
                    .into_inner();

                let flipped = moved
                    .superseded
                    .into_iter()
                    .map(|id| super::Resolved { id, number: None })
                    .collect();
                Ok(api::TransitionAdrResponse {
                    meta: moved.meta,
                    from: moved.from,
                    superseded_numbers: self.numbers_of(deadline, &req.scope, flipped).await?,
                })
            },
            |r| envelope(r, 1),
            status_name,
        )
        .await
        .map(Response::new)
    }
}

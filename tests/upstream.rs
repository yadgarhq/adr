//! How `adr` treats `adr-db`'s answers and what it relays (plan S6, "Failure
//! semantics"): fail closed, no retry, the scope unchanged.

mod support;

use support::db_stub::{by_id, by_number, client, create, fields, key, row, scope, urn, Script};
use tonic::Code;
use yadgar_adr::pb::yadgar::adr::v1 as db;
use yadgar_adr::pb::yadgar::adrapi::v1 as api;
use yadgar_adr::pb::yadgar::common::v1 as common;

#[tokio::test]
async fn an_upstream_unavailable_is_unavailable_and_the_write_is_not_retried() {
    let (mut client, seen) = client(Script {
        create: Some(Err((
            Code::Unavailable,
            "the store is not reachable".into(),
        ))),
        ..Default::default()
    })
    .await;
    let refused = client
        .create_adr(create(fields()))
        .await
        .expect_err("unavailable");
    assert_eq!(refused.code(), Code::Unavailable, "{refused:?}");
    assert_eq!(refused.message(), "the store is not reachable");
    assert_eq!(
        seen.lock().unwrap().order,
        vec!["CreateAdr"],
        "exactly one attempt"
    );
}

#[tokio::test]
async fn an_upstream_deadline_exceeded_is_returned_unchanged_and_not_retried() {
    let (mut client, seen) = client(Script {
        update: Some(Err((Code::DeadlineExceeded, "the pool is busy".into()))),
        ..Default::default()
    })
    .await;
    let refused = client
        .edit_adr(api::EditAdrRequest {
            idempotency: key("k1"),
            scope: scope(),
            adr: by_id(&urn(1)),
            expect_version: 1,
            fields: Some(fields()),
            update_mask: Some(prost_types::FieldMask {
                paths: vec!["title".into()],
            }),
        })
        .await
        .expect_err("deadline");
    assert_eq!(refused.code(), Code::DeadlineExceeded, "{refused:?}");
    assert_eq!(seen.lock().unwrap().order, vec!["UpdateAdr"]);
}

#[tokio::test]
async fn an_upstream_failed_precondition_on_create_keeps_its_message_and_is_not_retried() {
    let text = "adr-db cannot issue numbers until the counter is seeded: set numberSeed";
    let (mut client, seen) = client(Script {
        create: Some(Err((Code::FailedPrecondition, text.into()))),
        ..Default::default()
    })
    .await;
    let refused = client
        .create_adr(create(fields()))
        .await
        .expect_err("unseeded");
    assert_eq!(refused.code(), Code::FailedPrecondition, "{refused:?}");
    assert_eq!(refused.message(), text, "the upstream message, unchanged");
    assert_eq!(seen.lock().unwrap().order, vec!["CreateAdr"]);
}

#[tokio::test]
async fn the_refusal_codes_pass_through_with_their_messages() {
    for code in [
        Code::InvalidArgument,
        Code::FailedPrecondition,
        Code::Aborted,
    ] {
        let (mut client, _) = client(Script {
            transition: Some(Err((code, "a fixed text".into()))),
            ..Default::default()
        })
        .await;
        let refused = client
            .transition_adr(api::TransitionAdrRequest {
                idempotency: key("k1"),
                scope: scope(),
                adr: by_id(&urn(1)),
                expect_version: 1,
                to: db::AdrStatus::Accepted as i32,
            })
            .await
            .expect_err("refused");
        assert_eq!(refused.code(), code);
        assert_eq!(refused.message(), "a fixed text");
    }
    let (mut client, _) = client(Script::default()).await;
    let missing = client
        .read_adr(api::ReadAdrRequest {
            scope: scope(),
            adr: by_number(1),
        })
        .await
        .expect_err("unknown");
    assert_eq!(missing.code(), Code::NotFound);
    assert_eq!(missing.message(), support::db_stub::NOT_FOUND);
}

#[tokio::test]
async fn a_store_fault_is_internal_and_its_text_does_not_reach_the_caller() {
    for code in [
        Code::Internal,
        Code::Unknown,
        Code::PermissionDenied,
        Code::Unimplemented,
    ] {
        let (mut client, _) = client(Script {
            list: Some(Err((code, "table adr_row column owner_user_id".into()))),
            ..Default::default()
        })
        .await;
        let refused = client
            .find_adrs(api::FindAdrsRequest {
                scope: scope(),
                ..Default::default()
            })
            .await
            .expect_err("fault");
        assert_eq!(refused.code(), Code::Internal, "{code:?}");
        assert!(!refused.message().contains("owner_user_id"), "{refused:?}");
    }
}

#[tokio::test]
async fn a_failed_resolution_is_relayed_and_nothing_is_written() {
    let (mut client, seen) = client(Script {
        get_fails: Some((Code::Unavailable, "down".into())),
        ..Default::default()
    })
    .await;
    let mut f = fields();
    f.supersedes = vec![by_number(803).unwrap()];
    let refused = client.create_adr(create(f)).await.expect_err("unavailable");
    assert_eq!(refused.code(), Code::Unavailable);
    assert_eq!(
        seen.lock().unwrap().order,
        vec!["GetAdr"],
        "no write, no retry"
    );
}

#[tokio::test]
async fn the_scope_reaches_every_upstream_request_unchanged() {
    // project_class ORG, project_ids set, and every other field, as `scope()` builds it.
    let want = scope();
    assert_eq!(
        want.as_ref().unwrap().project_class,
        common::ScopeProjectClass::Org as i32
    );
    assert!(!want.as_ref().unwrap().project_ids.is_empty());

    let (mut client, seen) = client(Script {
        library: vec![row(803, 4), row(900, 1)],
        transition: Some(Ok(db::TransitionAdrResponse {
            meta: None,
            from: db::AdrStatus::Proposed as i32,
            superseded: vec![urn(803)],
        })),
        ..Default::default()
    })
    .await;
    let mut f = fields();
    f.supersedes = vec![by_number(803).unwrap()];
    client.create_adr(create(f)).await.expect("create");
    client
        .read_adr(api::ReadAdrRequest {
            scope: scope(),
            adr: by_number(803),
        })
        .await
        .expect("read");
    client
        .find_adrs(api::FindAdrsRequest {
            scope: scope(),
            ..Default::default()
        })
        .await
        .expect("find");
    client
        .edit_adr(api::EditAdrRequest {
            idempotency: key("k2"),
            scope: scope(),
            adr: by_number(900),
            expect_version: 1,
            fields: Some(fields()),
            update_mask: Some(prost_types::FieldMask {
                paths: vec!["title".into()],
            }),
        })
        .await
        .expect("edit");
    client
        .transition_adr(api::TransitionAdrRequest {
            idempotency: key("k3"),
            scope: scope(),
            adr: by_number(900),
            expect_version: 1,
            to: db::AdrStatus::Accepted as i32,
        })
        .await
        .expect("transition");

    let seen = seen.lock().unwrap();
    assert!(!seen.get.is_empty());
    for s in seen.get.iter().map(|r| &r.scope) {
        assert_eq!(s, &want);
    }
    assert_eq!(seen.create[0].scope, want);
    assert_eq!(seen.list[0].scope, want);
    assert_eq!(seen.update[0].scope, want);
    assert_eq!(seen.transition[0].scope, want);
}

#[tokio::test]
async fn a_scope_adr_never_set_is_never_invented() {
    // An owned scope (class unspecified) and no project_ids stays that way.
    let owned = Some(common::Scope {
        user_id: "yadgar:user:u1".into(),
        ..Default::default()
    });
    let (mut client, seen) = client(Script::default()).await;
    let mut req = create(fields());
    req.scope = owned.clone();
    client.create_adr(req).await.expect("create");
    assert_eq!(seen.lock().unwrap().create[0].scope, owned);
}

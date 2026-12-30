//! Number resolution (plan S6): `adr` resolves a number to an id with `GetAdr`
//! in the caller's project, and never sends the version it read.

mod support;

use support::db_stub::{by_id, by_number, client, create, fields, key, row, scope, urn, Script};
use tonic::Code;
use yadgar_adr::pb::yadgar::adr::v1 as db;
use yadgar_adr::pb::yadgar::adrapi::v1 as api;

#[tokio::test]
async fn a_supersedes_number_is_resolved_with_get_in_the_callers_project_and_sent_as_a_urn() {
    let (mut client, seen) = client(Script {
        library: vec![row(803, 4)],
        ..Default::default()
    })
    .await;
    let mut f = fields();
    f.supersedes = vec![by_number(803).unwrap()];
    client.create_adr(create(f)).await.expect("creates");

    let seen = seen.lock().unwrap();
    assert_eq!(seen.order, vec!["GetAdr", "CreateAdr"]);
    assert_eq!(seen.get[0].key, Some(db::get_adr_request::Key::Number(803)));
    assert_eq!(
        seen.get[0].scope,
        scope(),
        "the caller's project, unchanged"
    );
    assert_eq!(
        seen.create[0].adr.as_ref().unwrap().supersedes,
        vec![urn(803)]
    );
}

#[tokio::test]
async fn a_supersedes_id_is_sent_as_it_came_with_no_lookup() {
    let (mut client, seen) = client(Script::default()).await;
    let mut f = fields();
    f.supersedes = vec![by_id("yadgar:adr:abc").unwrap()];
    client.create_adr(create(f)).await.expect("creates");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.order, vec!["CreateAdr"]);
    assert_eq!(
        seen.create[0].adr.as_ref().unwrap().supersedes,
        vec!["yadgar:adr:abc".to_string()]
    );
}

#[tokio::test]
async fn a_supersedes_number_that_is_not_found_fails_the_create_with_the_target_refusal() {
    let (mut client, seen) = client(Script::default()).await;
    let mut f = fields();
    f.supersedes = vec![by_number(803).unwrap()];
    let refused = client
        .create_adr(create(f))
        .await
        .expect_err("no such record");
    assert_eq!(refused.code(), Code::FailedPrecondition, "{refused:?}");
    assert_eq!(
        seen.lock().unwrap().order,
        vec!["GetAdr"],
        "no create is sent"
    );
}

#[tokio::test]
async fn edit_by_number_resolves_the_id_and_sends_the_callers_expect_version_never_the_one_read() {
    let (mut client, seen) = client(Script {
        library: vec![row(803, 7)],
        ..Default::default()
    })
    .await;
    let mut f = fields();
    f.title = "A new title".into();
    client
        .edit_adr(api::EditAdrRequest {
            idempotency: key("k1"),
            scope: scope(),
            adr: by_number(803),
            expect_version: 3,
            fields: Some(f),
            update_mask: Some(prost_types::FieldMask {
                paths: vec!["title".into()],
            }),
        })
        .await
        .expect("edits");

    let seen = seen.lock().unwrap();
    assert_eq!(seen.order, vec!["GetAdr", "UpdateAdr"]);
    assert_eq!(seen.get[0].key, Some(db::get_adr_request::Key::Number(803)));
    let sent = &seen.update[0];
    assert_eq!(sent.id, urn(803));
    assert_eq!(
        sent.expect_version, 3,
        "the caller's version, not the 7 read"
    );
    assert_eq!(sent.update_mask.as_ref().unwrap().paths, vec!["title"]);
    assert_eq!(sent.adr.as_ref().unwrap().title, "A new title");
}

#[tokio::test]
async fn edit_by_id_makes_no_lookup_and_sends_only_the_masked_fields() {
    let (mut client, seen) = client(Script::default()).await;
    client
        .edit_adr(api::EditAdrRequest {
            idempotency: key("k1"),
            scope: scope(),
            adr: by_id(&urn(803)),
            expect_version: 3,
            fields: Some(fields()),
            update_mask: Some(prost_types::FieldMask {
                paths: vec!["decision".into()],
            }),
        })
        .await
        .expect("edits");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.order, vec!["UpdateAdr"]);
    let adr = seen.update[0].adr.as_ref().unwrap();
    assert_eq!(adr.decision, "decision text");
    assert_eq!(adr.title, "", "a field the mask leaves out is not sent");
    assert_eq!(adr.context, "");
    assert!(adr.legacy_supersedes.is_empty());
}

#[tokio::test]
async fn edit_by_a_number_that_is_not_found_is_the_write_refusal_and_sends_no_update() {
    let (mut client, seen) = client(Script::default()).await;
    let refused = client
        .edit_adr(api::EditAdrRequest {
            idempotency: key("k1"),
            scope: scope(),
            adr: by_number(803),
            expect_version: 3,
            fields: Some(fields()),
            update_mask: Some(prost_types::FieldMask {
                paths: vec!["title".into()],
            }),
        })
        .await
        .expect_err("no such record");
    assert_eq!(refused.code(), Code::FailedPrecondition, "{refused:?}");
    assert_eq!(seen.lock().unwrap().order, vec!["GetAdr"]);
}

#[tokio::test]
async fn an_edit_that_names_supersedes_resolves_each_number() {
    let (mut client, seen) = client(Script {
        library: vec![row(803, 1), row(810, 2)],
        ..Default::default()
    })
    .await;
    let mut f = fields();
    f.supersedes = vec![by_number(803).unwrap()];
    client
        .edit_adr(api::EditAdrRequest {
            idempotency: key("k1"),
            scope: scope(),
            adr: by_number(810),
            expect_version: 2,
            fields: Some(f),
            update_mask: Some(prost_types::FieldMask {
                paths: vec!["supersedes".into()],
            }),
        })
        .await
        .expect("edits");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.order, vec!["GetAdr", "GetAdr", "UpdateAdr"]);
    assert_eq!(seen.update[0].id, urn(810));
    assert_eq!(
        seen.update[0].adr.as_ref().unwrap().supersedes,
        vec![urn(803)]
    );
}

#[tokio::test]
async fn transition_by_number_resolves_the_id_and_reports_the_numbers_it_flipped() {
    let (mut client, seen) = client(Script {
        library: vec![row(900, 1), row(803, 5)],
        transition: Some(Ok(db::TransitionAdrResponse {
            meta: None,
            from: db::AdrStatus::Proposed as i32,
            superseded: vec![urn(803)],
        })),
        ..Default::default()
    })
    .await;
    let reply = client
        .transition_adr(api::TransitionAdrRequest {
            idempotency: key("k1"),
            scope: scope(),
            adr: by_number(900),
            expect_version: 1,
            to: db::AdrStatus::Accepted as i32,
        })
        .await
        .expect("transitions")
        .into_inner();
    assert_eq!(reply.from, db::AdrStatus::Proposed as i32);
    assert_eq!(reply.superseded_numbers, vec![803]);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.order, vec!["GetAdr", "TransitionAdr", "GetAdr"]);
    let sent = &seen.transition[0];
    assert_eq!(sent.id, urn(900));
    assert_eq!(sent.expect_version, 1);
    assert_eq!(sent.to, db::AdrStatus::Accepted as i32);
}

#[tokio::test]
async fn read_by_number_passes_the_number_and_returns_the_record() {
    let (mut client, seen) = client(Script {
        library: vec![row(803, 4)],
        ..Default::default()
    })
    .await;
    let reply = client
        .read_adr(api::ReadAdrRequest {
            scope: scope(),
            adr: by_number(803),
        })
        .await
        .expect("reads")
        .into_inner();
    assert_eq!(reply.adr.expect("record").number, 803);
    assert_eq!(
        seen.lock().unwrap().get[0].key,
        Some(db::get_adr_request::Key::Number(803))
    );
}

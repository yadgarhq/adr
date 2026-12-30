//! `CreateAdr` (plan S6): what `adr` sends to `adr-db`, and what it returns.
//!
//! The double answers what each criterion states. The real SQL is tested in
//! S3-S5.

mod support;

use support::db_stub::{by_id, by_number, client, create, fields, row, scope, urn, Script};
use yadgar_adr::pb::yadgar::adr::v1 as db;
use yadgar_adr::pb::yadgar::common::v1::{self as common, Visibility};

fn created(number: u32) -> Option<support::db_stub::Canned<db::CreateAdrResponse>> {
    Some(Ok(db::CreateAdrResponse {
        meta: Some(common::Meta {
            id: urn(number),
            version: 1,
            ..Default::default()
        }),
        number,
    }))
}

#[tokio::test]
async fn a_valid_create_sends_one_create_with_the_same_fields_and_returns_meta_and_number() {
    let (mut client, seen) = client(Script {
        create: created(1700),
        ..Default::default()
    })
    .await;
    let input = fields();
    let reply = client
        .create_adr(create(input.clone()))
        .await
        .expect("a valid create succeeds")
        .into_inner();

    assert_eq!(reply.number, 1700);
    assert_eq!(reply.meta.expect("meta").id, urn(1700));
    assert!(reply.superseded_numbers.is_empty());

    let seen = seen.lock().unwrap();
    assert_eq!(seen.order, vec!["CreateAdr"], "one call, and no other");
    let sent = &seen.create[0];
    assert_eq!(sent.idempotency, support::db_stub::key("k1"));
    assert_eq!(sent.scope, scope());
    let adr = sent.adr.as_ref().expect("the record");
    assert_eq!(adr.title, input.title);
    assert_eq!(adr.status, input.status);
    assert_eq!(adr.decided_on, input.decided_on);
    assert_eq!(adr.context, input.context);
    assert_eq!(adr.decision, input.decision);
    assert_eq!(adr.rationale, input.rationale);
    assert_eq!(adr.alternatives_rejected, input.alternatives_rejected);
    assert_eq!(adr.consequences, input.consequences);
    assert_eq!(adr.revisit_trigger, input.revisit_trigger);
    assert_eq!(adr.subsystem, input.subsystem);
    assert_eq!(adr.legacy_supersedes, input.legacy_supersedes);
    assert!(adr.supersedes.is_empty());
    assert_eq!(adr.number, 0, "the number is assigned by adr-db");
}

#[tokio::test]
async fn a_title_is_sent_trimmed() {
    let (mut client, seen) = client(Script::default()).await;
    let mut f = fields();
    f.title = "  padded  ".into();
    client.create_adr(create(f)).await.expect("creates");
    assert_eq!(
        seen.lock().unwrap().create[0].adr.as_ref().unwrap().title,
        "padded"
    );
}

#[tokio::test]
async fn deployment_as_subsystem_reaches_the_upstream_as_deployment() {
    let (mut client, seen) = client(Script::default()).await;
    let mut f = fields();
    f.subsystem = "Deployment".into();
    client.create_adr(create(f)).await.expect("creates");
    assert_eq!(
        seen.lock().unwrap().create[0]
            .adr
            .as_ref()
            .unwrap()
            .subsystem,
        "deployment"
    );
}

#[tokio::test]
async fn visibility_private_or_project_rides_in_meta_and_unset_stays_unset() {
    for (set, want) in [
        (Visibility::Private, Visibility::Private as i32),
        (Visibility::Project, Visibility::Project as i32),
        (Visibility::Unspecified, 0),
    ] {
        let (mut client, seen) = client(Script::default()).await;
        let mut f = fields();
        f.visibility = set as i32;
        client.create_adr(create(f)).await.expect("creates");
        let seen = seen.lock().unwrap();
        let adr = seen.create[0].adr.as_ref().unwrap();
        assert_eq!(
            adr.meta.as_ref().map_or(0, |m| m.visibility),
            want,
            "{set:?}"
        );
        // Nothing but visibility may be set in meta (adr-db refuses the rest).
        let meta = adr.meta.clone().unwrap_or_default();
        assert_eq!(
            meta,
            common::Meta {
                visibility: want,
                ..Default::default()
            }
        );
    }
}

#[tokio::test]
async fn the_status_is_sent_as_the_caller_set_it() {
    let (mut client, seen) = client(Script::default()).await;
    let mut f = fields();
    f.status = db::AdrStatus::Accepted as i32;
    client.create_adr(create(f)).await.expect("creates");
    assert_eq!(
        seen.lock().unwrap().create[0].adr.as_ref().unwrap().status,
        db::AdrStatus::Accepted as i32
    );
}

#[tokio::test]
async fn an_accepted_create_returns_the_numbers_it_superseded() {
    let (mut client, seen) = client(Script {
        create: created(900),
        library: vec![row(803, 4), row(804, 2)],
        ..Default::default()
    })
    .await;
    let mut f = fields();
    f.status = db::AdrStatus::Accepted as i32;
    // One by number (read once, to resolve it) and one by id (read after the
    // write, for its number).
    f.supersedes = vec![by_number(803).unwrap(), by_id(&urn(804)).unwrap()];
    let reply = client
        .create_adr(create(f))
        .await
        .expect("creates")
        .into_inner();
    assert_eq!(reply.superseded_numbers, vec![803, 804]);
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.create[0].adr.as_ref().unwrap().supersedes,
        vec![urn(803), urn(804)]
    );
}

#[tokio::test]
async fn a_proposed_create_returns_no_superseded_numbers_and_reads_no_id_target() {
    let (mut client, seen) = client(Script {
        create: created(900),
        library: vec![row(803, 4)],
        ..Default::default()
    })
    .await;
    let mut f = fields();
    f.supersedes = vec![by_id(&urn(803)).unwrap()];
    let reply = client
        .create_adr(create(f))
        .await
        .expect("creates")
        .into_inner();
    assert!(
        reply.superseded_numbers.is_empty(),
        "a PROPOSED record flips nothing"
    );
    assert_eq!(seen.lock().unwrap().order, vec!["CreateAdr"]);
}

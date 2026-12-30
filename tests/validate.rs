//! What `adr` refuses before any upstream call (plan S6): every case here
//! expects `INVALID_ARGUMENT` and that the double saw NO call.

mod support;

use support::db_stub::{by_id, by_number, client, create, fields, key, scope, urn, Script};
use tonic::Code;
use yadgar_adr::pb::yadgar::adr::v1 as db;
use yadgar_adr::pb::yadgar::adrapi::v1 as api;
use yadgar_adr::pb::yadgar::common::v1::Visibility;

/// `create` with `f`, expecting a refusal that cost no upstream call.
async fn refused_create(f: api::AdrFields) -> tonic::Status {
    let (mut client, seen) = client(Script::default()).await;
    let refused = client.create_adr(create(f)).await.expect_err("refused");
    assert_eq!(refused.code(), Code::InvalidArgument, "{refused:?}");
    assert_eq!(seen.lock().unwrap().calls(), 0, "no upstream call");
    refused
}

#[tokio::test]
async fn a_title_of_257_code_points_after_trim_is_refused() {
    let mut f = fields();
    f.title = "é".repeat(257);
    refused_create(f).await;
}

#[tokio::test]
async fn a_title_of_256_code_points_after_trim_is_accepted_whatever_pads_it() {
    let (mut client, seen) = client(Script::default()).await;
    let mut f = fields();
    f.title = format!("  {}  ", "é".repeat(256));
    client.create_adr(create(f)).await.expect("256 passes");
    assert_eq!(
        seen.lock().unwrap().create[0]
            .adr
            .as_ref()
            .unwrap()
            .title
            .chars()
            .count(),
        256
    );
}

#[tokio::test]
async fn a_blank_title_is_refused() {
    let mut f = fields();
    f.title = "   ".into();
    refused_create(f).await;
}

#[tokio::test]
async fn each_blank_required_prose_field_is_refused() {
    for field in [
        "context",
        "decision",
        "rationale",
        "consequences",
        "revisit_trigger",
    ] {
        let mut f = fields();
        match field {
            "context" => f.context = " \n".into(),
            "decision" => f.decision = String::new(),
            "rationale" => f.rationale = " ".into(),
            "consequences" => f.consequences = String::new(),
            _ => f.revisit_trigger = "\t".into(),
        }
        let refused = refused_create(f).await;
        assert!(refused.message().contains(field), "{field}: {refused:?}");
    }
}

#[tokio::test]
async fn a_decided_on_that_is_not_a_calendar_date_is_refused() {
    for bad in [
        "2026-02-30",
        "2026-13-01",
        "26-01-01",
        "2026-1-01",
        "",
        "2026-01-01T00",
    ] {
        let mut f = fields();
        f.decided_on = bad.into();
        refused_create(f).await;
    }
    let (mut client, _) = client(Script::default()).await;
    for good in ["2024-02-29", "2026-12-31"] {
        let mut f = fields();
        f.decided_on = good.into();
        client.create_adr(create(f)).await.expect(good);
    }
}

#[tokio::test]
async fn a_subsystem_that_is_not_a_slug_is_refused() {
    for bad in ["Ops Team", "a/b", &"a".repeat(65)] {
        let mut f = fields();
        f.subsystem = bad.into();
        refused_create(f).await;
    }
}

#[tokio::test]
async fn a_blank_alternative_or_legacy_reference_is_refused() {
    let mut f = fields();
    f.alternatives_rejected = vec!["fine".into(), " ".into()];
    refused_create(f).await;
    let mut f = fields();
    f.legacy_supersedes = vec!["x".repeat(256)];
    refused_create(f).await;
}

#[tokio::test]
async fn a_status_other_than_proposed_or_accepted_is_refused() {
    for status in [
        db::AdrStatus::Unspecified as i32,
        db::AdrStatus::Superseded as i32,
        db::AdrStatus::Rejected as i32,
        9,
    ] {
        let mut f = fields();
        f.status = status;
        refused_create(f).await;
    }
}

#[tokio::test]
async fn a_create_without_fields_is_refused() {
    let (mut client, seen) = client(Script::default()).await;
    let refused = client
        .create_adr(api::CreateAdrRequest {
            idempotency: key("k1"),
            scope: scope(),
            fields: None,
        })
        .await
        .expect_err("refused");
    assert_eq!(refused.code(), Code::InvalidArgument);
    assert_eq!(seen.lock().unwrap().calls(), 0);
}

#[tokio::test]
async fn team_org_and_an_unknown_visibility_are_refused_on_create() {
    for v in [Visibility::Team as i32, Visibility::Org as i32, 9] {
        let mut f = fields();
        f.visibility = v;
        refused_create(f).await;
    }
}

#[tokio::test]
async fn visibility_in_an_edit_mask_is_refused() {
    let (mut client, seen) = client(Script::default()).await;
    let refused = client
        .edit_adr(api::EditAdrRequest {
            idempotency: key("k1"),
            scope: scope(),
            adr: by_id(&urn(1)),
            expect_version: 1,
            fields: Some(fields()),
            update_mask: Some(prost_types::FieldMask {
                paths: vec!["title".into(), "visibility".into()],
            }),
        })
        .await
        .expect_err("refused");
    assert_eq!(refused.code(), Code::InvalidArgument, "{refused:?}");
    assert_eq!(seen.lock().unwrap().calls(), 0);
}

/// An edit with `paths`, expecting a refusal that cost no upstream call.
async fn refused_edit_mask(paths: &[&str]) {
    let (mut client, seen) = client(Script::default()).await;
    let refused = client
        .edit_adr(api::EditAdrRequest {
            idempotency: key("k1"),
            scope: scope(),
            adr: by_id(&urn(1)),
            expect_version: 1,
            fields: Some(fields()),
            update_mask: Some(prost_types::FieldMask {
                paths: paths.iter().map(|p| (*p).to_string()).collect(),
            }),
        })
        .await
        .expect_err("refused");
    assert_eq!(
        refused.code(),
        Code::InvalidArgument,
        "{paths:?}: {refused:?}"
    );
    assert_eq!(seen.lock().unwrap().calls(), 0, "{paths:?}");
}

#[tokio::test]
async fn an_edit_mask_that_names_status_a_number_or_nothing_known_is_refused() {
    refused_edit_mask(&["status"]).await;
    refused_edit_mask(&["number"]).await;
    refused_edit_mask(&["meta"]).await;
    refused_edit_mask(&["title", "nonsense"]).await;
    refused_edit_mask(&[]).await;
}

#[tokio::test]
async fn an_edit_checks_only_the_fields_its_mask_names() {
    // A blank decision, but the mask names the title alone: nothing to refuse.
    let (mut client, seen) = client(Script::default()).await;
    let mut f = fields();
    f.decision = String::new();
    client
        .edit_adr(api::EditAdrRequest {
            idempotency: key("k1"),
            scope: scope(),
            adr: by_id(&urn(1)),
            expect_version: 1,
            fields: Some(f),
            update_mask: Some(prost_types::FieldMask {
                paths: vec!["title".into()],
            }),
        })
        .await
        .expect("a title edit");
    assert_eq!(seen.lock().unwrap().order, vec!["UpdateAdr"]);
    // The same blank decision, named by the mask, is refused.
    let mut f = fields();
    f.decision = String::new();
    let refused = client
        .edit_adr(api::EditAdrRequest {
            idempotency: key("k2"),
            scope: scope(),
            adr: by_id(&urn(1)),
            expect_version: 1,
            fields: Some(f),
            update_mask: Some(prost_types::FieldMask {
                paths: vec!["decision".into()],
            }),
        })
        .await
        .expect_err("refused");
    assert_eq!(refused.code(), Code::InvalidArgument);
    assert_eq!(seen.lock().unwrap().calls(), 1);
}

#[tokio::test]
async fn an_adr_ref_with_neither_arm_is_refused_on_every_rpc() {
    let none = Some(api::AdrRef { key: None });
    let (mut client, seen) = client(Script::default()).await;
    let mut codes = Vec::new();
    codes.push(
        client
            .read_adr(api::ReadAdrRequest {
                scope: scope(),
                adr: none.clone(),
            })
            .await
            .expect_err("read")
            .code(),
    );
    codes.push(
        client
            .read_adr(api::ReadAdrRequest {
                scope: scope(),
                adr: None,
            })
            .await
            .expect_err("read, no ref at all")
            .code(),
    );
    codes.push(
        client
            .edit_adr(api::EditAdrRequest {
                idempotency: key("k1"),
                scope: scope(),
                adr: none.clone(),
                expect_version: 1,
                fields: Some(fields()),
                update_mask: Some(prost_types::FieldMask {
                    paths: vec!["title".into()],
                }),
            })
            .await
            .expect_err("edit")
            .code(),
    );
    codes.push(
        client
            .transition_adr(api::TransitionAdrRequest {
                idempotency: key("k1"),
                scope: scope(),
                adr: none.clone(),
                expect_version: 1,
                to: db::AdrStatus::Accepted as i32,
            })
            .await
            .expect_err("transition")
            .code(),
    );
    let mut f = fields();
    f.supersedes = vec![by_number(803).unwrap(), api::AdrRef { key: None }];
    codes.push(
        client
            .create_adr(create(f))
            .await
            .expect_err("create")
            .code(),
    );
    assert!(
        codes.iter().all(|c| *c == Code::InvalidArgument),
        "{codes:?}"
    );
    // The valid first reference was not looked up either: the refusal comes first.
    assert_eq!(seen.lock().unwrap().calls(), 0, "no upstream call");
}

#[tokio::test]
async fn a_write_with_an_empty_key_or_one_of_256_bytes_is_refused_and_255_passes_unchanged() {
    let long = "k".repeat(255);
    for bad in [String::new(), "k".repeat(256)] {
        let (mut client, seen) = client(Script::default()).await;
        let mut req = create(fields());
        req.idempotency = key(&bad);
        let refused = client.create_adr(req).await.expect_err("create");
        assert_eq!(refused.code(), Code::InvalidArgument, "{} bytes", bad.len());
        let refused = client
            .edit_adr(api::EditAdrRequest {
                idempotency: key(&bad),
                scope: scope(),
                adr: by_id(&urn(1)),
                expect_version: 1,
                fields: Some(fields()),
                update_mask: Some(prost_types::FieldMask {
                    paths: vec!["title".into()],
                }),
            })
            .await
            .expect_err("edit");
        assert_eq!(refused.code(), Code::InvalidArgument);
        let refused = client
            .transition_adr(api::TransitionAdrRequest {
                idempotency: key(&bad),
                scope: scope(),
                adr: by_id(&urn(1)),
                expect_version: 1,
                to: db::AdrStatus::Accepted as i32,
            })
            .await
            .expect_err("transition");
        assert_eq!(refused.code(), Code::InvalidArgument);
        assert_eq!(seen.lock().unwrap().calls(), 0, "{} bytes", bad.len());
    }
    // Absent altogether is an empty key.
    let (mut absent_client, seen) = support::db_stub::client(Script::default()).await;
    let mut req = create(fields());
    req.idempotency = None;
    assert_eq!(
        absent_client
            .create_adr(req)
            .await
            .expect_err("none")
            .code(),
        Code::InvalidArgument
    );
    assert_eq!(seen.lock().unwrap().calls(), 0);

    let (mut long_client, seen) = support::db_stub::client(Script::default()).await;
    let mut req = create(fields());
    req.idempotency = key(&long);
    long_client.create_adr(req).await.expect("255 bytes passes");
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.create[0].idempotency,
        key(&long),
        "reaches the double unchanged"
    );
}

/// A create whose caller-written text totals `total` bytes.
fn weighing(total: usize) -> api::AdrFields {
    let mut f = fields();
    f.alternatives_rejected = vec![];
    f.legacy_supersedes = vec![];
    f.subsystem = String::new();
    let fixed = [
        &f.title,
        &f.decided_on,
        &f.context,
        &f.decision,
        &f.rationale,
    ]
    .iter()
    .map(|s| s.len())
    .sum::<usize>()
        + f.consequences.len()
        + f.revisit_trigger.len();
    f.context.push_str(&"x".repeat(total - fixed));
    f
}

#[tokio::test]
async fn a_record_of_one_mib_plus_one_byte_is_refused_and_one_mib_exactly_passes() {
    let mib = 1024 * 1024;
    refused_create(weighing(mib + 1)).await;

    let (mut client, seen) = client(Script::default()).await;
    client
        .create_adr(create(weighing(mib)))
        .await
        .expect("exactly 1 MiB passes");
    assert_eq!(seen.lock().unwrap().order, vec!["CreateAdr"]);
}

#[tokio::test]
async fn the_bound_counts_every_listed_entry_and_the_subsystem() {
    let mib = 1024 * 1024;
    // Exactly 1 MiB over the five fields, then one byte more in each list.
    let mut f = weighing(mib);
    f.alternatives_rejected = vec!["x".into()];
    refused_create(f).await;
    let mut f = weighing(mib);
    f.legacy_supersedes = vec!["x".into()];
    refused_create(f).await;
    let mut f = weighing(mib);
    f.subsystem = "x".into();
    refused_create(f).await;
}

#[tokio::test]
async fn any_rpc_with_no_scope_is_refused() {
    let (mut client, seen) = client(Script::default()).await;
    let mut codes = Vec::new();
    let mut req = create(fields());
    req.scope = None;
    codes.push(client.create_adr(req).await.expect_err("create").code());
    codes.push(
        client
            .read_adr(api::ReadAdrRequest {
                scope: None,
                adr: by_number(1),
            })
            .await
            .expect_err("read")
            .code(),
    );
    codes.push(
        client
            .find_adrs(api::FindAdrsRequest::default())
            .await
            .expect_err("find")
            .code(),
    );
    codes.push(
        client
            .edit_adr(api::EditAdrRequest {
                idempotency: key("k1"),
                scope: None,
                adr: by_id(&urn(1)),
                expect_version: 1,
                fields: Some(fields()),
                update_mask: Some(prost_types::FieldMask {
                    paths: vec!["title".into()],
                }),
            })
            .await
            .expect_err("edit")
            .code(),
    );
    codes.push(
        client
            .transition_adr(api::TransitionAdrRequest {
                idempotency: key("k1"),
                scope: None,
                adr: by_id(&urn(1)),
                expect_version: 1,
                to: db::AdrStatus::Accepted as i32,
            })
            .await
            .expect_err("transition")
            .code(),
    );
    assert_eq!(codes, vec![Code::InvalidArgument; 5]);
    assert_eq!(seen.lock().unwrap().calls(), 0);
}

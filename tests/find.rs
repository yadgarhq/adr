//! `FindAdrs` (plan S6): a SUMMARY list, the caller's statuses, summaries as
//! `adrs`.

mod support;

use support::db_stub::{client, scope, Script};
use yadgar_adr::pb::yadgar::adr::v1 as db;
use yadgar_adr::pb::yadgar::adrapi::v1 as api;

#[tokio::test]
async fn find_calls_list_with_the_summary_view_and_the_callers_statuses_and_returns_summaries() {
    let summary = db::AdrSummary {
        id: "yadgar:adr:1".into(),
        version: 2,
        number: 803,
        title: "T".into(),
        status: db::AdrStatus::Accepted as i32,
        ..Default::default()
    };
    let (mut client, seen) = client(Script {
        list: Some(Ok(db::ListAdrsResponse {
            // The full-record field must not be what comes back.
            adrs: vec![db::Adr {
                number: 999,
                ..Default::default()
            }],
            summaries: vec![summary.clone()],
            next_page_token: "next".into(),
        })),
        ..Default::default()
    })
    .await;
    let statuses = vec![
        db::AdrStatus::Proposed as i32,
        db::AdrStatus::Accepted as i32,
    ];
    let reply = client
        .find_adrs(api::FindAdrsRequest {
            scope: scope(),
            statuses: statuses.clone(),
            page_size: 25,
            page_token: "tok".into(),
        })
        .await
        .expect("finds")
        .into_inner();

    assert_eq!(reply.adrs, vec![summary]);
    assert_eq!(reply.next_page_token, "next");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.order, vec!["ListAdrs"]);
    let sent = &seen.list[0];
    assert_eq!(sent.view, db::AdrListView::Summary as i32);
    assert_eq!(sent.statuses, statuses);
    assert_eq!(
        sent.status, None,
        "the shipped single-status field stays unset"
    );
    assert_eq!(sent.page_size, 25);
    assert_eq!(sent.page_token, "tok");
    assert_eq!(sent.scope, scope());
}

#[tokio::test]
async fn find_with_no_statuses_asks_for_every_status() {
    let (mut client, seen) = client(Script::default()).await;
    client
        .find_adrs(api::FindAdrsRequest {
            scope: scope(),
            ..Default::default()
        })
        .await
        .expect("finds");
    assert!(seen.lock().unwrap().list[0].statuses.is_empty());
}

//! The caller's deadline bounds every `adr-db` hop (plan S6; ADR-1019, as
//! task `src/service/handlers.rs:28` and `tests/service.rs`).
//!
//! The caller reaches `adr` over a real loopback connection, so the
//! `grpc-timeout` header is set by tonic's client and read by the handler, as
//! in production. The stub records the `grpc-timeout` each upstream call
//! carries.

mod support;

use std::time::{Duration, Instant};

use support::db_stub::{client_with, create, fields, Script};
use tonic::{Code, Request};

#[tokio::test]
async fn a_two_second_caller_deadline_under_a_ten_second_ceiling_reaches_the_double_as_at_most_two()
{
    let (mut client, seen) = client_with(Script::default(), Duration::from_secs(10)).await;
    let mut request = Request::new(create(fields()));
    request.set_timeout(Duration::from_secs(2));
    client.create_adr(request).await.expect("creates");

    let sent = seen.lock().unwrap().timeouts[0].expect("the call carries a deadline");
    assert!(sent <= Duration::from_secs(2), "{sent:?}");
    assert!(sent > Duration::from_millis(500), "{sent:?}");
}

#[tokio::test]
async fn with_no_caller_deadline_the_double_sees_the_ceiling() {
    let (mut client, seen) = client_with(Script::default(), Duration::from_secs(10)).await;
    client
        .create_adr(Request::new(create(fields())))
        .await
        .expect("creates");
    assert_eq!(
        seen.lock().unwrap().timeouts[0],
        Some(Duration::from_secs(10))
    );
}

#[tokio::test]
async fn a_deadline_longer_than_the_ceiling_is_cut_to_the_ceiling() {
    let (mut client, seen) = client_with(Script::default(), Duration::from_secs(10)).await;
    let mut request = Request::new(create(fields()));
    request.set_timeout(Duration::from_secs(60));
    client.create_adr(request).await.expect("creates");
    assert_eq!(
        seen.lock().unwrap().timeouts[0],
        Some(Duration::from_secs(10))
    );
}

#[tokio::test]
async fn a_slow_store_ends_the_call_at_the_callers_deadline_with_deadline_exceeded() {
    let (mut client, _) = client_with(
        Script {
            delay: Some(Duration::from_secs(5)),
            ..Default::default()
        },
        Duration::from_secs(10),
    )
    .await;
    let mut request = Request::new(create(fields()));
    request.set_timeout(Duration::from_secs(1));
    let started = Instant::now();
    let refused = client.create_adr(request).await.expect_err("too slow");
    assert_eq!(refused.code(), Code::DeadlineExceeded, "{refused:?}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn the_resolution_and_the_write_share_one_deadline() {
    use support::db_stub::{by_number, row};
    let (mut client, seen) = client_with(
        Script {
            library: vec![row(803, 1)],
            ..Default::default()
        },
        Duration::from_secs(10),
    )
    .await;
    let mut f = fields();
    f.supersedes = vec![by_number(803).unwrap()];
    let mut request = Request::new(create(f));
    request.set_timeout(Duration::from_secs(2));
    client.create_adr(request).await.expect("creates");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.order, vec!["GetAdr", "CreateAdr"]);
    for t in &seen.timeouts {
        assert!(t.expect("deadline") <= Duration::from_secs(2));
    }
}

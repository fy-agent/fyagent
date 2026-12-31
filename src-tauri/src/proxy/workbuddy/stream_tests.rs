#![cfg(test)]
use super::translate_upstream_stream;
use axum::http::{HeaderMap, StatusCode};
use bytes::Bytes;
use futures::StreamExt;
use std::time::Duration;

async fn collect_translated(chunks: Vec<Result<Bytes, std::io::Error>>, idle: Duration) -> String {
    let stream = futures::stream::iter(chunks);
    let response = super::super::hyper_client::ProxyResponse::streamed(
        StatusCode::OK,
        HeaderMap::new(),
        stream,
    );
    let body = translate_upstream_stream(response, "probe-model".to_string(), idle);
    let mut out = Vec::new();
    tokio::pin!(body);
    while let Some(item) = body.next().await {
        out.extend_from_slice(&item.expect("stream item"));
    }
    String::from_utf8(out).expect("utf-8")
}

fn delta(text: &str) -> String {
    format!(
            "event: response.output_text.delta\ndata: {{\"type\":\"response.output_text.delta\",\"delta\":\"{text}\"}}\n\n"
        )
}

fn completed(text: &str) -> String {
    format!(
            "event: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{{\"status\":\"completed\",\"output\":[{{\"type\":\"message\",\"id\":\"msg_fixture\",\"content\":[{{\"type\":\"output_text\",\"text\":\"{text}\"}}]}}]}}}}\n\n"
        )
}

#[tokio::test]
async fn stream_midway_error_reaches_client_without_done() {
    let failed = "event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"message\":\"SENTINEL_UPSTREAM_SECRET\",\"type\":\"server_error\"}}}\n\n";
    let body = collect_translated(
        vec![
            Ok(Bytes::from(delta("partial-visible"))),
            Ok(Bytes::from(failed)),
        ],
        Duration::from_secs(2),
    )
    .await;
    assert!(body.contains("partial-visible"), "{body}");
    assert!(body.contains("\"code\":\"upstream_error\""), "{body}");
    assert!(!body.contains("data: [DONE]"), "{body}");
    assert!(!body.contains("\"finish_reason\":\"stop\""), "{body}");
    assert!(!body.contains("\"finish_reason\":\"tool_calls\""), "{body}");
    assert!(!body.contains("SENTINEL_UPSTREAM_SECRET"), "{body}");
}

#[tokio::test]
async fn stream_early_disconnect_reaches_client_without_done() {
    let body = collect_translated(
        vec![Ok(Bytes::from(delta("partial-visible")))],
        Duration::from_secs(2),
    )
    .await;
    assert!(body.contains("partial-visible"), "{body}");
    assert!(body.contains("\"code\":\"upstream_error\""), "{body}");
    assert!(!body.contains("data: [DONE]"), "{body}");
    assert!(!body.contains("\"finish_reason\":\"stop\""), "{body}");
}

#[tokio::test]
async fn stream_read_error_reaches_client_without_done() {
    let body = collect_translated(
        vec![
            Ok(Bytes::from(delta("partial-visible"))),
            Err(std::io::Error::other("connection reset")),
        ],
        Duration::from_secs(2),
    )
    .await;
    assert!(body.contains("partial-visible"), "{body}");
    assert!(body.contains("\"code\":\"upstream_error\""), "{body}");
    assert!(!body.contains("data: [DONE]"), "{body}");
    assert!(!body.contains("\"finish_reason\":\"stop\""), "{body}");
}

#[tokio::test]
async fn stream_idle_timeout_ends_without_done() {
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    let response = super::super::hyper_client::ProxyResponse::streamed(
        StatusCode::OK,
        HeaderMap::new(),
        stream,
    );
    let body = translate_upstream_stream(
        response,
        "probe-model".to_string(),
        Duration::from_millis(200),
    );
    tokio::pin!(body);
    tx.send(Ok(Bytes::from(delta("partial-visible"))))
        .await
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(1), body.next())
        .await
        .expect("delta is forwarded before the upstream continues")
        .expect("chunk")
        .expect("ok");
    let first = String::from_utf8(first.to_vec()).unwrap();
    assert!(first.contains("partial-visible"), "{first}");
    assert!(!first.contains("data: [DONE]"), "{first}");
    let started = std::time::Instant::now();
    let next = tokio::time::timeout(Duration::from_secs(2), body.next())
        .await
        .expect("idle timeout should end the stream")
        .expect("timeout event")
        .expect("ok");
    assert!(started.elapsed() < Duration::from_secs(2));
    let next = String::from_utf8(next.to_vec()).unwrap();
    assert!(next.contains("\"code\":\"timeout\""), "{next}");
    assert!(!next.contains("data: [DONE]"), "{next}");
    assert!(body.next().await.is_none());
    drop(tx);
}

#[tokio::test]
async fn stream_completed_turn_still_ends_with_done() {
    let body = collect_translated(
        vec![
            Ok(Bytes::from(delta("fixture-ok"))),
            Ok(Bytes::from(completed("fixture-ok"))),
        ],
        Duration::from_secs(2),
    )
    .await;
    assert!(body.contains("fixture-ok"), "{body}");
    assert!(body.contains("\"finish_reason\":\"stop\""), "{body}");
    assert!(body.contains("data: [DONE]"), "{body}");
    assert!(!body.contains("\"code\":\"upstream_error\""), "{body}");
}

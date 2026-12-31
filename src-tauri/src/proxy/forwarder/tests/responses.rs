use super::*;

#[tokio::test]
async fn non_streaming_success_is_buffered_before_marking_provider_successful() {
    let forwarder = test_forwarder(Duration::from_secs(1), Duration::from_secs(1));
    let response = ProxyResponse::streamed(
        StatusCode::OK,
        HeaderMap::new(),
        futures::stream::once(async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            Ok::<Bytes, std::io::Error>(Bytes::from_static(b"{\"ok\":true}"))
        }),
    );

    let prepared = forwarder
        .prepare_success_response_for_failover(response, false)
        .await
        .expect("response should be buffered");

    assert_eq!(
        prepared
            .bytes_with_limit(MAX_RESPONSE_BODY_BYTES)
            .await
            .unwrap(),
        Bytes::from_static(b"{\"ok\":true}")
    );
}

#[tokio::test]
async fn non_streaming_body_read_error_is_retryable_before_success_record() {
    let forwarder = test_forwarder(Duration::from_secs(1), Duration::from_secs(1));
    let response = ProxyResponse::streamed(
        StatusCode::OK,
        HeaderMap::new(),
        futures::stream::once(async {
            Err::<Bytes, std::io::Error>(std::io::Error::other("body boom"))
        }),
    );

    let err = match forwarder
        .prepare_success_response_for_failover(response, false)
        .await
    {
        Ok(_) => panic!("body read errors should fail the attempt"),
        Err(err) => err,
    };

    assert!(matches!(err, ProxyError::ForwardFailed(_)));
}

#[tokio::test]
async fn streaming_success_primes_first_chunk_and_replays_it() {
    let forwarder = test_forwarder(Duration::from_secs(1), Duration::from_secs(1));
    let response = ProxyResponse::streamed(
        StatusCode::OK,
        HeaderMap::new(),
        futures::stream::iter(vec![
            Ok::<Bytes, std::io::Error>(Bytes::from_static(b"first")),
            Ok::<Bytes, std::io::Error>(Bytes::from_static(b"second")),
        ]),
    );

    let prepared = forwarder
        .prepare_success_response_for_failover(response, true)
        .await
        .expect("stream should be primed");

    assert_eq!(
        prepared
            .bytes_with_limit(MAX_RESPONSE_BODY_BYTES)
            .await
            .unwrap(),
        Bytes::from_static(b"firstsecond")
    );
}

#[tokio::test]
async fn streaming_first_chunk_error_is_retryable_before_success_record() {
    let forwarder = test_forwarder(Duration::from_secs(1), Duration::from_secs(1));
    let response = ProxyResponse::streamed(
        StatusCode::OK,
        HeaderMap::new(),
        futures::stream::once(async {
            Err::<Bytes, std::io::Error>(std::io::Error::other("first chunk boom"))
        }),
    );

    let err = match forwarder
        .prepare_success_response_for_failover(response, true)
        .await
    {
        Ok(_) => panic!("first chunk errors should fail the attempt"),
        Err(err) => err,
    };

    assert!(matches!(err, ProxyError::ForwardFailed(_)));
}

#[test]
fn codex_anthropic_2xx_error_envelope_is_detected_for_failover() {
    let body = br#"{"type":"error","error":{"type":"overloaded_error","message":"busy"}}"#;
    assert_eq!(
        codex_anthropic_error_envelope_message(body).as_deref(),
        Some("overloaded_error: busy")
    );
    assert!(
        codex_anthropic_error_envelope_message(br#"{"type":"message","content":[]}"#).is_none()
    );
}

#[test]
fn responses_2xx_failure_is_detected_for_failover() {
    assert_eq!(
        responses_error_envelope_message(
            br#"{"status":"failed","error":{"type":"server_error","message":"busy"},"output":[]}"#
        )
        .as_deref(),
        Some("server_error: busy")
    );
    assert_eq!(
        responses_error_envelope_message(br#"{"status":"cancelled","output":[]}"#).as_deref(),
        Some("cancelled: response generation was cancelled")
    );
    assert!(responses_error_envelope_message(
        br#"{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[]}"#
    )
    .is_none());
    assert!(responses_error_envelope_message(
        br#"{"status":"completed","error":null,"output":[]}"#
    )
    .is_none());
}

#[test]
fn responses_stream_start_semantic_failure_is_retryable() {
    let created = concat!(
        "event: response.created\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\"}}"
    );
    assert!(inspect_responses_start_event(created).is_none());

    let failed = concat!(
        "event: response.failed\n",
        "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"type\":\"server_error\",\"message\":\"boom\"}}}"
    );
    assert!(matches!(
        inspect_responses_start_event(failed),
        Some(Err(ProxyError::TransformError(message))) if message.contains("boom")
    ));

    let delta = concat!(
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}"
    );
    assert!(matches!(inspect_responses_start_event(delta), Some(Ok(()))));
}

#[test]
fn responses_stream_start_accepts_unlabelled_whole_json() {
    assert!(matches!(
        inspect_responses_json_document(
            r#"{
                "status": "completed",

                "output": []
            }"#
        ),
        Some(Ok(()))
    ));
    assert!(inspect_responses_json_document(r#"{"status":"completed""#).is_none());

    let failed = inspect_responses_json_document(
        r#"{"status":"failed","error":{"message":"backend unavailable"}}"#,
    );
    assert!(
        matches!(failed, Some(Err(ProxyError::TransformError(message))) if message.contains("backend unavailable"))
    );
}

#[test]
fn force_identity_for_stream_flag_requests() {
    let headers = HeaderMap::new();

    assert!(should_force_identity_encoding(
        "/v1/responses",
        &json!({ "stream": true }),
        &headers
    ));
}

#[test]
fn force_identity_for_gemini_stream_endpoints() {
    let headers = HeaderMap::new();

    assert!(should_force_identity_encoding(
        "/v1beta/models/gemini-2.5-pro:streamGenerateContent?alt=sse",
        &json!({ "model": "gemini-2.5-pro" }),
        &headers
    ));
}

#[test]
fn streaming_request_detects_gemini_sse_without_body_stream_flag() {
    let headers = HeaderMap::new();

    assert!(is_streaming_request(
        "/v1beta/models/gemini-2.5-pro:streamGenerateContent?alt=sse",
        &json!({ "model": "gemini-2.5-pro" }),
        &headers
    ));
}

#[test]
fn force_identity_for_sse_accept_header() {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));

    assert!(should_force_identity_encoding(
        "/v1/responses",
        &json!({ "model": "gpt-5" }),
        &headers
    ));
}

#[test]
fn non_streaming_requests_allow_automatic_compression() {
    let headers = HeaderMap::new();

    assert!(!should_force_identity_encoding(
        "/v1/responses",
        &json!({ "model": "gpt-5" }),
        &headers
    ));
}

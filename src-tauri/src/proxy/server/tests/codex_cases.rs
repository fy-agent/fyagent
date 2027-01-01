#![cfg(test)]
use super::*;

#[tokio::test]
async fn codex_images_edit_aliases_forward_and_record_usage() {
    // Real Images API responses carry `input_tokens_details` with text/image
    // splits; the shared Codex usage parser must tolerate them.
    const UPSTREAM_BODY: &str = r#"{"created":1,"data":[{"b64_json":"ZWRpdA=="}],"usage":{"input_tokens":13,"output_tokens":17,"total_tokens":30,"input_tokens_details":{"text_tokens":5,"image_tokens":8}}}"#;
    const IMAGE_DATA_URL: &str = "data:image/png;base64,Zm9v";

    let captured = Arc::new(Mutex::new(Vec::<CapturedRequest>::new()));
    let mock_app = Router::new().route(
        "/v1/images/edits",
        post({
            let captured = captured.clone();
            move |request: axum::extract::Request| {
                let captured = captured.clone();
                async move {
                    let (parts, body) = request.into_parts();
                    let body = axum::body::to_bytes(body, 1024 * 1024)
                        .await
                        .expect("read mock request body");
                    captured.lock().await.push(CapturedRequest {
                        path_and_query: parts
                            .uri
                            .path_and_query()
                            .map(|value| value.as_str().to_string())
                            .unwrap_or_else(|| parts.uri.path().to_string()),
                        authorization: parts
                            .headers
                            .get(header::AUTHORIZATION)
                            .and_then(|value| value.to_str().ok())
                            .map(ToString::to_string),
                        body: serde_json::from_slice(&body).expect("parse mock request body"),
                    });

                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "application/json")],
                        UPSTREAM_BODY,
                    )
                }
            }
        }),
    );
    let mock_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind mock upstream");
    let mock_addr = mock_listener.local_addr().expect("mock upstream address");
    let mock_handle = tokio::spawn(async move {
        axum::serve(mock_listener, mock_app)
            .await
            .expect("serve mock upstream");
    });

    let db = Arc::new(Database::memory().expect("memory database"));
    let provider = Provider::with_id(
        "images-edit-upstream".to_string(),
        "Images Edit Upstream".to_string(),
        json!({
            "base_url": format!("http://{mock_addr}/v1"),
            "auth": {"OPENAI_API_KEY": "upstream-secret"}
        }),
        None,
    );
    db.save_provider("codex", &provider)
        .expect("save test provider");
    db.set_current_provider("codex", &provider.id)
        .expect("select test provider");

    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_port: 0,
            enable_logging: true,
            non_streaming_timeout: 10,
            ..ProxyConfig::default()
        },
        db.clone(),
        None,
    );
    let proxy_info = proxy.start().await.expect("start test proxy");
    let client = reqwest::Client::new();
    let aliases = [
        "/images/edits",
        "/v1/images/edits",
        "/v1/v1/images/edits",
        "/codex/v1/images/edits",
    ];

    for (index, path) in aliases.iter().enumerate() {
        let response = client
            .post(format!(
                "http://127.0.0.1:{}{}?client_version=0.145.0",
                proxy_info.port, path
            ))
            .header(header::AUTHORIZATION, "Bearer client-secret")
            .json(&json!({
                "model": "gpt-image-2",
                "prompt": format!("image edit alias {index}"),
                "images": [{"image_url": IMAGE_DATA_URL}]
            }))
            .send()
            .await
            .expect("send images edit request");

        assert_eq!(response.status(), StatusCode::OK, "alias {path}");
        assert_eq!(
            response.text().await.expect("read proxy response"),
            UPSTREAM_BODY,
            "alias {path}"
        );
    }

    let (log_count, input_tokens, output_tokens): (i64, i64, i64) =
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    let totals = {
                        let conn = crate::database::lock_conn!(db.conn);
                        match conn.query_row(
                            "SELECT COUNT(*), COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0)
                             FROM proxy_request_logs WHERE provider_id = ?1",
                            ["images-edit-upstream"],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        ) {
                            Ok(totals) => totals,
                            Err(error) => panic!("query images edit usage logs: {error}"),
                        }
                    };

                    if totals.0 == aliases.len() as i64 {
                        break Ok::<_, AppError>(totals);
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("images edit usage logs were not recorded")
            .expect("read images edit usage logs");
    assert_eq!(log_count, aliases.len() as i64);
    assert_eq!(input_tokens, 13 * aliases.len() as i64);
    assert_eq!(output_tokens, 17 * aliases.len() as i64);

    // A full URL pasted for the sibling generations route must derive
    // `/images/edits` instead of posting edit payloads to generations.
    let mut full_url_provider = Provider::with_id(
        "images-edit-full-url".to_string(),
        "Images Edit Full URL".to_string(),
        json!({
            "base_url": format!("http://{mock_addr}/v1/images/generations?api-version=test"),
            "auth": {"OPENAI_API_KEY": "full-url-secret"}
        }),
        None,
    );
    full_url_provider.meta = Some(ProviderMeta {
        is_full_url: Some(true),
        ..ProviderMeta::default()
    });
    db.save_provider("codex", &full_url_provider)
        .expect("save full URL images edit provider");
    db.set_current_provider("codex", &full_url_provider.id)
        .expect("select full URL images edit provider");

    let response = client
        .post(format!(
            "http://127.0.0.1:{}/v1/images/edits?client_version=0.145.0",
            proxy_info.port
        ))
        .header(header::AUTHORIZATION, "Bearer client-secret")
        .json(&json!({
            "model": "gpt-image-2",
            "prompt": "image edit full URL",
            "images": [{"image_url": IMAGE_DATA_URL}]
        }))
        .send()
        .await
        .expect("send full URL images edit request");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .text()
            .await
            .expect("read full URL image edit response"),
        UPSTREAM_BODY
    );

    let captured = captured.lock().await;
    assert_eq!(captured.len(), aliases.len() + 1);
    for (index, request) in captured.iter().take(aliases.len()).enumerate() {
        assert_eq!(
            request.path_and_query,
            "/v1/images/edits?client_version=0.145.0"
        );
        assert_eq!(
            request.authorization.as_deref(),
            Some("Bearer upstream-secret")
        );
        assert_eq!(request.body["model"], "gpt-image-2");
        assert_eq!(request.body["prompt"], format!("image edit alias {index}"));
        assert_eq!(request.body["images"][0]["image_url"], IMAGE_DATA_URL);
    }

    let full_url_request = captured
        .last()
        .expect("full URL image edit request captured");
    assert_eq!(
        full_url_request.path_and_query,
        "/v1/images/edits?api-version=test&client_version=0.145.0"
    );
    assert_eq!(
        full_url_request.authorization.as_deref(),
        Some("Bearer full-url-secret")
    );
    assert_eq!(full_url_request.body["model"], "gpt-image-2");
    assert_eq!(full_url_request.body["prompt"], "image edit full URL");
    assert_eq!(
        full_url_request.body["images"][0]["image_url"],
        IMAGE_DATA_URL
    );

    proxy.stop().await.expect("stop test proxy");
    mock_handle.abort();
}

#[tokio::test]
async fn alpha_search_routes_forward_to_canonical_upstream() {
    let captured = Arc::new(Mutex::new(Vec::<CapturedRequest>::new()));
    let mock_app = Router::new().route(
        "/v1/alpha/search",
        post({
            let captured = captured.clone();
            move |request: axum::extract::Request| {
                let captured = captured.clone();
                async move {
                    let (parts, body) = request.into_parts();
                    let body = axum::body::to_bytes(body, 1024 * 1024)
                        .await
                        .expect("read mock request body");
                    captured.lock().await.push(CapturedRequest {
                        path_and_query: parts
                            .uri
                            .path_and_query()
                            .map(|value| value.as_str().to_string())
                            .unwrap_or_else(|| parts.uri.path().to_string()),
                        authorization: parts
                            .headers
                            .get(header::AUTHORIZATION)
                            .and_then(|value| value.to_str().ok())
                            .map(ToString::to_string),
                        body: serde_json::from_slice(&body).expect("parse mock request body"),
                    });

                    let mut headers = HeaderMap::new();
                    headers.insert(
                        header::CONTENT_TYPE,
                        "application/json".parse().expect("content type"),
                    );
                    headers.insert(
                        "x-upstream-request-id",
                        "search-1".parse().expect("request id"),
                    );
                    (
                        StatusCode::ACCEPTED,
                        headers,
                        r#"{"encrypted_output":"ciphertext"}"#,
                    )
                }
            }
        }),
    );
    let mock_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind mock upstream");
    let mock_addr = mock_listener.local_addr().expect("mock upstream address");
    let mock_handle = tokio::spawn(async move {
        axum::serve(mock_listener, mock_app)
            .await
            .expect("serve mock upstream");
    });

    let db = Arc::new(Database::memory().expect("memory database"));
    let provider = Provider::with_id(
        "alpha-search-upstream".to_string(),
        "Alpha Search Upstream".to_string(),
        json!({
            "base_url": format!("http://{mock_addr}/v1"),
            "auth": {"OPENAI_API_KEY": "upstream-secret"}
        }),
        None,
    );
    db.save_provider("codex", &provider)
        .expect("save test provider");
    db.set_current_provider("codex", &provider.id)
        .expect("select test provider");

    let proxy = ProxyServer::new(
        ProxyConfig {
            listen_port: 0,
            enable_logging: false,
            non_streaming_timeout: 10,
            ..ProxyConfig::default()
        },
        db.clone(),
        None,
    );
    let proxy_info = proxy.start().await.expect("start test proxy");
    let client = reqwest::Client::new();
    let aliases = [
        "/alpha/search",
        "/v1/alpha/search",
        "/v1/v1/alpha/search",
        "/codex/v1/alpha/search",
    ];

    for (index, path) in aliases.iter().enumerate() {
        let response = client
            .post(format!(
                "http://127.0.0.1:{}{}?client_version=0.144.6",
                proxy_info.port, path
            ))
            .header(header::AUTHORIZATION, "Bearer client-secret")
            .json(&json!({
                "id": format!("search-{index}"),
                "model": "gpt-5.6-sol",
                "commands": {"search_query": [{"q": "test"}]}
            }))
            .send()
            .await
            .expect("send alpha search request");

        assert_eq!(response.status(), StatusCode::ACCEPTED, "alias {path}");
        assert_eq!(
            response
                .headers()
                .get("x-upstream-request-id")
                .and_then(|value| value.to_str().ok()),
            Some("search-1"),
            "alias {path}"
        );
        assert_eq!(
            response.text().await.expect("read proxy response"),
            r#"{"encrypted_output":"ciphertext"}"#,
            "alias {path}"
        );
    }

    // Full-URL providers were the known flaw in the original PR: without a
    // sibling-endpoint rewrite, this request would be posted back to
    // `/v1/responses` instead of `/v1/alpha/search`.
    let mut full_url_provider = Provider::with_id(
        "alpha-search-full-url".to_string(),
        "Alpha Search Full URL".to_string(),
        json!({
            "base_url": format!("http://{mock_addr}/v1/responses?api-version=test"),
            "auth": {"OPENAI_API_KEY": "full-url-secret"}
        }),
        None,
    );
    full_url_provider.meta = Some(ProviderMeta {
        is_full_url: Some(true),
        ..ProviderMeta::default()
    });
    db.save_provider("codex", &full_url_provider)
        .expect("save full URL provider");
    db.set_current_provider("codex", &full_url_provider.id)
        .expect("select full URL provider");

    let response = client
        .post(format!(
            "http://127.0.0.1:{}/v1/alpha/search?client_version=0.144.6",
            proxy_info.port
        ))
        .header(header::AUTHORIZATION, "Bearer client-secret")
        .json(&json!({
            "id": "search-full-url",
            "model": "gpt-5.6-sol",
            "commands": {"search_query": [{"q": "full URL"}]}
        }))
        .send()
        .await
        .expect("send full URL alpha search request");
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_eq!(
        response.text().await.expect("read full URL response"),
        r#"{"encrypted_output":"ciphertext"}"#
    );

    proxy.stop().await.expect("stop test proxy");
    mock_handle.abort();

    let captured = captured.lock().await;
    assert_eq!(captured.len(), aliases.len() + 1);
    for (index, request) in captured.iter().take(aliases.len()).enumerate() {
        assert_eq!(
            request.path_and_query,
            "/v1/alpha/search?client_version=0.144.6"
        );
        assert_eq!(
            request.authorization.as_deref(),
            Some("Bearer upstream-secret")
        );
        assert_eq!(request.body["id"], format!("search-{index}"));
        assert_eq!(request.body["model"], "gpt-5.6-sol");
        assert_eq!(request.body["commands"]["search_query"][0]["q"], "test");
    }

    let full_url_request = captured.last().expect("full URL request captured");
    assert_eq!(
        full_url_request.path_and_query,
        "/v1/alpha/search?api-version=test&client_version=0.144.6"
    );
    assert_eq!(
        full_url_request.authorization.as_deref(),
        Some("Bearer full-url-secret")
    );
    assert_eq!(full_url_request.body["id"], "search-full-url");
    assert_eq!(
        full_url_request.body["commands"]["search_query"][0]["q"],
        "full URL"
    );
}

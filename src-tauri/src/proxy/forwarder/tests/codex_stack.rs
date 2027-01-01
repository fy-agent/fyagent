use super::*;
use tokio::sync::Mutex;

struct Seen {
    headers: HeaderMap,
    body: Value,
}

struct Upstream {
    base_url: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

/// 什么都回 200 的假上游，记下请求头和请求体。
async fn upstream() -> Upstream {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let app = {
        let seen = seen.clone();
        axum::Router::new().fallback(move |headers: HeaderMap, body: Bytes| {
            let seen = seen.clone();
            async move {
                seen.lock().await.push(Seen {
                    headers,
                    body: serde_json::from_slice(&body).unwrap_or(Value::Null),
                });
                (
                    StatusCode::OK,
                    [(http::header::CONTENT_TYPE, "application/json")],
                    json!({ "id": "r1", "object": "response", "output": [] }).to_string(),
                )
            }
        })
    };
    Upstream {
        base_url: serve_upstream(app).await,
        seen,
    }
}

/// 一家 Codex 第三方供应商：行里的模型是 `row-model`，目录里只有 `listed`。
fn provider(upstream: &Upstream, api_format: &str) -> Provider {
    let mut provider = test_provider_with_type(None);
    provider.id = format!("p-{api_format}");
    provider.settings_config = json!({
        "auth": { "OPENAI_API_KEY": "sk-third-party" },
        "config": format!(
            "model_provider = \"custom\"\nmodel = \"row-model\"\n\n[model_providers.custom]\nname = \"custom\"\nbase_url = \"{}/v1\"\nwire_api = \"responses\"\n",
            upstream.base_url
        ),
        "modelCatalog": { "models": [{ "model": "listed" }] },
    });
    provider.meta = Some(crate::provider::ProviderMeta {
        api_format: Some(api_format.to_string()),
        ..Default::default()
    });
    provider
}

fn forwarder(stack: bool) -> RequestForwarder {
    let _ = rustls::crypto::ring::default_provider().install_default();
    test_forwarder(Duration::from_secs(5), Duration::from_secs(5)).stack_request(stack)
}

/// 官方做路由时 Codex 每个请求都带的 ChatGPT 身份。
fn chatgpt_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in [
        ("content-type", "application/json"),
        ("authorization", "Bearer chatgpt-access-token"),
        ("chatgpt-account-id", "acct-workspace"),
        ("originator", "codex_cli_rs"),
        ("session_id", "session-1"),
        ("x-codex-turn-state", "state"),
        ("openai-beta", "responses=experimental"),
        ("x-oai-attestation", "device-proof"),
        ("x-openai-fedramp", "true"),
    ] {
        headers.insert(
            http::HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    headers
}

fn body(model: &str, tools: Value) -> Value {
    json!({
        "model": model,
        "input": [{ "role": "user", "content": [{ "type": "input_text", "text": "hi" }] }],
        "tools": tools,
        "stream": false
    })
}

async fn send(
    forwarder: &RequestForwarder,
    upstream: &Upstream,
    provider: Provider,
    endpoint: &str,
    body: Value,
) -> Seen {
    forwarder
        .forward_with_retry(
            &AppType::Codex,
            http::Method::POST,
            endpoint,
            body,
            chatgpt_headers(),
            Extensions::new(),
            vec![provider],
        )
        .await
        .map_err(|error| error.error)
        .expect("forward");
    upstream.seen.lock().await.pop().expect("upstream request")
}

#[tokio::test]
async fn stacked_requests_never_carry_the_chatgpt_identity() {
    let upstream = upstream().await;
    for api_format in ["openai_responses", "openai_chat", "anthropic"] {
        let seen = send(
            &forwarder(true),
            &upstream,
            provider(&upstream, api_format),
            "/responses",
            body("listed", json!([])),
        )
        .await;
        for (name, _) in seen.headers.iter() {
            assert!(
                !is_codex_client_fingerprint_header(name.as_str()),
                "{api_format}: {name} reached a third party"
            );
        }
        let auth = seen
            .headers
            .get("authorization")
            .or_else(|| seen.headers.get("x-api-key"))
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(auth.contains("sk-third-party"), "{api_format}: {auth}");
        assert!(!auth.contains("chatgpt"), "{api_format}: {auth}");
    }

    // 对照：路由请求发往原生 Responses 时照旧转发这些头。
    let seen = send(
        &forwarder(false),
        &upstream,
        provider(&upstream, "openai_responses"),
        "/responses",
        body("listed", json!([])),
    )
    .await;
    assert!(seen.headers.contains_key("session_id"));
}

/// 原生 Responses 第三方收不了 Codex 私有的压缩触发：改成不带工具的摘要回合，
/// CC Switch 包装的压缩摘要改成普通消息；看不出来源的压缩密文原样发出。
#[tokio::test]
async fn native_third_party_compaction_becomes_summary_turn() {
    use crate::proxy::providers::codex_compaction::{
        encode_compaction_summary, COMPACT_PROMPT, SUMMARY_PREFIX,
    };
    let upstream = upstream().await;
    let mut request = body(
        "listed",
        json!([{ "type": "function", "name": "shell", "parameters": { "type": "object" } }]),
    );
    request["input"] = json!([
        { "type": "compaction", "encrypted_content": "gAAAA-openai" },
        { "type": "compaction", "encrypted_content": encode_compaction_summary("prior work") },
        { "role": "user", "content": [{ "type": "input_text", "text": "hi" }] },
        { "type": "compaction_trigger" }
    ]);
    let seen = send(
        &forwarder(true),
        &upstream,
        provider(&upstream, "openai_responses"),
        "/responses",
        request,
    )
    .await;
    assert!(seen.body.get("tools").is_none());
    let input = seen.body["input"].as_array().unwrap();
    assert_eq!(
        input[0],
        json!({ "type": "compaction", "encrypted_content": "gAAAA-openai" })
    );
    assert_eq!(
        input[1]["content"][0]["text"],
        format!("{SUMMARY_PREFIX}\nprior work")
    );
    assert!(input
        .iter()
        .all(|item| item["type"] != "compaction_trigger"));
    assert_eq!(input.last().unwrap()["content"][0]["text"], COMPACT_PROMPT);

    // 同一家上游自己签发的压缩密文：请求逐字节不改，不能把已压缩的历史换成占位文字。
    let mut own_history = body("listed", json!([]));
    own_history["input"] = json!([
        { "type": "compaction", "id": "cmp_1", "encrypted_content": "gAAAA-issued-here" },
        { "role": "user", "content": [{ "type": "input_text", "text": "go on" }] }
    ]);
    let seen = send(
        &forwarder(false),
        &upstream,
        provider(&upstream, "openai_responses"),
        "/responses",
        own_history.clone(),
    )
    .await;
    assert_eq!(seen.body["input"], own_history["input"]);

    // 对照：普通请求逐字节不改。
    let plain = body(
        "listed",
        json!([{ "type": "function", "name": "shell", "parameters": { "type": "object" } }]),
    );
    let seen = send(
        &forwarder(true),
        &upstream,
        provider(&upstream, "openai_responses"),
        "/responses",
        plain.clone(),
    )
    .await;
    assert_eq!(seen.body["tools"], plain["tools"]);
    assert_eq!(seen.body["input"], plain["input"]);
}

/// 剥身份头只针对 Codex：Claude Code 的 Stack 请求照常带着 Anthropic SDK 的请求头。
#[tokio::test]
async fn claude_stacked_requests_keep_sdk_headers() {
    let upstream = upstream().await;
    let mut provider = test_provider_with_type(None);
    provider.settings_config = json!({
        "env": {
            "ANTHROPIC_BASE_URL": upstream.base_url,
            "ANTHROPIC_AUTH_TOKEN": "sk-third-party",
        }
    });
    let mut headers = HeaderMap::new();
    for (name, value) in [
        ("content-type", "application/json"),
        ("x-stainless-lang", "js"),
        ("x-stainless-package-version", "0.60.0"),
    ] {
        headers.insert(
            http::HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    forwarder(true)
        .forward_with_retry(
            &AppType::Claude,
            http::Method::POST,
            "/v1/messages",
            json!({
                "model": "stacked-model",
                "max_tokens": 16,
                "messages": [{ "role": "user", "content": "hi" }]
            }),
            headers,
            Extensions::new(),
            vec![provider],
        )
        .await
        .map_err(|error| error.error)
        .expect("forward");
    let seen = upstream.seen.lock().await.pop().expect("upstream request");
    assert_eq!(seen.headers["x-stainless-lang"], "js");
    assert_eq!(seen.headers["x-stainless-package-version"], "0.60.0");
    assert_eq!(seen.body["model"], "stacked-model");
}

#[tokio::test]
async fn stacked_requests_are_not_rewritten_to_the_rows_model() {
    let upstream = upstream().await;
    for api_format in ["openai_responses", "openai_chat", "anthropic"] {
        let seen = send(
            &forwarder(true),
            &upstream,
            provider(&upstream, api_format),
            "/responses",
            body("not-listed", json!([])),
        )
        .await;
        assert_eq!(seen.body["model"], "not-listed", "{api_format}");
    }

    // 对照：路由请求发往 Chat 转换时，目录外的模型换成行里的模型。
    let seen = send(
        &forwarder(false),
        &upstream,
        provider(&upstream, "openai_chat"),
        "/responses",
        body("not-listed", json!([])),
    )
    .await;
    assert_eq!(seen.body["model"], "row-model");
}

#[tokio::test]
async fn stacked_requests_drop_hosted_web_search_only_where_it_is_rejected() {
    let upstream = upstream().await;
    let function = json!({ "type": "function", "name": "shell", "parameters": {} });
    let tools = json!([function.clone(), { "type": "web_search" }]);
    let with_choice = |model: &str| {
        let mut body = body(model, tools.clone());
        body["tool_choice"] = json!({ "type": "web_search" });
        body
    };

    // GLM 的原生 Responses 网关不认托管 web_search：去掉工具和指向它的 tool_choice。
    for endpoint in ["/responses", "/responses/compact"] {
        let seen = send(
            &forwarder(true),
            &upstream,
            provider(&upstream, "openai_responses"),
            endpoint,
            with_choice("glm-5.2"),
        )
        .await;
        assert_eq!(seen.body["tools"], json!([function.clone()]), "{endpoint}");
        assert!(seen.body.get("tool_choice").is_none(), "{endpoint}");
    }

    // 只剩它一个工具时整个 `tools` 删掉。
    let seen = send(
        &forwarder(true),
        &upstream,
        provider(&upstream, "openai_responses"),
        "/responses",
        body("glm-5.2", json!([{ "type": "web_search" }])),
    )
    .await;
    assert!(seen.body.get("tools").is_none(), "{}", seen.body);

    // 对照：支持的上游、路由请求都原样转发。
    for (stack, model) in [(true, "deepseek-v4-pro"), (false, "glm-5.2")] {
        let seen = send(
            &forwarder(stack),
            &upstream,
            provider(&upstream, "openai_responses"),
            "/responses",
            with_choice(model),
        )
        .await;
        assert_eq!(seen.body["tools"], tools, "stack={stack} {model}");
        assert_eq!(seen.body["tool_choice"]["type"], "web_search");
    }
}

/// 按脚本依次回应的假上游，记下请求头和请求体。
async fn scripted_upstream(script: Vec<(u16, Value)>) -> Upstream {
    let script = Arc::new(Mutex::new(std::collections::VecDeque::from(script)));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let app = {
        let seen = seen.clone();
        axum::Router::new().fallback(move |headers: HeaderMap, body: Bytes| {
            let script = script.clone();
            let seen = seen.clone();
            async move {
                seen.lock().await.push(Seen {
                    headers,
                    body: serde_json::from_slice(&body).unwrap_or(Value::Null),
                });
                let (status, body) = script
                    .lock()
                    .await
                    .pop_front()
                    .expect("upstream script exhausted");
                (
                    StatusCode::from_u16(status).expect("status"),
                    [(http::header::CONTENT_TYPE, "application/json")],
                    body.to_string(),
                )
            }
        })
    };
    Upstream {
        base_url: serve_upstream(app).await,
        seen,
    }
}

fn blob_rejection() -> (u16, Value) {
    (
        400,
        json!({ "error": {
            "type": "invalid_request_error",
            "code": "invalid_encrypted_content",
            "message": "The encrypted content could not be verified."
        } }),
    )
}

fn response_ok() -> (u16, Value) {
    (
        200,
        json!({ "id": "r1", "object": "response", "output": [] }),
    )
}

/// 上一轮是别家原生 Responses 上游，历史里留着它签发的推理密文。
fn history_with_foreign_reasoning() -> Value {
    let mut request = body("listed", json!([]));
    request["input"] = json!([
        { "role": "user", "content": [{ "type": "input_text", "text": "hi" }] },
        { "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "gAAAA-other-org" },
        { "type": "message", "id": "msg_1", "role": "assistant",
          "content": [{ "type": "output_text", "text": "a" }] },
        { "role": "user", "content": [{ "type": "input_text", "text": "again" }] }
    ]);
    request
}

async fn forward_codex(
    forwarder: &RequestForwarder,
    provider: Provider,
) -> Result<ForwardResult, ForwardError> {
    forwarder
        .forward_with_retry(
            &AppType::Codex,
            http::Method::POST,
            "/responses",
            history_with_foreign_reasoning(),
            chatgpt_headers(),
            Extensions::new(),
            vec![provider],
        )
        .await
}

fn carries_reasoning(seen: &Seen) -> bool {
    seen.body["input"]
        .as_array()
        .is_some_and(|input| input.iter().any(|item| item["type"] == "reasoning"))
}

/// 上游明确说验不了别家签发的密文：去掉推理条目，对同一家只重试一次。
#[tokio::test]
async fn foreign_blob_rejection_is_retried_once_without_reasoning() {
    for stack in [true, false] {
        let upstream = scripted_upstream(vec![blob_rejection(), response_ok()]).await;
        let result =
            forward_codex(&forwarder(stack), provider(&upstream, "openai_responses")).await;
        assert!(result.is_ok(), "stack={stack}");
        let seen = upstream.seen.lock().await;
        assert_eq!(seen.len(), 2, "stack={stack}");
        assert!(carries_reasoning(&seen[0]));
        assert!(!carries_reasoning(&seen[1]));
        assert_eq!(seen[1].body["input"].as_array().unwrap().len(), 3);
    }

    // 重试仍被拒：不再重试，把第二次的错误交回客户端。
    let upstream = scripted_upstream(vec![blob_rejection(), blob_rejection()]).await;
    let error = forward_codex(&forwarder(true), provider(&upstream, "openai_responses"))
        .await
        .err()
        .expect("still rejected");
    assert!(matches!(
        error.error,
        ProxyError::UpstreamError { status: 400, .. }
    ));
    assert_eq!(upstream.seen.lock().await.len(), 2);
}

/// Stack 模式下官方压缩过、再切到别家原生 Responses 模型：官方的压缩密文原样发出，
/// 那家网关不认识、报错措辞又不在清单里时，只换掉压缩条目对同一家重试一次，
/// 这家自己的推理条目照旧发。
#[tokio::test]
async fn unrecognized_compaction_is_replaced_after_a_native_third_party_rejects_it() {
    use crate::proxy::providers::codex_compaction::OPAQUE_COMPACTION_NOTE;
    let unsupported = (
        400,
        json!({ "error": { "message": "unsupported input item type: compaction" } }),
    );
    let upstream = scripted_upstream(vec![unsupported, response_ok()]).await;
    let mut request = history_with_foreign_reasoning();
    request["input"].as_array_mut().unwrap().insert(
        0,
        json!({ "type": "compaction", "encrypted_content": "gAAAA-openai" }),
    );
    forwarder(true)
        .forward_with_retry(
            &AppType::Codex,
            http::Method::POST,
            "/responses",
            request,
            chatgpt_headers(),
            Extensions::new(),
            vec![provider(&upstream, "openai_responses")],
        )
        .await
        .map_err(|error| error.error)
        .expect("retried");

    let seen = upstream.seen.lock().await;
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].body["input"][0]["type"], "compaction");
    let retried = seen[1].body["input"].as_array().unwrap();
    assert_eq!(retried.len(), 5);
    assert_eq!(retried[0]["content"][0]["text"], OPAQUE_COMPACTION_NOTE);
    assert!(carries_reasoning(&seen[1]));
}

/// 措辞不在清单里的兜底只给 Codex 的原生 Responses 第三方：官方的压缩密文只在错误
/// 点名时才换，Grok Build 的压缩密文是 xAI 自己的。
#[tokio::test]
async fn generic_compaction_retry_is_limited_to_codex_third_parties() {
    let upstream = upstream().await;
    let third_party = provider(&upstream, "openai_responses");
    let mut official = third_party.clone();
    official.id = crate::database::CODEX_OFFICIAL_PROVIDER_ID.to_string();
    official.category = Some("official".to_string());
    let request = json!({ "input": [
        { "type": "compaction", "encrypted_content": "gAAAA-openai" }
    ] });
    let unsupported = ProxyError::UpstreamError {
        status: 400,
        body: Some("unsupported input item".to_string()),
    };
    let forwarder = forwarder(false);
    let gate = |app_type: AppType, provider: &Provider| {
        forwarder.opaque_state_retry_rejection(
            &app_type,
            provider,
            "/responses",
            false,
            &request,
            &unsupported,
        )
    };

    assert_eq!(
        gate(AppType::Codex, &third_party),
        Some(OpaqueStateRejection {
            reasoning: false,
            compaction: true
        })
    );
    assert_eq!(gate(AppType::Codex, &official), None);
    assert_eq!(gate(AppType::GrokBuild, &third_party), None);
}

/// 其他 400、转换成 Chat 的上游都不触发。
#[tokio::test]
async fn blob_retry_only_follows_self_identified_rejections_on_native_upstreams() {
    let unrelated = (
        400,
        json!({ "error": { "type": "invalid_request_error", "message": "Invalid value for 'model'." } }),
    );
    let upstream = scripted_upstream(vec![unrelated]).await;
    assert!(
        forward_codex(&forwarder(true), provider(&upstream, "openai_responses"))
            .await
            .is_err()
    );
    assert_eq!(upstream.seen.lock().await.len(), 1);

    let upstream = scripted_upstream(vec![blob_rejection()]).await;
    assert!(
        forward_codex(&forwarder(true), provider(&upstream, "openai_chat"))
            .await
            .is_err()
    );
    assert_eq!(upstream.seen.lock().await.len(), 1);
}
